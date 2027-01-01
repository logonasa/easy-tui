//! Архивы через внешний 7-Zip. Пароль уходит в stdin и не виден в списке процессов.
use crate::{tr, trf};
use crate::fsops::{Ctx, CANCELLED};
use crate::naming::{reserve, unique_path};
use crate::proc;
use anyhow::{anyhow, bail, Context, Result};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, SystemTime};

pub const FORMATS: &[&str] = &["7z", "zip", "tar.gz", "tar.xz", "tar.bz2", "tar"];

pub fn find_7z(configured: &str) -> Option<PathBuf> {
    proc::first(configured, &["7zz", "7z", "7za"]).or_else(|| {
        ["C:\\Program Files\\7-Zip\\7z.exe", "C:\\Program Files (x86)\\7-Zip\\7z.exe"]
            .iter()
            .map(PathBuf::from)
            .find(|p| cfg!(windows) && p.is_file())
    })
}

/// Архив, внутри которого сжатый tar: распаковывается двумя 7z через трубу.
pub(crate) fn is_packed_tar(name: &str) -> bool {
    let n = name.to_lowercase();
    [".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tbz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.lzma"]
        .iter()
        .any(|e| n.ends_with(e))
}

pub fn is_archive(name: &str) -> bool {
    is_packed_tar(name)
        || crate::entry::has_ext(
            name,
            &["zip", "7z", "tar", "rar", "iso", "gz", "bz2", "xz", "zst", "cab", "jar", "apk", "deb", "rpm"],
        )
}

/// `проект.tar.gz` → `проект`.
pub fn stem(name: &str) -> &str {
    let (s, _) = crate::naming::split_name(name, false);
    s
}

pub fn needs_password(err: &str) -> bool {
    let e = err.to_lowercase();
    e.contains("password") || e.contains("break signaled")
}

pub struct Compress {
    pub dir: PathBuf,
    pub names: Vec<OsString>,
    /// Имя архива вместе с расширением.
    pub out_name: String,
    pub format: String,
    pub level: u8,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractTo {
    Here,
    Subdir,
}

pub struct Extract {
    pub archive: PathBuf,
    pub dest: PathBuf,
    pub to: ExtractTo,
    pub overwrite: bool,
    pub password: Option<String>,
}

pub(crate) fn feed_password(child: &mut Child, pw: Option<&str>) {
    if let Some(mut i) = child.stdin.take() {
        if let Some(p) = pw {
            // при создании 7z спрашивает пароль дважды; лишняя строка не мешает
            let _ = i.write_all(format!("{p}\n{p}\n").as_bytes());
        }
    }
}

/// Читает поток 7z, вылавливая `NN%` для прогресса, и возвращает остальной текст.
fn pump(mut r: impl Read, ctx: &Ctx) -> String {
    let mut buf = [0u8; 4096];
    let mut digits: Vec<u8> = Vec::new();
    let mut text = Vec::new();
    while let Ok(n) = r.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'%' {
                if let Some(p) = std::str::from_utf8(&digits).ok().and_then(|s| s.parse::<u64>().ok()) {
                    if p <= 100 {
                        ctx.progress.done.fetch_max(p, Relaxed);
                    }
                }
            }
            if b.is_ascii_digit() {
                digits.push(b);
            } else {
                digits.clear();
            }
            if b != 8 && text.len() < 64 * 1024 {
                text.push(b);
            }
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// Запуск отдельной группой: `7z` бывает скриптом, и пауза с отменой должны дойти до самого архиватора.
pub(crate) trait Launch {
    fn launch(&mut self) -> std::io::Result<Child>;
}
impl Launch for Command {
    fn launch(&mut self) -> std::io::Result<Child> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(self, 0);
        self.spawn()
    }
}

/// Сигнал группе из `launch`, а если процесс запущен без неё, то ему самому. Его ещё не дождались, номер занят им.
#[cfg(unix)]
fn signal(k: &Child, s: i32) {
    let id = k.id() as i32;
    // SAFETY: сигнал своим дочерним процессам
    unsafe {
        if libc::kill(-id, s) != 0 {
            libc::kill(id, s);
        }
    }
}

/// Завершает утилиту вместе со всеми, кого она запустила.
pub(crate) fn stop(k: &mut Child) {
    #[cfg(unix)]
    signal(k, libc::SIGKILL);
    let _ = k.kill();
    let _ = k.wait();
}

/// Замораживает процесс на время паузы или пускает дальше.
pub(crate) fn suspend(k: &Child, on: bool) {
    #[cfg(unix)]
    signal(k, if on { libc::SIGSTOP } else { libc::SIGCONT });
    #[cfg(windows)]
    {
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtSuspendProcess(process: std::os::windows::io::RawHandle) -> i32;
            fn NtResumeProcess(process: std::os::windows::io::RawHandle) -> i32;
        }
        let h = std::os::windows::io::AsRawHandle::as_raw_handle(k);
        // SAFETY: дескриптор принадлежит живому `Child`
        unsafe {
            if on { NtSuspendProcess(h) } else { NtResumeProcess(h) };
        }
    }
}

