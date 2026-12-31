//! Права и владелец файлов (Unix).
use crate::fsops::{self, Ctx, CANCELLED};
use crate::undo::Step;
use crate::trf;
use anyhow::{anyhow, bail, Result};
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

/// Девять прав от чтения владельцем до запуска остальными. `None` — у выбранных файлов
/// по-разному, оставить как есть.
pub type Bits = [Option<bool>; 9];

#[derive(Debug, Clone)]
pub struct Change {
    pub items: Vec<PathBuf>,
    pub bits: Bits,
    pub owner: Option<u32>,
    pub group: Option<u32>,
    pub recursive: bool,
}

/// Прежнее состояние файла — для отмены.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Old {
    pub path: PathBuf,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

fn bit(i: usize) -> u32 {
    0o400 >> i
}

pub fn bits(modes: &[u32]) -> Bits {
    std::array::from_fn(|i| {
        let on = modes.iter().filter(|m| *m & bit(i) != 0).count();
        if on == 0 { Some(false) } else { (on == modes.len()).then_some(true) }
    })
}

pub fn apply(mode: u32, b: &Bits) -> u32 {
    (0..9).fold(mode & 0o7777, |m, i| match b[i] {
        Some(true) => m | bit(i),
        Some(false) => m & !bit(i),
        None => m,
    })
}

/// При обходе вложенного: файл не становится программой, а каталог, который можно читать, — открываемым.
fn inside(mode: u32, new: u32, is_dir: bool) -> u32 {
    let x = if is_dir {
        (new & 0o444) >> 2
    } else if mode & 0o111 != 0 {
        new & 0o111
    } else {
        0
    };
    new & !0o111 | x
}

