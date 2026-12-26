//! Файлы, которые программа ведёт сама: журнал отмены, частые папки, открытые панели.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn file(name: &str) -> Option<PathBuf> {
    dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("easy-tui").join(name))
}

/// Пишет файл целиком и доступным только владельцу: имена его файлов — личное дело.
pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d)?;
    }
    // окна easy-tui не должны писать в один и тот же временный файл
    let tmp = p.with_extension(format!("{}.new", std::process::id()));
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let r = o.open(&tmp).and_then(|mut f| f.write_all(data)).and_then(|_| fs::rename(&tmp, p));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Замок снимается сам, когда файл закрывается, в том числе при сбое программы.
pub fn lock(p: &Path) -> Option<File> {
    fs::create_dir_all(p.parent()?).ok()?;
    let f = OpenOptions::new().write(true).create(true).truncate(false).open(p.with_extension("lock")).ok()?;
    for _ in 0..25 {
        if f.try_lock().is_ok() {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}
