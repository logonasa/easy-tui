//! Снимок папки: имена, размеры и время изменения. По нему видно, что с тех пор появилось, изменилось и пропало.
use crate::{state, tr, trf, CancellationToken};
use anyhow::{bail, Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8] = b"easy-tui snapshot 1\n";
/// Больше объектов не запоминаем: список занял бы сотни мегабайт памяти.
const MAX: usize = 2_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rec {
    pub is_dir: bool,
    pub size: u64,
    /// Миллисекунды от 1970 года.
    pub mtime: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snap {
    pub at: SystemTime,
    pub items: HashMap<PathBuf, Rec>,
    /// Папки, куда заглянуть не удалось или не следовало: чужие и другие диски.
    pub skipped: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    New,
    Changed,
    Gone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub rel: PathBuf,
    pub kind: Kind,
    pub is_dir: bool,
    /// Прежний размер, если он стал другим.
    pub was: Option<u64>,
    pub size: u64,
    pub mtime: Option<SystemTime>,
    /// Сколько всего внутри новой или пропавшей папки.
    pub inside: usize,
}

pub fn default_dir() -> Option<PathBuf> {
    state::file("snapshots")
}

fn millis(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

fn time(ms: i64) -> Option<SystemTime> {
    let d = Duration::from_millis(ms.unsigned_abs());
    if ms < 0 { UNIX_EPOCH.checked_sub(d) } else { UNIX_EPOCH.checked_add(d) }
}

fn device(_m: &Metadata) -> u64 {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::dev(_m);
    #[cfg(not(unix))]
    0
}

/// Обходит папку. На другие диски, подключённые внутри неё, не переходит.
pub fn take(dir: &Path, cancel: &CancellationToken, files: &AtomicU64) -> Result<Snap> {
    let dev = device(&fs::metadata(dir)?);
    let mut s = Snap { at: SystemTime::now(), items: HashMap::new(), skipped: vec![] };
    let mut stack = vec![PathBuf::new()];
    while let Some(d) = stack.pop() {
        let list = match fs::read_dir(dir.join(&d)) {
            Ok(l) => l,
            Err(e) if d.as_os_str().is_empty() => return Err(e.into()),
            Err(_) => {
                s.skipped.push(d);
                continue;
            }
        };
        for e in list {
            if cancel.is_cancelled() {
                bail!("cancelled");
            }
            let Ok(e) = e else {
                // часть папки не прочиталась: судить о ней нельзя
                s.skipped.push(d.clone());
                break;
            };
            let Ok(m) = e.metadata() else { continue };
            let rel = d.join(e.file_name());
            let is_dir = m.is_dir();
            if is_dir && device(&m) != dev {
                s.skipped.push(rel.clone());
            } else if is_dir {
                stack.push(rel.clone());
            }
            let mtime = m.modified().map_or(0, millis);
            s.items.insert(rel, Rec { is_dir, size: if is_dir { 0 } else { m.len() }, mtime });
            files.fetch_add(1, Relaxed);
            if s.items.len() > MAX {
                bail!("{}", trf!("в папке больше {MAX} файлов, для снимка это слишком много", "more than {MAX} files, too many for a snapshot"));
            }
        }
    }
    Ok(s)
}

/// Что изменилось между снимками. Новая или пропавшая папка — одна строка, а не все её файлы.
pub fn compare(old: &Snap, new: &Snap) -> Vec<Change> {
    let skipped = |s: &Snap, p: &Path| !s.skipped.is_empty() && p.ancestors().skip(1).any(|a| s.skipped.iter().any(|x| x == a));
    // есть только в `a`; `inside` считается по ближайшей к корню папке
    let only = |a: &Snap, b: &Snap, kind: Kind| {
        let mut tops: HashMap<&Path, usize> = HashMap::new();
        for p in a.items.keys().filter(|p| !b.items.contains_key(*p) && !skipped(b, p)) {
            let top = p.ancestors().take_while(|x| !x.as_os_str().is_empty() && !b.items.contains_key(*x)).last().unwrap_or(p);
            *tops.entry(top).or_default() += usize::from(top != p.as_path());
        }
        tops.into_iter()
            .map(|(p, inside)| {
                let r = a.items[p];
                Change { rel: p.into(), kind, is_dir: r.is_dir, was: None, size: r.size, mtime: time(r.mtime), inside }
            })
            .collect::<Vec<_>>()
    };
    let mut v = only(new, old, Kind::New);
    v.extend(only(old, new, Kind::Gone));
    for (p, n) in &new.items {
        let Some(o) = old.items.get(p) else { continue };
        // у папки время меняется от каждого файла в ней, и они уже есть в списке
        if o.is_dir != n.is_dir || !n.is_dir && o != n {
            let was = (o.size != n.size).then_some(o.size);
            v.push(Change { rel: p.clone(), kind: Kind::Changed, is_dir: n.is_dir, was, size: n.size, mtime: time(n.mtime), inside: 0 });
        }
    }
    v.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.rel.cmp(&b.rel)));
    v
}

