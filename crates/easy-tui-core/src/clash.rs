//! Совпадения имён при вставке: что вставляем, что уже лежит и как поступить с каждым файлом.
use crate::{arcfs, entry, fsops, storage, CancellationToken};
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Choice {
    Replace,
    Skip,
    /// Новый файл получает имя с `_1`.
    Both,
}

/// Решения по пути назначения. Занятое имя, которого здесь нет, не заменяется: файл встаёт рядом.
pub type Plan = HashMap<PathBuf, Choice>;

#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Same {
    No,
    /// Совпали размер и дата, содержимое не сравнивалось.
    Likely,
    Exact,
}

#[derive(Debug, Clone)]
pub struct Clash {
    /// Имя относительно папки назначения.
    pub rel: PathBuf,
    pub at: PathBuf,
    pub new: Side,
    pub old: Side,
    pub same: Same,
    pub choice: Choice,
}

impl Clash {
    /// Файл на месте папки или наоборот: заменить нельзя.
    pub fn mixed(&self) -> bool {
        self.new.is_dir != self.old.is_dir
    }

    /// Насколько вставляемый файл новее; секунды отбрасываются, как на FAT.
    pub fn newer(&self) -> Option<std::cmp::Ordering> {
        let (a, b) = (self.new.mtime?, self.old.mtime?);
        Some(if near(a, b) { std::cmp::Ordering::Equal } else { a.cmp(&b) })
    }

    pub fn set(&mut self, c: Choice) {
        if c != Choice::Replace || !self.mixed() {
            self.choice = c;
        }
    }

    pub fn next(&mut self, back: bool) {
        use Choice::*;
        let order = if self.mixed() { &[Skip, Both][..] } else { &[Replace, Skip, Both][..] };
        let i = order.iter().position(|c| *c == self.choice).unwrap_or(0);
        self.choice = order[(i + if back { order.len() - 1 } else { 1 }) % order.len()];
    }
}

/// FAT хранит время с точностью до двух секунд.
fn near(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= Duration::from_secs(2))
}

fn side(p: &Path) -> Option<Side> {
    if let Ok(m) = fs::symlink_metadata(p) {
        return Some(Side { is_dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, mtime: m.modified().ok() });
    }
    arcfs::stat(p).map(|s| Side { is_dir: s.is_dir, size: s.size, mtime: None })
}

/// Сколько байт прочитать ради ответа «одинаковые».
const COMPARE: u64 = 256 << 20;

struct Search<'a> {
    cancel: &'a CancellationToken,
    cut: bool,
    left: u64,
    out: Vec<Clash>,
}

impl Search<'_> {
    fn look(&mut self, src: &Path, new: Side, at: PathBuf, rel: PathBuf) -> Result<()> {
        if self.cancel.is_cancelled() {
            bail!(fsops::CANCELLED);
        }
        let Some(old) = side(&at) else { return Ok(()) };
        if new.is_dir && old.is_dir {
            // папки сливаются, спрашивать нужно только о файлах внутри
            for e in entry::read_dir(src, self.cancel).unwrap_or_default() {
                let Some(name) = e.path.file_name() else { continue };
                let is_dir = e.is_dir && !e.is_link;
                let new = match side(&e.path) {
                    Some(s) => s,
                    None => Side { is_dir, size: e.size.unwrap_or(0), mtime: e.mtime },
                };
                self.look(&e.path, new, at.join(name), rel.join(name))?;
            }
            return Ok(());
        }
        let mut c = Clash { rel, at, new, old, same: Same::No, choice: Choice::Both };
        c.same = self.compare(src, &c);
        c.choice = match (c.same, c.newer()) {
            _ if c.mixed() => Choice::Both,
            // такая же копия уже есть, исходный файл при переносе можно убрать
            (Same::Exact, _) if self.cut => Choice::Replace,
            (Same::Exact | Same::Likely, _) => Choice::Skip,
            (_, Some(std::cmp::Ordering::Greater)) => Choice::Replace,
            // более старый или неизвестно какой файл не должен затереть лежащий
            _ => Choice::Both,
        };
        self.out.push(c);
        Ok(())
    }

    fn compare(&mut self, src: &Path, c: &Clash) -> Same {
        if c.mixed() || c.new.size != c.old.size {
            return Same::No;
        }
        let link = |p: &Path| fs::read_link(p).ok();
        match (link(src), link(&c.at)) {
            (None, None) => {}
            (a, b) => return if a == b { Same::Exact } else { Same::No },
        }
        let local = !storage::is_remote(src) && !storage::is_remote(&c.at) && src.is_file() && c.at.is_file();
        if local && c.new.size <= self.left {
            self.left -= c.new.size;
            if let Ok(same) = fsops::equal(src, &c.at, self.cancel) {
                return if same { Same::Exact } else { Same::No };
            }
        }
        if c.newer() == Some(std::cmp::Ordering::Equal) { Same::Likely } else { Same::No }
    }
}

