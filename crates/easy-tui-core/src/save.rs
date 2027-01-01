//! Запись поверх существующего файла: он остаётся тем же, права, владелец, метки и ссылки на него не меняются.
use crate::{state, storage, trf, versions};
use anyhow::Result;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Прежнее содержимое остаётся среди прошлых версий, `keep` — сколько их хранить.
/// `false` — на диске уже не `disk`, и без `force` ничего не записано.
pub fn save(path: &Path, disk: &[u8], new: &[u8], force: bool, keep: usize) -> Result<bool> {
    let now = fs::read(path);
    if !force && now.as_deref().ok() != Some(disk) {
        return Ok(false);
    }
    if let (Ok(old), Some(dir)) = (&now, versions::default_dir().filter(|_| keep > 0)) {
        if old != new {
            let at = fs::metadata(path).and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::now());
            // сохранить правку важнее, чем прошлую версию
            let _ = versions::keep(&dir, path, old, at, keep);
        }
    }
    if storage::is_remote(path) {
        fs::write(path, new)?;
        return Ok(true);
    }
    // запасная копия на случай, если запись оборвётся на середине
    static N: AtomicU32 = AtomicU32::new(0);
    let spare = state::file(&format!("edit-{}-{}.bak", std::process::id(), N.fetch_add(1, Relaxed)));
    let spare = spare.filter(|p| state::write(p, new).is_ok());
    let write = |b: &[u8]| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
        f.write_all(b)?;
        f.set_len(b.len() as u64)?;
        f.sync_all()
    };
    if let Err(e) = write(new) {
        let back = now.as_deref().map_or(e.kind() == std::io::ErrorKind::PermissionDenied, |old| fs::read(path).is_ok_and(|x| x == old) || write(old).is_ok());
        let e = anyhow::Error::from(e);
        return Err(match spare.as_ref().filter(|_| !back) {
            Some(p) => e.context(trf!("запись оборвалась, ваш текст цел: {}", "writing was interrupted, your text is safe in {}", p.display())),
            None => {
                let _ = spare.as_ref().map(fs::remove_file);
                e
            }
        });
    }
    if let Some(p) = spare {
        let _ = fs::remove_file(p);
    }
    Ok(true)
}