fn file(store: &Path, dir: &Path) -> PathBuf {
    let real = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let h = Sha256::digest(real.as_os_str().as_encoded_bytes());
    store.join(h[..16].iter().map(|b| format!("{b:02x}")).collect::<String>() + ".gz")
}

fn put_path(out: &mut Vec<u8>, p: &Path) {
    #[cfg(unix)]
    let b = std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str());
    #[cfg(not(unix))]
    let s = p.to_string_lossy();
    #[cfg(not(unix))]
    let b = s.as_bytes();
    out.extend((b.len() as u32).to_le_bytes());
    out.extend(b);
}

pub fn save(store: &Path, dir: &Path, s: &Snap) -> Result<()> {
    let mut b = MAGIC.to_vec();
    b.extend(millis(s.at).to_le_bytes());
    b.extend((s.skipped.len() as u64).to_le_bytes());
    s.skipped.iter().for_each(|p| put_path(&mut b, p));
    b.extend((s.items.len() as u64).to_le_bytes());
    for (p, r) in &s.items {
        b.push(r.is_dir as u8);
        b.extend(r.size.to_le_bytes());
        b.extend(r.mtime.to_le_bytes());
        put_path(&mut b, p);
    }
    let mut z = GzEncoder::new(Vec::new(), Compression::fast());
    z.write_all(&b)?;
    Ok(state::write(&file(store, dir), &z.finish()?)?)
}

struct Input<R>(R);
impl<R: Read> Input<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0; N];
        self.0.read_exact(&mut b)?;
        Ok(b)
    }
    fn num(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn path(&mut self) -> Result<PathBuf> {
        let n = u32::from_le_bytes(self.bytes()?) as u64;
        let mut b = Vec::new();
        self.0.by_ref().take(n).read_to_end(&mut b)?;
        if b.len() as u64 != n {
            bail!("unexpected end");
        }
        #[cfg(unix)]
        return Ok(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(b).into());
        #[cfg(not(unix))]
        Ok(String::from_utf8(b)?.into())
    }
}