/// Файлы, которые при вставке `items` в `dest` попали бы на занятые имена.
pub fn find(items: &[PathBuf], dest: &Path, cut: bool, cancel: &CancellationToken) -> Result<Vec<Clash>> {
    let mut s = Search { cancel, cut, left: COMPARE, out: vec![] };
    for src in items {
        let (Some(name), Some(new)) = (src.file_name(), side(src)) else { continue };
        let at = dest.join(name);
        // копия рядом с самим собой получает новое имя и без вопросов
        if !fsops::same_file(src, &at) {
            s.look(src, new, at, name.into())?;
        }
    }
    Ok(s.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(p: &Path, text: &str, ago: u64) {
        fs::write(p, text).unwrap();
        let t = SystemTime::now() - Duration::from_secs(ago);
        fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    #[test]
    fn defaults_never_lose_data() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        for p in [a.join("dir/sub"), b.join("dir/sub"), b.join("mixed")] {
            fs::create_dir_all(p).unwrap();
        }
        at(&a.join("newer"), "2", 10);
        at(&b.join("newer"), "1", 100);
        at(&a.join("older"), "1", 100);
        at(&b.join("older"), "2", 10);
        at(&a.join("same"), "x", 100);
        at(&b.join("same"), "x", 10);
        at(&a.join("mixed"), "x", 1);
        at(&a.join("free"), "x", 1);
        at(&a.join("dir/sub/deep"), "new", 1);
        at(&b.join("dir/sub/deep"), "old!", 90);
        at(&a.join("dir/only-new"), "x", 1);
        let items: Vec<PathBuf> = ["newer", "older", "same", "mixed", "free", "dir"].iter().map(|n| a.join(n)).collect();
        let v = find(&items, &b, false, &CancellationToken::new()).unwrap();
        let got: Vec<_> = v.iter().map(|c| (c.rel.to_str().unwrap().replace('\\', "/"), c.choice, c.same)).collect();
        assert_eq!(got, [
            ("newer".into(), Choice::Replace, Same::No),
            ("older".into(), Choice::Both, Same::No),
            ("same".into(), Choice::Skip, Same::Exact),
            ("mixed".into(), Choice::Both, Same::No),
            ("dir/sub/deep".into(), Choice::Replace, Same::No),
        ]);
        let mut m = v[3].clone();
        m.set(Choice::Replace);
        assert_eq!(m.choice, Choice::Both);
        m.next(false);
        assert_eq!(m.choice, Choice::Skip);
        // сам на себя файл не жалуется
        assert_eq!(find(&items, &b, true, &CancellationToken::new()).unwrap()[2].choice, Choice::Replace);
        assert!(find(&items, &a, false, &CancellationToken::new()).unwrap().is_empty());
        let c = CancellationToken::new();
        c.cancel();
        assert!(find(&items, &b, false, &c).is_err());
    }
}