/// Ждёт все процессы конвейера, показывая прогресс первого.
pub(crate) fn wait(mut kids: Vec<Child>, ctx: &Ctx) -> Result<()> {
    ctx.progress.total.store(100, Relaxed);
    let result = std::thread::scope(|s| {
        let mut readers = Vec::new();
        for k in &mut kids {
            if let Some(e) = k.stderr.take() {
                readers.push(s.spawn(move || pump(e, ctx)));
            }
            if let Some(o) = k.stdout.take() {
                readers.push(s.spawn(move || pump(o, ctx)));
            }
        }
        let mut codes = vec![None; kids.len()];
        let mut asleep = false;
        while codes.iter().any(Option::is_none) {
            if ctx.cancel.is_cancelled() {
                // уже завершившиеся пропускаем: их номер мог достаться другому
                for (k, _) in kids.iter_mut().zip(&codes).filter(|x| x.1.is_none()) {
                    stop(k);
                }
                bail!(CANCELLED);
            }
            if ctx.progress.flow.paused() != asleep {
                asleep = !asleep;
                for (k, _) in kids.iter().zip(&codes).filter(|x| x.1.is_none()) {
                    suspend(k, asleep);
                }
            }
            for (k, c) in kids.iter_mut().zip(&mut codes) {
                if c.is_none() {
                    *c = k.try_wait()?;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let text: Vec<String> = readers.into_iter().filter_map(|r| r.join().ok()).collect();
        if codes.iter().flatten().all(|c| c.success()) {
            return Ok(());
        }
        let lines: Vec<&str> = text
            .iter()
            .flat_map(|t| t.lines())
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains('%'))
            .collect();
        Err(anyhow!("{}", trf!("7z завершился с ошибкой\n{}", "7z failed\n{}", lines.join("\n"))))
    });
    result
}

/// Сколько недописанный архив должен пролежать без изменений, чтобы считаться брошенным.
const STALE: Duration = Duration::from_secs(3600);

/// Номер процесса из имени временного архива `.easy-tui-<pid>-<имя>.<формат>`.
fn temp_owner(name: &str) -> Option<u32> {
    let (pid, rest) = name.strip_prefix(".easy-tui-")?.split_once('-')?;
    FORMATS.iter().any(|f| rest.strip_suffix(f).is_some_and(|r| r.ends_with('.'))).then(|| pid.parse().ok())?
}

#[cfg(unix)]
pub(crate) fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: сигнал 0 ничего не посылает, только проверяет, есть ли процесс
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}
/// Windows сама не даст удалить архив, который ещё пишет 7z.
#[cfg(not(unix))]
pub(crate) fn alive(pid: u32) -> bool {
    pid == std::process::id()
}

/// Убирает недописанные архивы, оставшиеся после аварийного завершения программы.
/// Возраст проверяется и при мёртвом процессе: в сетевой папке может паковать другой компьютер.
fn sweep(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(temp_owner) else { continue };
        let old = e.metadata().is_ok_and(|m| {
            m.is_file() && m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE)
        });
        if old && !alive(pid) {
            let _ = fs::remove_file(e.path());
        }
    }
}