fn cstr(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn chmod(p: &Path, mode: u32) -> io::Result<()> {
    let c = cstr(p)?;
    // SAFETY: строка завершена нулём и живёт до конца вызова
    if unsafe { libc::fchmodat(libc::AT_FDCWD, c.as_ptr(), mode as libc::mode_t, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // старые ядра не умеют «не переходя по ссылке»; что это не ссылка, проверено выше
    if matches!(e.raw_os_error(), Some(n) if n == libc::EOPNOTSUPP || n == libc::ENOTSUP || n == libc::EINVAL || n == libc::ENOSYS) {
        return fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(mode));
    }
    Err(e)
}

/// Владелец меняется первым: смена владельца сбрасывает setuid, и права ставятся после неё.
fn set(p: &Path, old: &Old, mode: u32, uid: u32, gid: u32) -> io::Result<()> {
    let owner = (uid, gid) != (old.uid, old.gid);
    if owner {
        std::os::unix::fs::lchown(p, Some(uid), Some(gid))?;
    }
    if owner || mode != old.mode {
        chmod(p, mode)?;
    }
    Ok(())
}

fn state(p: &Path) -> io::Result<(Old, fs::Metadata)> {
    let m = fs::symlink_metadata(p)?;
    Ok((Old { path: p.into(), mode: m.mode() & 0o7777, uid: m.uid(), gid: m.gid() }, m))
}

pub fn run(c: &Change, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let (mut done, mut errs) = (vec![], vec![]);
    let mut stack: Vec<PathBuf> = c.items.iter().rev().cloned().collect();
    ctx.progress.total.store(stack.len() as u64, Relaxed);
    while let Some(p) = stack.pop() {
        if ctx.check().is_err() {
            break;
        }
        let r = state(&p).and_then(|(old, m)| {
            if m.is_symlink() {
                return Ok(()); // у ссылки своих прав нет
            }
            let mut mode = apply(old.mode, &c.bits);
            if c.recursive {
                mode = inside(old.mode, mode, m.is_dir());
            }
            let (uid, gid) = (c.owner.unwrap_or(old.uid), c.group.unwrap_or(old.gid));
            // сначала содержимое каталога: после смены прав войти в него можно и не суметь
            let kids = if c.recursive && m.is_dir() { fs::read_dir(&p).map(|d| d.flatten().map(|e| e.path()).collect()) } else { Ok(vec![]) };
            set(&p, &old, mode, uid, gid)?;
            if (mode, uid, gid) != (old.mode, old.uid, old.gid) {
                done.push(old);
            }
            let kids = match kids {
                Ok(k) => k,
                Err(_) => fs::read_dir(&p)?.flatten().map(|e| e.path()).collect(), // права только что открыли
            };
            ctx.progress.total.fetch_add(kids.len() as u64, Relaxed);
            stack.extend(kids);
            Ok(())
        });
        if let Err(e) = r {
            errs.push(format!("«{}»: {e}", p.display()));
        }
        ctx.progress.done.fetch_add(1, Relaxed);
    }
    if !done.is_empty() {
        ctx.undo.lock().unwrap().push(Step::Perms(done));
    }
    if ctx.cancel.is_cancelled() {
        bail!(CANCELLED);
    }
    fsops::finish(errs)?;
    Ok(c.items.clone())
}

/// Возвращает прежние права. Каталоги идут раньше содержимого, поэтому закрываются в конце.
pub fn restore(v: &[Old]) -> Result<Vec<PathBuf>> {
    let mut left: Vec<&Old> = v.iter().rev().collect();
    // закрытый каталог откроется в конце прохода, и вложенное вернётся в следующем
    loop {
        let (before, mut errs) = (left.len(), vec![]);
        left.retain(|o| {
            let r = state(&o.path).and_then(|(now, m)| if m.is_symlink() { Ok(()) } else { set(&o.path, &now, o.mode, o.uid, o.gid) });
            if let Err(e) = &r {
                errs.push(format!("«{}»: {e}", o.path.display()));
            }
            r.is_err()
        });
        if left.is_empty() || left.len() == before {
            fsops::finish(errs)?;
            break;
        }
    }
    Ok(v.first().map(|o| o.path.clone()).into_iter().collect())
}

/// Номер по имени или числу.
fn id(s: &str, find: impl Fn(&CStr) -> Option<u32>) -> Option<u32> {
    let c = CString::new(s).ok()?;
    // -1 для chown значит «не менять», как номер он недопустим
    find(&c).or_else(|| s.parse().ok().filter(|n| *n != u32::MAX))
}

pub fn uid(s: &str) -> Result<u32> {
    id(s, |c| {
        // SAFETY: указатель проверен; поле читается сразу, до других вызовов
        unsafe { libc::getpwnam(c.as_ptr()).as_ref().map(|p| p.pw_uid) }
    })
    .ok_or_else(|| anyhow!("{}", trf!("нет пользователя «{s}»", "no user “{s}”")))
}

pub fn gid(s: &str) -> Result<u32> {
    id(s, |c| {
        // SAFETY: как в uid
        unsafe { libc::getgrnam(c.as_ptr()).as_ref().map(|p| p.gr_gid) }
    })
    .ok_or_else(|| anyhow!("{}", trf!("нет группы «{s}»", "no group “{s}”")))
}

pub fn user_name(n: u32) -> String {
    // SAFETY: указатели проверены, строка копируется сразу
    unsafe { libc::getpwuid(n).as_ref().map(|p| CStr::from_ptr(p.pw_name).to_string_lossy().into_owned()) }.unwrap_or_else(|| n.to_string())
}

pub fn group_name(n: u32) -> String {
    // SAFETY: как в user_name
    unsafe { libc::getgrgid(n).as_ref().map(|p| CStr::from_ptr(p.gr_name).to_string_lossy().into_owned()) }.unwrap_or_else(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::Progress;
    use crate::CancellationToken;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    #[test]
    fn math() {
        assert_eq!(bits(&[0o750]), [true, true, true, true, false, true, false, false, false].map(Some));
        let b = bits(&[0o644, 0o600]);
        assert_eq!((b[0], b[2], b[3], b[4]), (Some(true), Some(false), None, Some(false)));
        assert_eq!((apply(0o4644, &b), apply(0o600, &b)), (0o4644, 0o600));
        assert_eq!((inside(0o644, 0o755, false), inside(0o700, 0o755, false), inside(0o700, 0o644, true)), (0o644, 0o755, 0o755));
        assert_eq!((uid("root").unwrap(), uid("12345").unwrap()), (0, 12345));
        assert!(uid("нет такого").is_err() && uid("4294967295").is_err() && gid("-1").is_err());
        assert_eq!(user_name(0), "root");
    }

    #[test]
    fn recursive_and_back() {
        let d = tempfile::tempdir().unwrap();
        let (top, f, x, out) = (d.path().join("t"), d.path().join("t/f"), d.path().join("t/x"), d.path().join("out"));
        fs::create_dir(&top).unwrap();
        for (p, m) in [(&f, 0o600), (&x, 0o700), (&out, 0o600)] {
            fs::write(p, "").unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        }
        fs::set_permissions(&top, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&out, top.join("link")).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().mode() & 0o7777;
        let (cancel, progress, undo) = (CancellationToken::new(), Progress::default(), Mutex::default());
        let ctx = Ctx { cancel: &cancel, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None };
        let c = Change { items: vec![top.clone()], bits: bits(&[0o644]), owner: None, group: None, recursive: true };
        run(&c, &ctx).unwrap();
        assert_eq!([mode(&top), mode(&f), mode(&x), mode(&out)], [0o755, 0o644, 0o644, 0o600]);
        let Some(Step::Perms(v)) = undo.lock().unwrap().pop() else { panic!() };
        assert_eq!(v.len(), 3);
        restore(&v).unwrap();
        assert_eq!([mode(&top), mode(&f), mode(&x)], [0o700, 0o600, 0o700]);
    }
}
