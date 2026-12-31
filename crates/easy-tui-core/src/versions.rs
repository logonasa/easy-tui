//! Прошлые версии файлов: содержимое, каким оно было до каждого сохранения во встроенном редакторе.
use crate::state;
use anyhow::{Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Сколько места на диске занимают версии всех файлов вместе.
const TOTAL: u64 = 200 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub file: PathBuf,
    /// Когда файл стал таким.
    pub at: SystemTime,
    seq: u64,
}

pub fn default_dir() -> Option<PathBuf> {
    state::file("versions")
}

/// Папка версий файла. Ссылки ведут к одному и тому же файлу, поэтому и версии у них общие.
fn home(dir: &Path, file: &Path) -> PathBuf {
    let real = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let h = Sha256::digest(real.as_os_str().as_encoded_bytes());
    dir.join(h[..16].iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn version(file: PathBuf) -> Option<Version> {
    let (seq, ms) = file.file_name()?.to_str()?.strip_suffix(".gz")?.split_once('-')?;
    let at = UNIX_EPOCH.checked_add(Duration::from_millis(ms.parse().ok()?))?;
    Some(Version { seq: seq.parse().ok()?, at, file })
}

/// Версии файла, новые сверху.
pub fn list(dir: &Path, file: &Path) -> Vec<Version> {
    let mut v: Vec<Version> = fs::read_dir(home(dir, file)).into_iter().flatten().flatten().filter_map(|e| version(e.path())).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.seq));
    v
}

pub fn read(v: &Version) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    GzDecoder::new(fs::File::open(&v.file)?).read_to_end(&mut b)?;
    Ok(b)
}

/// Откладывает содержимое `old`, каким файл был с момента `at`. У файла остаётся не больше `max` версий.
pub fn keep(dir: &Path, file: &Path, old: &[u8], at: SystemTime, max: usize) -> Result<()> {
    if max == 0 {
        return Ok(());
    }
    // два окна могут сохранять один и тот же файл
    let _lock = state::lock(&dir.join("all")).context("locked")?;
    let have = list(dir, file);
    if have.first().is_some_and(|v| read(v).is_ok_and(|b| b == old)) {
        return Ok(());
    }
    let home = home(dir, file);
    let ms = at.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let mut z = GzEncoder::new(Vec::new(), Compression::default());
    z.write_all(old)?;
    let new = home.join(format!("{:08}-{ms}.gz", have.first().map_or(1, |v| v.seq + 1)));
    state::write(&new, &z.finish()?)?;
    for v in have.iter().skip(max - 1) {
        let _ = fs::remove_file(&v.file);
    }
    shrink(dir, TOTAL, &new);
    Ok(())
}

/// Убирает самое давнее, пока всё вместе не уместится в `total`. Только что записанное остаётся.
fn shrink(dir: &Path, total: u64, new: &Path) {
    let homes = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let files = homes.flat_map(|h| fs::read_dir(h).into_iter().flatten().flatten());
    let mut v: Vec<(SystemTime, u64, PathBuf)> = files
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut sum: u64 = v.iter().map(|x| x.1).sum();
    v.sort();
    for (_, n, p) in v {
        if sum <= total {
            break;
        }
        if p != new && fs::remove_file(&p).is_ok() {
            sum -= n;
            // пустая папка больше не нужна; непустая не удалится
            let _ = p.parent().map(fs::remove_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_forgets() {
        let d = tempfile::tempdir().unwrap();
        let (dir, f) = (d.path().join("v"), d.path().join("файл"));
        fs::write(&f, "x").unwrap();
        let at = |n| UNIX_EPOCH + Duration::from_millis(n);
        for (i, s) in ["раз", "два", "два", "три", ""].iter().enumerate() {
            keep(&dir, &f, s.as_bytes(), at(1000 - i as u64), 3).unwrap();
        }
        let v = list(&dir, &f);
        let text: Vec<_> = v.iter().map(|v| String::from_utf8(read(v).unwrap()).unwrap()).collect();
        assert_eq!(text, ["", "три", "два"], "одинаковые подряд не копятся, порядок не зависит от часов");
        assert_eq!(v[2].at, at(999));
        assert!(list(&dir, &d.path().join("другой")).is_empty());
        keep(&dir, &f, b"off", at(1), 0).unwrap();
        assert_eq!(list(&dir, &f), v);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&v[0].file).unwrap().permissions().mode() & 0o077, 0, "чужим не видно");
            let l = d.path().join("ссылка");
            std::os::unix::fs::symlink(&f, &l).unwrap();
            assert_eq!(list(&dir, &l), v);
        }
        shrink(&dir, 0, &v[0].file);
        assert_eq!(list(&dir, &f), v[..1]);
    }

    #[test]
    fn damaged_version_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        keep(d.path(), &f, b"text", UNIX_EPOCH, 5).unwrap();
        let v = list(d.path(), &f).remove(0);
        fs::write(&v.file, "мусор").unwrap();
        assert!(read(&v).is_err());
        keep(d.path(), &f, b"text", UNIX_EPOCH, 5).unwrap();
        assert_eq!(list(d.path(), &f).len(), 2);
    }
}
