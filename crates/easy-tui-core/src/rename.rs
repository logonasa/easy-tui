//! Пакетное переименование.
use crate::trf;
use crate::naming::unique_path;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains(['/', '\0']) && !(cfg!(windows) && n.contains(['\\', '<', '>', ':', '"', '|', '?', '*']))
}

/// Переименование одного файла без перезаписи чужого.
pub fn rename_one(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    // смена регистра на регистронезависимой ФС — это тот же самый файл
    let same = matches!((fs::canonicalize(from), fs::canonicalize(to)), (Ok(a), Ok(b)) if a == b)
        && from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    if fs::symlink_metadata(to).is_ok() && !same {
        bail!("{}", trf!("«{}» уже существует", "“{}” already exists", to.display()));
    }
    fs::rename(from, to).with_context(|| trf!("не удалось переименовать «{}»", "could not rename “{}”", from.display()))
}

/// Все проверки — до первого переименования. Файлы проходят через временные имена,
/// поэтому обмен именами (a↔b) работает; при сбое сделанное откатывается.
pub fn bulk_rename(from: &[PathBuf], names: &[String]) -> Result<usize> {
    if from.len() != names.len() {
        bail!("{}", trf!("строк {}, а файлов {} — ничего не переименовано", "{} lines for {} files, nothing was renamed", names.len(), from.len()));
    }
    let sources: HashSet<&Path> = from.iter().map(|p| p.as_path()).collect();
    let low = |p: &Path| p.to_string_lossy().to_lowercase();
    let by_low: HashMap<String, &PathBuf> = from.iter().map(|p| (low(p), p)).collect();
    // смена регистра там, где он не различается: «занятое» имя принадлежит самому файлу
    let own = |to: &Path| by_low.get(&low(to)).is_some_and(|f| matches!((fs::canonicalize(f), fs::canonicalize(to)), (Ok(a), Ok(b)) if a == b));
    let mut targets = HashSet::new();
    let mut plan = Vec::new();
    for (f, n) in from.iter().zip(names) {
        if !valid_name(n) {
            bail!("{}", trf!("недопустимое имя «{n}»", "invalid name “{n}”"));
        }
        let to = f.with_file_name(n);
        if !targets.insert(to.clone()) {
            bail!("{}", trf!("имя «{n}» указано дважды", "name “{n}” is used twice"));
        }
        if *f != to {
            if fs::symlink_metadata(&to).is_ok() && !sources.contains(to.as_path()) && !own(&to) {
                bail!("{}", trf!("«{n}» уже существует", "“{n}” already exists"));
            }
            plan.push((f.clone(), to));
        }
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // (где сейчас, где было)
    let rollback = |moved: &[(PathBuf, PathBuf)]| {
        for (now, was) in moved.iter().rev() {
            let _ = fs::rename(now, was);
        }
    };
    let mut temps = Vec::new();
    for (i, (f, to)) in plan.iter().enumerate() {
        let dir = f.parent().unwrap_or(Path::new("."));
        let tmp = unique_path(dir, OsStr::new(&format!(".easy-tui-rename-{}-{i}", std::process::id())), true);
        if let Err(e) = fs::rename(f, &tmp) {
            rollback(&moved);
            bail!("«{}»: {e}", f.display());
        }
        moved.push((tmp.clone(), f.clone()));
        temps.push((tmp, to));
    }
    for (tmp, to) in &temps {
        // к этому времени все прежние имена свободны: занято может быть только чужим
        let free = match fs::symlink_metadata(to) {
            Ok(_) => Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)),
            Err(_) => Ok(()),
        };
        if let Err(e) = free.and_then(|_| fs::rename(tmp, to)) {
            rollback(&moved);
            bail!("«{}»: {e}", to.display());
        }
        moved.push((to.to_path_buf(), tmp.clone()));
    }
    Ok(plan.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_and_guards() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        for n in ["a", "b", "c"] {
            fs::write(p(n), n).unwrap();
        }
        let from = [p("a"), p("b")];
        assert_eq!(bulk_rename(&from, &["b".into(), "a".into()]).unwrap(), 2);
        assert_eq!(fs::read(p("a")).unwrap(), b"b");
        assert_eq!(fs::read(p("b")).unwrap(), b"a");
        for bad in [["c", "x"], ["x", "x"], ["x/y", "z"], ["", "z"]] {
            assert!(bulk_rename(&from, &bad.map(String::from)).is_err());
        }
        assert!(bulk_rename(&from, &["x".into()]).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 3);
        assert!(rename_one(&p("a"), &p("c")).is_err());
        assert_eq!(fs::read(p("c")).unwrap(), b"c");
        rename_one(&p("a"), &p("новое имя")).unwrap();
        assert!(p("новое имя").exists());
    }
}