pub fn compress(bin: &Path, c: &Compress, ctx: &Ctx) -> Result<PathBuf> {
    sweep(&c.dir);
    let tmp_name = format!(".easy-tui-{}-{}", std::process::id(), c.out_name);
    let tmp = unique_path(&c.dir, OsStr::new(&tmp_name), false);
    let r = compress_to(bin, c, &tmp, ctx).and_then(|_| {
        // готовый архив не затирает существующий файл с тем же именем
        let out = reserve(&c.dir, OsStr::new(&c.out_name), false)?;
        fs::rename(&tmp, &out).with_context(|| out.display().to_string())?;
        Ok(out)
    });
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn compress_to(bin: &Path, c: &Compress, tmp: &Path, ctx: &Ctx) -> Result<()> {
    let base = || {
        let mut k = Command::new(bin);
        // -spd: `*` и `?` в именах — обычные символы; после `--` не работает и `@список`
        k.current_dir(&c.dir).args(["a", "-y", "-spd", "-bso0"]);
        k
    };
    let level = format!("-mx={}", c.level.min(9));
    if let Some(packer) = c.format.strip_prefix("tar.") {
        if c.password.is_some() {
            bail!("{}", trf!("формат {} не поддерживает пароль", "{} archives do not support passwords", c.format));
        }
        let t = match packer {
            "gz" => "-tgzip",
            "bz2" => "-tbzip2",
            "xz" => "-txz",
            other => bail!("{}", trf!("формат tar.{other} не поддерживается", "tar.{other} is not supported")),
        };
        let mut a = base()
            .args(["-ttar", "-so", "-bsp2", "--", "data.tar"])
            .args(&c.names)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .launch()?;
        let pipe = a.stdout.take().expect("pipe");
        // у gzip и bzip2 нет уровня 0
        let lvl = if c.level == 0 { "-mx=1".into() } else { level };
        let b = base()
            .args([t, "-si", "-bsp0", &lvl, "--"])
            .arg(tmp)
            .stdin(pipe)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .launch();
        let b = match b {
            Ok(b) => b,
            Err(e) => {
                stop(&mut a);
                return Err(e.into());
            }
        };
        return wait(vec![a, b], ctx);
    }
    let mut k = base();
    k.arg(format!("-t{}", c.format)).arg("-bsp1");
    if c.format != "tar" {
        k.arg(level);
    }
    if let Some(pw) = &c.password {
        if c.format == "zip" && !pw.is_ascii() {
            bail!("{}", tr!("пароль для zip может состоять только из латиницы, цифр и знаков; для кириллицы выберите 7z", "zip passwords can only contain ASCII letters, digits and symbols; use 7z for anything else"));
        }
        match c.format.as_str() {
            "7z" => k.args(["-p", "-mhe=on"]),
            "zip" => k.args(["-p", "-mem=AES256"]),
            f => bail!("{}", trf!("формат {f} не поддерживает пароль", "{f} archives do not support passwords")),
        };
    }
    let mut k = k
        .arg("--")
        .arg(tmp)
        .args(&c.names)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .launch()?;
    feed_password(&mut k, c.password.as_deref());
    wait(vec![k], ctx)
}

pub fn extract(bin: &Path, x: &Extract, ctx: &Ctx) -> Result<PathBuf> {
    let name = x.archive.file_name().context(tr!("нет имени архива", "the archive has no name"))?.to_string_lossy().into_owned();
    let mut created = None;
    let dest = match x.to {
        ExtractTo::Here => x.dest.clone(),
        ExtractTo::Subdir if x.overwrite => {
            let d = x.dest.join(stem(&name));
            if fs::symlink_metadata(&d).is_err() {
                fs::create_dir(&d).with_context(|| d.display().to_string())?;
                created = Some(d.clone());
            }
            d
        }
        ExtractTo::Subdir => {
            let d = reserve(&x.dest, OsStr::new(stem(&name)), true)?;
            created = Some(d.clone());
            d
        }
    };
    let mut out = OsString::from("-o");
    out.push(&dest);
    // -aou сам дописывает `_1` к совпавшим именам
    let mode = if x.overwrite { "-aoa" } else { "-aou" };
    let run = || -> Result<()> {
        if is_packed_tar(&name) {
            let mut a = Command::new(bin)
                .args(["x", "-so", "-bsp2", "--"])
                .arg(&x.archive)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .launch()?;
            let pipe = a.stdout.take().expect("pipe");
            let b = Command::new(bin)
                .args(["x", "-si", "-ttar", "-y", "-bso0", "-bsp0", mode])
                .arg(&out)
                .stdin(pipe)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .launch();
            let b = match b {
                Ok(b) => b,
                Err(e) => {
                    stop(&mut a);
                    return Err(e.into());
                }
            };
            return wait(vec![a, b], ctx);
        }
        let mut k = Command::new(bin);
        k.args(["x", "-y", "-bso0", "-bsp1", mode]).arg(&out);
        let mut k = k
            .arg("--")
            .arg(&x.archive)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .launch()?;
        feed_password(&mut k, x.password.as_deref());
        wait(vec![k], ctx)
    };
    let r = run();
    if r.is_err() {
        if let Some(d) = created {
            // каталог создан нами только что, внутри лишь недораспакованное
            let _ = fs::remove_dir_all(d);
        }
    }
    r.map(|_| dest)
}

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed: Option<u64>,
    pub mtime: Option<SystemTime>,
    pub encrypted: bool,
}

