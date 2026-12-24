//! Что занимает место: один обход дерева, дальше по нему можно ходить без нового подсчёта.
use crate::CancellationToken;
use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Usage {
    pub root: PathBuf,
    dirs: Mutex<HashMap<PathBuf, u64>>,
    /// Файлы, у которых несколько имён: место занимает только первое.
    links: Mutex<HashSet<(u64, u64)>>,
    pub files: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    /// Другой диск, подключённый внутри дерева: в подсчёт не входит.
    pub foreign: bool,
}

/// Место на диске, а не длина файла: у разреженных файлов они разные.
fn on_disk(m: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::blocks(m) * 512
    }
    #[cfg(not(unix))]
    m.len()
}

fn device(_m: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::dev(_m)
    }
    #[cfg(not(unix))]
    0
}

/// Номер файла, у которого больше одного имени.
fn shared(_m: &Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (_m.nlink() > 1 && !_m.is_dir()).then(|| (_m.dev(), _m.ino()))
    }
    #[cfg(not(unix))]
    None
}

impl Usage {
    pub fn new(root: PathBuf) -> Usage {
        Usage { root, dirs: Default::default(), links: Default::default(), files: AtomicU64::new(0) }
    }

    fn add(&self, dir: &Path, n: u64) {
        let mut d = self.dirs.lock().unwrap();
        for a in dir.ancestors() {
            *d.entry(a.to_path_buf()).or_default() += n;
            if a == self.root {
                break;
            }
        }
    }

    /// Обход. `tick` вызывается несколько раз в секунду.
    pub fn scan(&self, cancel: &CancellationToken, tick: impl Fn()) {
        let Ok(root) = fs::metadata(&self.root) else { return };
        let dev = device(&root);
        let mut last = Instant::now();
        let mut stack = vec![self.root.clone()];
        while let Some(d) = stack.pop() {
            if cancel.is_cancelled() {
                return;
            }
            let mut n = 0;
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let Ok(m) = e.metadata() else { continue };
                if m.is_dir() {
                    if device(&m) == dev {
                        n += on_disk(&m);
                        stack.push(e.path());
                    }
                    continue;
                }
                self.files.fetch_add(1, Relaxed);
                if shared(&m).is_none_or(|k| self.links.lock().unwrap().insert(k)) {
                    n += on_disk(&m);
                }
            }
            self.add(&d, n);
            if last.elapsed() > Duration::from_millis(250) {
                last = Instant::now();
                tick();
            }
        }
    }

    /// Содержимое каталога, самое большое сверху.
    pub fn list(&self, dir: &Path) -> std::io::Result<Vec<Item>> {
        let dev = fs::metadata(&self.root).map(|m| device(&m)).unwrap_or(0);
        let mut v = vec![];
        for e in fs::read_dir(dir)?.flatten() {
            let Ok(m) = e.metadata() else { continue };
            let (path, is_dir) = (e.path(), m.is_dir());
            let foreign = is_dir && device(&m) != dev;
            let size = if is_dir { self.dirs.lock().unwrap().get(&path).copied().unwrap_or(0) } else { on_disk(&m) };
            v.push(Item { path, is_dir, size, foreign });
        }
        v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        Ok(v)
    }

    pub fn total(&self, dir: &Path) -> u64 {
        self.dirs.lock().unwrap().get(dir).copied().unwrap_or(0)
    }

    /// Объект удалён: вычитает его из всех каталогов выше.
    pub fn forget(&self, p: &Path, size: u64) {
        let mut d = self.dirs.lock().unwrap();
        d.retain(|k, _| !k.starts_with(p));
        for a in p.ancestors().skip(1) {
            if let Some(n) = d.get_mut(a) {
                *n = n.saturating_sub(size);
            }
            if a == self.root {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_forgets() {
        let d = tempfile::tempdir().unwrap();
        let p = |s: &str| d.path().join(s);
        fs::create_dir_all(p("big/in")).unwrap();
        fs::create_dir(p("small")).unwrap();
        fs::write(p("big/in/f"), vec![1u8; 300_000]).unwrap();
        fs::write(p("small/f"), vec![1u8; 50_000]).unwrap();
        #[cfg(unix)]
        {
            fs::hard_link(p("big/in/f"), p("big/in/same")).unwrap();
            std::os::unix::fs::symlink("/", p("small/loop")).unwrap();
        }
        let u = Usage::new(d.path().into());
        u.scan(&CancellationToken::new(), || {});
        let v = u.list(d.path()).unwrap();
        assert_eq!(v.iter().map(|i| i.path.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), ["big", "small"]);
        assert!((300_000..450_000).contains(&v[0].size), "жёсткая ссылка посчитана один раз: {}", v[0].size);
        assert!(v[1].size < 150_000);
        let before = u.total(d.path());
        assert!(before >= v[0].size + v[1].size);
        u.forget(&v[0].path, v[0].size);
        assert_eq!(u.total(d.path()), before - v[0].size);
        assert_eq!(u.total(&p("big/in")), 0);
    }
}
