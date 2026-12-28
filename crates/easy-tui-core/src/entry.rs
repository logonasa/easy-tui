//! Чтение каталогов и сортировка.
use crate::CancellationToken;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// Каталог или симлинк на каталог.
    pub is_dir: bool,
    pub is_link: bool,
    pub link_target: Option<PathBuf>,
    pub broken: bool,
    pub is_exec: bool,
    /// Для каталогов `None`, пока размер не подсчитан.
    pub size: Option<u64>,
    pub mtime: Option<SystemTime>,
    pub btime: Option<SystemTime>,
    pub mode: Option<u32>,
    pub hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortBy {
    Name,
    Mtime,
    Ctime,
    Size,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    /// Перевёрнут ли порядок относительно естественного для режима.
    pub invert: bool,
    pub dirs_first: bool,
}

impl Sort {
    pub fn label(&self) -> String {
        let (name, desc) = match self.by {
            SortBy::Name => ("name", false),
            SortBy::Mtime => ("mtime", true),
            SortBy::Ctime => ("ctime", true),
            SortBy::Size => ("size", true),
        };
        format!("{name}{}", if desc != self.invert { "↓" } else { "↑" })
    }
}

/// Время создания; где ФС его не хранит — `ctime`, затем `mtime`.
pub fn birthtime(m: &Metadata) -> Option<SystemTime> {
    if let Ok(t) = m.created() {
        return Some(t);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.ctime() > 0 {
            let d = std::time::Duration::new(m.ctime() as u64, m.ctime_nsec() as u32);
            return Some(SystemTime::UNIX_EPOCH + d);
        }
    }
    m.modified().ok()
}

impl Entry {
    pub fn read(path: PathBuf) -> io::Result<Entry> {
        let lmeta = fs::symlink_metadata(&path)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let is_link = lmeta.file_type().is_symlink();
        let target = if is_link { fs::metadata(&path).ok() } else { None };
        let broken = is_link && target.is_none();
        let meta = target.unwrap_or(lmeta);
        let is_dir = meta.is_dir();
        #[cfg(unix)]
        let mode = Some(std::os::unix::fs::MetadataExt::mode(&meta));
        #[cfg(not(unix))]
        let mode = None;
        let is_exec = !is_dir
            && match mode {
                Some(m) => meta.is_file() && m & 0o111 != 0,
                None => has_ext(&name, &["exe", "bat", "cmd", "ps1", "com"]),
            };
        #[cfg(windows)]
        let hidden =
            name.starts_with('.') || std::os::windows::fs::MetadataExt::file_attributes(&meta) & 2 != 0;
        #[cfg(not(windows))]
        let hidden = name.starts_with('.');
        Ok(Entry {
            link_target: if is_link { fs::read_link(&path).ok() } else { None },
            is_dir,
            is_link,
            broken,
            is_exec,
            size: (!is_dir).then_some(meta.len()),
            mtime: meta.modified().ok(),
            btime: birthtime(&meta),
            mode,
            hidden,
            name,
            path,
        })
    }

    pub fn ext(&self) -> String {
        ext_of(&self.name)
    }
}

pub fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn has_ext(name: &str, list: &[&str]) -> bool {
    list.contains(&ext_of(name).as_str())
}

pub fn read_dir(dir: &Path, cancel: &CancellationToken) -> io::Result<Vec<Entry>> {
    if crate::trashcan::is_root(dir) {
        return crate::trashcan::read_dir();
    }
    if let Some(r) = crate::arcfs::read_dir(dir, cancel) {
        return r;
    }
    let mut out = Vec::new();
    for (i, e) in fs::read_dir(dir)?.enumerate() {
        if i % 256 == 0 && cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        // файл мог исчезнуть между readdir и stat — это не ошибка каталога
        if let Ok(e) = Entry::read(e?.path()) {
            out.push(e);
        }
    }
    Ok(out)
}

/// Сравнение имён с учётом чисел: `img2` раньше `img10`; регистр не важен.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(|c| c.is_ascii_digit()) {
                        if !(s.is_empty() && c == '0') {
                            s.push(c);
                        }
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(&n));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