/// Прежний снимок папки, если он есть.
pub fn load(store: &Path, dir: &Path) -> Result<Option<Snap>> {
    let f = match fs::File::open(file(store, dir)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut r = Input(BufReader::new(GzDecoder::new(f)));
    let mut read = || -> Result<Snap> {
        if r.bytes::<{ MAGIC.len() }>()? != MAGIC {
            bail!("unknown format");
        }
        let at = time(r.num()? as i64).context("bad time")?;
        let skipped = (0..r.num()?).map(|_| r.path()).collect::<Result<_>>()?;
        let n = r.num()?;
        let mut items = HashMap::new();
        for _ in 0..n {
            let is_dir = r.bytes::<1>()?[0] == 1;
            let (size, mtime) = (r.num()?, r.num()? as i64);
            items.insert(r.path()?, Rec { is_dir, size, mtime });
        }
        Ok(Snap { at, items, skipped })
    };
    read().map(Some).context(tr!("прежний снимок повреждён", "the previous snapshot is damaged"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(d: &Path) -> Snap {
        take(d, &CancellationToken::new(), &AtomicU64::new(0)).unwrap()
    }

    #[test]
    fn finds_what_changed() {
        let t = tempfile::tempdir().unwrap();
        let (d, store) = (t.path().join("папка"), t.path().join("store"));
        for f in ["a/same", "a/grown", "a/touched", "a/gone", "old/x/y", "old/z", "swap"] {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            fs::write(d.join(f), "1").unwrap();
        }
        assert_eq!(load(&store, &d).unwrap(), None);
        let old = shot(&d);
        save(&store, &d, &old).unwrap();
        let back = load(&store, &d).unwrap().unwrap();
        assert_eq!((back.items.clone(), millis(back.at)), (old.items, millis(old.at)));
        assert_eq!(compare(&back, &shot(&d)), []);

        fs::write(d.join("a/grown"), "123").unwrap();
        fs::OpenOptions::new().write(true).open(d.join("a/touched")).unwrap().set_modified(UNIX_EPOCH).unwrap();
        fs::remove_file(d.join("a/gone")).unwrap();
        fs::remove_dir_all(d.join("old")).unwrap();
        fs::remove_file(d.join("swap")).unwrap();
        fs::create_dir_all(d.join("swap")).unwrap();
        fs::create_dir_all(d.join("new/in")).unwrap();
        fs::write(d.join("new/in/f"), "").unwrap();
        fs::write(d.join("новый"), "12").unwrap();
        let v = compare(&back, &shot(&d));
        let got: Vec<_> = v.iter().map(|c| (c.kind, c.rel.to_str().unwrap().replace('\\', "/"), c.was, c.size, c.inside)).collect();
        use Kind::*;
        assert_eq!(got, [
            (New, "new".into(), None, 0, 2),
            (New, "новый".into(), None, 2, 0),
            (Changed, "a/grown".into(), Some(1), 3, 0),
            (Changed, "a/touched".into(), None, 1, 0),
            (Changed, "swap".into(), Some(1), 0, 0),
            (Gone, "a/gone".into(), None, 1, 0),
            (Gone, "old".into(), None, 0, 3),
        ]);
    }

    #[test]
    fn closed_folder_is_not_gone() {
        let rec = |d| Rec { is_dir: d, size: 1, mtime: 5 };
        let snap = |v: &[(&str, bool)], skipped: &[&str]| Snap {
            at: UNIX_EPOCH,
            items: v.iter().map(|(p, d)| (PathBuf::from(p), rec(*d))).collect(),
            skipped: skipped.iter().map(PathBuf::from).collect(),
        };
        let open = snap(&[("secret", true), ("secret/a", false), ("secret/b", true), ("secret/b/c", false)], &[]);
        let closed = snap(&[("secret", true)], &["secret"]);
        assert_eq!(compare(&open, &closed), []);
        assert_eq!(compare(&closed, &open), []);
    }

    #[test]
    fn damaged_and_strange_names() {
        let t = tempfile::tempdir().unwrap();
        let mut s = shot(t.path());
        #[cfg(unix)]
        s.items.insert(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(b"\xff\n \"".to_vec()).into(), Rec { is_dir: false, size: u64::MAX, mtime: -7 });
        s.skipped.push("x".into());
        s.at = time(millis(s.at)).unwrap();
        let store = t.path().join("s");
        save(&store, t.path(), &s).unwrap();
        assert_eq!(load(&store, t.path()).unwrap().unwrap(), s);
        let f = file(&store, t.path());
        let b = fs::read(&f).unwrap();
        fs::write(&f, &b[..b.len() / 2]).unwrap();
        assert!(load(&store, t.path()).is_err());
    }
}
