//! Одинаковые файлы: сначала по размеру, потом по началу, потом по всему содержимому.
use crate::sums::sha256;
use crate::CancellationToken;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub size: u64,
    /// Самый старый файл первый.
    pub files: Vec<Copy>,
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub done: AtomicU64,
    pub total: AtomicU64,
}

const HEAD: u64 = 64 * 1024;

fn split(g: Vec<Copy>, limit: u64, c: &CancellationToken, p: &Progress) -> Vec<Vec<Copy>> {
    let mut by: HashMap<[u8; 32], Vec<Copy>> = HashMap::new();
    for f in g {
        // нечитаемый файл просто не участвует
        if let Ok(h) = sha256(&f.path, limit, c, |n| {
            p.done.fetch_add(n, Relaxed);
        }) {
            by.entry(h).or_default().push(f);
        }
    }
    by.into_values().filter(|v| v.len() > 1).collect()
}

/// Обходит `base`, кроме каталогов `.git`: их содержимое трогать нельзя. Пустые файлы и симлинки пропускает.
pub fn find(base: &Path, cancel: &CancellationToken, p: &Progress) -> Vec<Group> {
    let mut by_size: HashMap<u64, Vec<Copy>> = HashMap::new();
    #[cfg_attr(not(unix), allow(unused_mut, unused_variables))]
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            if cancel.is_cancelled() {
                return vec![];
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if e.file_name() != ".git" {
                    stack.push(e.path());
                }
            } else if m.is_file() && m.len() > 0 {
                p.files.fetch_add(1, Relaxed);
                #[cfg(unix)]
                {
                    // второе имя того же файла места не занимает
                    use std::os::unix::fs::MetadataExt;
                    if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
                        continue;
                    }
                }
                by_size.entry(m.len()).or_default().push(Copy { path: e.path(), mtime: m.modified().ok() });
            }
        }
    }
    by_size.retain(|_, v| v.len() > 1);
    p.total.store(by_size.iter().map(|(s, v)| (*s).min(HEAD) * v.len() as u64).sum(), Relaxed);
    let mut heads: Vec<(u64, Vec<Copy>)> = vec![];
    for (size, v) in by_size {
        heads.extend(split(v, HEAD, cancel, p).into_iter().map(|g| (size, g)));
    }
    p.total.fetch_add(heads.iter().filter(|g| g.0 > HEAD).map(|g| g.0 * g.1.len() as u64).sum(), Relaxed);
    let mut out = vec![];
    for (size, v) in heads {
        let v = if size > HEAD { split(v, u64::MAX, cancel, p) } else { vec![v] };
        for mut files in v {
            files.sort_by(|a, b| a.mtime.cmp(&b.mtime).then_with(|| a.path.cmp(&b.path)));
            out.push(Group { size, files });
        }
    }
    if cancel.is_cancelled() {
        return vec![];
    }
    out.sort_by(|a, b| {
        let waste = |g: &Group| g.size * (g.files.len() as u64 - 1);
        waste(b).cmp(&waste(a)).then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });
    out
}

/// Перед удалением: с момента поиска файл не менялся.
pub fn unchanged(f: &Copy, size: u64) -> bool {
    fs::symlink_metadata(&f.path).is_ok_and(|m| m.is_file() && m.len() == size && m.modified().ok() == f.mtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_real_copies() {
        let d = tempfile::tempdir().unwrap();
        let p = |s: &str| d.path().join(s);
        fs::create_dir_all(p("sub/.git")).unwrap();
        let big = vec![7u8; 200_000];
        let mut tail = big.clone();
        tail[199_999] = 8;
        for (n, b) in [("a", &big), ("sub/другое имя", &big), ("tail", &tail), ("sub/.git/x", &big)] {
            fs::write(p(n), b).unwrap();
        }
        for n in ["s1", "s2", "sub/s3"] {
            fs::write(p(n), "small").unwrap();
        }
        fs::write(p("e1"), "").unwrap();
        fs::write(p("e2"), "").unwrap();
        #[cfg(unix)]
        fs::hard_link(p("tail"), p("tail2")).unwrap();
        let g = find(d.path(), &CancellationToken::new(), &Progress::default());
        assert_eq!(g.iter().map(|g| (g.size, g.files.len())).collect::<Vec<_>>(), [(200_000, 2), (5, 3)]);
        assert!(unchanged(&g[1].files[0], 5));
        fs::write(&g[1].files[0].path, "SMALL!").unwrap();
        assert!(!unchanged(&g[1].files[0], 5));
        let c = CancellationToken::new();
        c.cancel();
        assert!(find(d.path(), &c, &Progress::default()).is_empty());
    }
}
