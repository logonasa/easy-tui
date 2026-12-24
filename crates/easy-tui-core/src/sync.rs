//! Сравнение двух папок. Ничего не удаляет: только находит, чего нет или что новее в исходной.
use crate::fsops::CANCELLED;
use crate::{entry, tr, trf, CancellationToken};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// В приёмнике нет.
    New,
    /// В исходной папке новее.
    Changed,
    /// Отличается, но новее в приёмнике: без явной отметки не копируется.
    Older,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub rel: PathBuf,
    pub why: Why,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Default, Debug)]
pub struct Report {
    pub diffs: Vec<Diff>,
    pub same: u64,
    /// Есть только в приёмнике.
    pub extra: u64,
    /// Каталог против файла и нечитаемое.
    pub problems: Vec<String>,
}

/// FAT хранит время с точностью до двух секунд.
const SLACK: Duration = Duration::from_secs(2);

fn read(d: &Path) -> std::io::Result<BTreeMap<OsString, Metadata>> {
    let mut v = BTreeMap::new();
    for e in fs::read_dir(d)? {
        let e = e?;
        v.insert(e.file_name(), e.metadata()?);
    }
    Ok(v)
}

fn newer(a: &Metadata, b: &Metadata) -> bool {
    matches!((a.modified(), b.modified()), (Ok(x), Ok(y)) if x > y + SLACK)
}

pub fn compare(src: &Path, dst: &Path, cancel: &CancellationToken, files: &AtomicU64) -> Result<Report> {
    let (a, b) = (fs::canonicalize(src), fs::canonicalize(dst));
    let (a, b) = (a.with_context(|| src.display().to_string())?, b.with_context(|| dst.display().to_string())?);
    if a == b {
        bail!("{}", tr!("в обеих панелях одна и та же папка", "both panels show the same folder"));
    }
    if a.starts_with(&b) || b.starts_with(&a) {
        bail!("{}", tr!("одна папка лежит внутри другой", "one folder is inside the other"));
    }
    let mut r = Report::default();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let (from, to) = match (read(&src.join(&rel)), read(&dst.join(&rel))) {
            (Ok(x), Ok(y)) => (x, y),
            // корень не читается — сравнивать нечего
            (Err(e), _) | (_, Err(e)) if rel.as_os_str().is_empty() => return Err(e.into()),
            (Err(e), _) | (_, Err(e)) => {
                r.problems.push(format!("{}: {e}", rel.display()));
                continue;
            }
        };
        r.extra += to.keys().filter(|k| !from.contains_key(*k)).count() as u64;
        for (name, m) in from {
            if cancel.is_cancelled() {
                bail!(CANCELLED);
            }
            files.fetch_add(1, Relaxed);
            let p = rel.join(&name);
            let mut push = |why| {
                let full = src.join(&p);
                let size = if m.is_dir() { entry::dir_size(&full, cancel).unwrap_or(0) } else { m.len() };
                r.diffs.push(Diff { rel: p.clone(), why, size, is_dir: m.is_dir() });
            };
            let Some(t) = to.get(&name) else {
                push(Why::New);
                continue;
            };
            if m.is_dir() && t.is_dir() {
                stack.push(p);
            } else if m.is_dir() || t.is_dir() || m.is_symlink() != t.is_symlink() {
                r.problems.push(trf!("{}: в папках под этим именем разное (файл, каталог или ссылка)", "{}: a file, folder or link of the same name in the other folder", p.display()));
            } else if m.is_symlink() {
                if fs::read_link(src.join(&p)).ok() == fs::read_link(dst.join(&p)).ok() { r.same += 1 } else { push(Why::Changed) }
            } else if newer(&m, t) {
                push(Why::Changed);
            } else if m.len() == t.len() {
                r.same += 1; // время в приёмнике может быть и позже: облака ставят время выгрузки
            } else {
                push(if newer(t, &m) { Why::Older } else { Why::Changed });
            }
        }
    }
    r.diffs.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn classifies() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        let put = |p: PathBuf, s: &str, ago: u64| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, s).unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(ago)).unwrap();
        };
        put(a.join("same"), "x", 100);
        put(b.join("same"), "x", 10); // выгружено в облако позже
        put(a.join("d/new"), "12345", 1);
        put(a.join("d/changed"), "xx", 1);
        put(b.join("d/changed"), "yy", 100);
        put(a.join("older"), "1", 100);
        put(b.join("older"), "222", 1);
        put(a.join("dir/deep/f"), "123", 1);
        put(a.join("clash"), "", 1);
        put(b.join("clash/f"), "", 1);
        put(b.join("extra"), "", 1);
        let n = AtomicU64::new(0);
        let r = compare(&a, &b, &CancellationToken::new(), &n).unwrap();
        let v: Vec<_> = r.diffs.iter().map(|x| (x.rel.to_str().unwrap().replace('\\', "/"), x.why, x.size)).collect();
        assert_eq!(v, [
            ("d/changed".into(), Why::Changed, 2),
            ("d/new".into(), Why::New, 5),
            ("dir".into(), Why::New, 3),
            ("older".into(), Why::Older, 1),
        ]);
        assert_eq!((r.same, r.extra, r.problems.len()), (1, 1, 1));
        let c = CancellationToken::new();
        assert!(compare(&a, &a, &c, &n).is_err() && compare(&a, &a.join("d"), &c, &n).is_err());
    }
}