/// Время из списка 7z, местное: `2026-12-26 00:07:42.93`.
fn local_time(s: &str) -> Option<SystemTime> {
    use chrono::TimeZone;
    let t = chrono::NaiveDateTime::parse_from_str(s.get(..19)?, "%Y-%m-%d %H:%M:%S").ok()?;
    chrono::Local.from_local_datetime(&t).earliest().map(SystemTime::from)
}

/// Разбор `7z l -slt -ba`.
pub fn parse_listing(s: &str) -> Vec<Item> {
    let mut v: Vec<Item> = Vec::new();
    for l in s.lines() {
        let Some((k, val)) = l.split_once(" =") else { continue };
        // имя может само начинаться с пробела
        let val = val.strip_prefix(' ').unwrap_or(val);
        if k == "Path" {
            v.push(Item { path: val.into(), ..Item::default() });
        } else if let Some(i) = v.last_mut() {
            match k {
                "Size" => i.size = val.parse().unwrap_or(0),
                "Packed Size" => i.packed = val.parse().ok(),
                "Folder" => i.is_dir = val == "+",
                "Modified" => i.mtime = local_time(val),
                "Encrypted" => i.encrypted = val == "+",
                "Attributes" if val.starts_with('D') => i.is_dir = true,
                _ => {}
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_archive("a.tar.zst") && is_archive("B.ZIP") && !is_archive("a.txt"));
        assert_eq!(stem("проект.tar.gz"), "проект");
        assert_eq!(stem("a.7z"), "a");
    }

    #[cfg(unix)]
    #[test]
    fn sweeps_only_abandoned_archives() {
        let d = tempfile::tempdir().unwrap();
        let mut kid = Command::new("true").spawn().unwrap();
        kid.wait().unwrap();
        let (dead, live) = (kid.id(), std::process::id());
        let put = |name: String, age: u64| {
            let f = fs::File::create(d.path().join(&name)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap();
            name
        };
        let gone = [put(format!(".easy-tui-{dead}-a-б.7z"), 7200), put(format!(".easy-tui-{dead}-a_1.tar.gz"), 7200)];
        let kept = [
            put(format!(".easy-tui-{dead}-new.7z"), 60),
            put(format!(".easy-tui-{live}-busy.7z"), 7200),
            put(format!(".easy-tui-{dead}-notes.txt"), 7200),
            put(".easy-tui-mine-a.7z".into(), 7200),
            put("a.7z".into(), 7200),
        ];
        sweep(d.path());
        assert!(gone.iter().all(|n| !d.path().join(n).exists()));
        assert!(kept.iter().all(|n| d.path().join(n).exists()));
    }

    #[test]
    fn listing() {
        let v = parse_listing("Path = d\nFolder = +\nSize = 0\n\nPath = d/a = b\nFolder = -\nSize = 12\nPacked Size = 7\nModified = 2026-12-26 00:07:42.93\nEncrypted = +\nPath =  x\n");
        assert!(v[0].is_dir && v[1].encrypted && v[1].mtime.is_some() && v[0].mtime.is_none());
        assert_eq!(v[2].path, " x");
        assert_eq!((v[1].path.as_str(), v[1].size, v[1].packed), ("d/a = b", 12, Some(7)));
    }
}