pub fn sort(v: &mut [Entry], s: Sort) {
    v.sort_by(|a, b| {
        if s.dirs_first && a.is_dir != b.is_dir {
            return b.is_dir.cmp(&a.is_dir);
        }
        let o = match s.by {
            SortBy::Name => natural_cmp(&a.name, &b.name),
            SortBy::Mtime => b.mtime.cmp(&a.mtime),
            SortBy::Ctime => b.btime.cmp(&a.btime),
            SortBy::Size => b.size.cmp(&a.size),
        };
        let o = if s.invert { o.reverse() } else { o };
        o.then_with(|| natural_cmp(&a.name, &b.name))
    });
}

/// Рекурсивный размер без перехода по симлинкам. `None` — отменено.
pub fn dir_size(p: &Path, cancel: &CancellationToken) -> Option<u64> {
    let mut total = 0u64;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.is_cancelled() {
            return None;
        }
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    Some(total)
}

pub fn human_size(n: u64) -> String {
    const U: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut f = n as f64;
    let mut i = 0;
    while f >= 1000.0 && i < U.len() - 1 {
        f /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}B")
    } else if f < 10.0 {
        format!("{f:.1}{}", U[i])
    } else {
        format!("{f:.0}{}", U[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn e(name: &str, dir: bool, size: Option<u64>, m: u64, b: u64) -> Entry {
        let t = |s| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        Entry {
            name: name.into(),
            path: name.into(),
            is_dir: dir,
            is_link: false,
            link_target: None,
            broken: false,
            is_exec: false,
            size,
            mtime: t(m),
            btime: t(b),
            mode: None,
            hidden: false,
        }
    }
    fn order(by: SortBy, invert: bool, dirs_first: bool) -> Vec<String> {
        let mut v = vec![
            e("img10", false, Some(5), 30, 1),
            e("img2", false, Some(50), 10, 3),
            e("Dir", true, None, 20, 2),
            e("same", false, Some(5), 30, 1),
        ];
        sort(&mut v, Sort { by, invert, dirs_first });
        v.into_iter().map(|e| e.name).collect()
    }

    #[test]
    fn sorts() {
        assert_eq!(order(SortBy::Mtime, false, false), ["img10", "same", "Dir", "img2"]);
        assert_eq!(order(SortBy::Mtime, true, false), ["img2", "Dir", "img10", "same"]);
        assert_eq!(order(SortBy::Ctime, false, false), ["img2", "Dir", "img10", "same"]);
        assert_eq!(order(SortBy::Size, false, false), ["img2", "img10", "same", "Dir"]);
        assert_eq!(order(SortBy::Size, false, true), ["Dir", "img2", "img10", "same"]);
        assert_eq!(order(SortBy::Name, false, true), ["Dir", "img2", "img10", "same"]);
    }

    #[test]
    fn natural() {
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("a02", "a2"), Ordering::Less);
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater);
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
    }

    #[test]
    fn birthtime_always_has_value() {
        let f = tempfile::NamedTempFile::new().unwrap();
        assert!(birthtime(&f.as_file().metadata().unwrap()).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn links() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        fs::write(d.path().join("sub/f"), b"12345").unwrap();
        std::os::unix::fs::symlink("sub", d.path().join("ok")).unwrap();
        std::os::unix::fs::symlink("nope", d.path().join("bad")).unwrap();
        let c = CancellationToken::new();
        let v = read_dir(d.path(), &c).unwrap();
        let by = |n: &str| v.iter().find(|e| e.name == n).unwrap();
        assert!(by("ok").is_dir && by("ok").is_link && !by("ok").broken);
        assert!(by("bad").broken && !by("bad").is_dir);
        assert_eq!(dir_size(d.path(), &c), Some(5));
        c.cancel();
        assert!(read_dir(d.path(), &c).is_err());
        assert_eq!(dir_size(d.path(), &c), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(999), "999B");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(142 * 1024 * 1024), "142M");
    }
}
