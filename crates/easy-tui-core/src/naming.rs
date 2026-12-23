//! Разрешение конфликтов имён: `file.txt` → `file_1.txt`, `a.tar.gz` → `a_1.tar.gz`.
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

const COMPOUND: &[&str] = &[
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4", ".tar.lzma", ".tar.br",
];

/// Делит имя на основу и расширение (вместе с точкой). У каталогов расширения нет.
pub fn split_name(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    for ext in COMPOUND {
        if name.len() > ext.len() {
            let at = name.len() - ext.len();
            if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(ext) {
                return name.split_at(at);
            }
        }
    }
    match name.rfind('.') {
        // `.bashrc` — это имя без расширения, `name.` тоже
        Some(i) if i > 0 && i + 1 < name.len() => name.split_at(i),
        _ => (name, ""),
    }
}

/// n-й вариант имени; `n == 0` — исходное имя.
pub fn numbered(name: &OsStr, is_dir: bool, n: u32) -> OsString {
    if n == 0 {
        return name.to_os_string();
    }
    match name.to_str() {
        Some(s) => {
            let (stem, ext) = split_name(s, is_dir);
            format!("{stem}_{n}{ext}").into()
        }
        // имя не в UTF-8: байты не трогаем, просто дописываем суффикс
        None => {
            let mut o = name.to_os_string();
            o.push(format!("_{n}"));
            o
        }
    }
}

fn occupied(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Первый свободный путь. Только для показа: между проверкой и записью имя могут занять.
pub fn unique_path(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    (0..)
        .map(|n| dir.join(numbered(name, is_dir, n)))
        .find(|p| !occupied(p))
        .expect("infinite sequence")
}

/// Атомарно занимает свободное имя, создавая пустой файл или каталог. Поэтому две
/// одновременные вставки не могут выбрать одно и то же имя.
pub fn reserve(dir: &Path, name: &OsStr, is_dir: bool) -> io::Result<PathBuf> {
    let mut n = 0;
    loop {
        let p = dir.join(numbered(name, is_dir, n));
        let r = if is_dir {
            fs::create_dir(&p)
        } else {
            OpenOptions::new().write(true).create_new(true).open(&p).map(drop)
        };
        match r {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            // Windows отвечает PermissionDenied, если имя занято каталогом
            Err(_) if occupied(&p) => n += 1,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str, dir: bool, i: u32) -> String {
        numbered(OsStr::new(s), dir, i).into_string().unwrap()
    }

    #[test]
    fn suffix_goes_before_extension() {
        assert_eq!(n("file.txt", false, 1), "file_1.txt");
        assert_eq!(n("a.tar.gz", false, 1), "a_1.tar.gz");
        assert_eq!(n("a.TAR.XZ", false, 2), "a_2.TAR.XZ");
        assert_eq!(n("a.tar.zst", false, 3), "a_3.tar.zst");
        assert_eq!(n("a.b.c", false, 1), "a.b_1.c");
        assert_eq!(n("Отчёт за год.pdf", false, 1), "Отчёт за год_1.pdf");
    }

    #[test]
    fn dirs_and_dotfiles_have_no_extension() {
        assert_eq!(n("dir", true, 1), "dir_1");
        assert_eq!(n("dir.d", true, 1), "dir.d_1");
        assert_eq!(n(".bashrc", false, 1), ".bashrc_1");
        assert_eq!(n("Makefile", false, 1), "Makefile_1");
        assert_eq!(n(".tar.gz", false, 1), ".tar_1.gz");
    }

    #[test]
    fn reserve_skips_taken_names() {
        let d = tempfile::tempdir().unwrap();
        for want in ["file.txt", "file_1.txt", "file_2.txt"] {
            let p = reserve(d.path(), OsStr::new("file.txt"), false).unwrap();
            assert_eq!(p, d.path().join(want));
        }
        reserve(d.path(), OsStr::new("x"), false).unwrap();
        let p = reserve(d.path(), OsStr::new("x"), true).unwrap();
        assert_eq!(p, d.path().join("x_1"));
        assert_eq!(unique_path(d.path(), OsStr::new("x"), true), d.path().join("x_2"));
    }

    #[test]
    fn concurrent_reservations_never_collide() {
        let d = tempfile::tempdir().unwrap();
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let p = d.path().to_path_buf();
                std::thread::spawn(move || reserve(&p, OsStr::new("a.tar.gz"), false).unwrap())
            })
            .collect();
        let got: std::collections::HashSet<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(got.len(), 8);
    }
}
