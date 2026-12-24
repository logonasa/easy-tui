//! Контрольные суммы SHA-256: подсчёт и проверка по списку.
use crate::fsops::CANCELLED;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// SHA-256 файла; `limit` — читать не больше стольких байт.
pub fn sha256(p: &Path, limit: u64, cancel: &crate::CancellationToken, mut step: impl FnMut(u64)) -> Result<[u8; 32]> {
    let mut f = File::open(p).with_context(|| p.display().to_string())?.take(limit);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.is_cancelled() {
            bail!(CANCELLED);
        }
        match f.read(&mut buf) {
            Ok(0) => return Ok(h.finalize().into()),
            Ok(n) => {
                h.update(&buf[..n]);
                step(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e).with_context(|| p.display().to_string()),
        }
    }
}

pub fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn is_list(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("sha256sum") || n.ends_with(".sha256") || n.ends_with(".sha256sum") || n.ends_with(".sha256sums")
}

/// Строки вида `сумма  имя` (sha256sum, shasum) и `SHA256 (имя) = сумма` (BSD).
pub fn parse(text: &str) -> Vec<(String, String)> {
    let hash = |s: &str| (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_lowercase());
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| {
            let l = l.trim_end_matches('\r');
            if let Some((n, h)) = l.strip_prefix("SHA256 (").and_then(|r| r.rsplit_once(") = ")) {
                return Some((hash(h.trim())?, n.to_string()));
            }
            // обратная черта в начале строки: в имени экранированы `\` и перевод строки
            let (l, esc) = l.strip_prefix('\\').map_or((l, false), |r| (r, true));
            let h = hash(l.get(..64)?)?;
            let n = l[64..].strip_prefix(' ')?;
            let n = n.strip_prefix([' ', '*']).unwrap_or(n);
            let n = if esc { unescape(n) } else { n.to_string() };
            (!n.is_empty()).then_some((h, n))
        })
        .collect()
}

/// Список для записи в файл, понятный `sha256sum -c` и `shasum -c`.
pub fn format(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(h, n)| {
            if n.contains(['\\', '\n']) && !cfg!(windows) {
                format!("\\{h}  {}\n", n.replace('\\', "\\\\").replace('\n', "\\n"))
            } else {
                format!("{h}  {}\n", if cfg!(windows) { n.replace('\\', "/") } else { n.clone() })
            }
        })
        .collect()
}

/// Обычные файлы из выбранного; каталоги — вместе с содержимым, по симлинкам не ходит.
pub fn files(items: &[PathBuf], cancel: &crate::CancellationToken) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    let mut stack: Vec<PathBuf> = items.iter().rev().cloned().collect();
    while let Some(p) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        // выбранную явно ссылку на файл считаем как сам файл
        let m = if items.contains(&p) { fs::metadata(&p) } else { fs::symlink_metadata(&p) };
        match m {
            Ok(m) if m.is_file() => out.push((p, m.len())),
            Ok(m) if m.is_dir() => {
                let mut v: Vec<PathBuf> = fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).collect();
                v.sort_by(|a, b| b.cmp(a));
                stack.extend(v);
            }
            _ => {}
        }
    }
    out
}

/// Записывает список рядом с файлами, не затирая существующий.
pub fn save(dir: &Path, rows: &[(String, String)]) -> Result<PathBuf> {
    let p = crate::naming::reserve(dir, "SHA256SUMS.txt".as_ref(), false).with_context(|| dir.display().to_string())?;
    fs::write(&p, format(rows)).with_context(|| p.display().to_string())?;
    Ok(p)
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('n') => out.push('\n'),
                Some(x) => out.push(x),
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CancellationToken;

    #[test]
    fn known_hash_and_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        fs::write(&p, "abc").unwrap();
        let c = CancellationToken::new();
        let h = hex(&sha256(&p, u64::MAX, &c, |_| {}).unwrap());
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let rows = vec![(h.clone(), "a b".to_string()), (h.clone(), "папка/файл".into())];
        assert_eq!(parse(&format(&rows)), rows);
        #[cfg(unix)]
        {
            let odd = vec![(h.clone(), "a\nb\\c".to_string())];
            let text = format(&odd);
            assert_eq!(text.lines().count(), 1);
            assert_eq!(parse(&text), odd);
        }
        assert_eq!(parse(&format!("SHA256 (x (1).txt) = {h}\r\n{} *bin\nмусор\n", h.to_uppercase())), [(h.clone(), "x (1).txt".into()), (h, "bin".into())]);
        c.cancel();
        assert!(sha256(&p, u64::MAX, &c, |_| {}).is_err());
    }

    #[test]
    fn save_keeps_existing_list() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("SHA256SUMS.txt"), "mine").unwrap();
        let p = save(d.path(), &[("0".repeat(64), "a".into())]).unwrap();
        assert!(p.ends_with("SHA256SUMS_1.txt"));
        assert_eq!(fs::read_to_string(d.path().join("SHA256SUMS.txt")).unwrap(), "mine");
        assert!(is_list("SHA256SUMS.txt") && is_list("a.iso.sha256") && !is_list("a.iso"));
    }
}
