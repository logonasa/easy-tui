//! Внешние утилиты: поиск в PATH и запуск с отменой и таймаутом.
use crate::{tr, trf};
use crate::CancellationToken;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn which(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let p = Path::new(name);
    if p.components().count() > 1 {
        return is_exec(p).then(|| p.to_path_buf());
    }
    for d in std::env::split_paths(&std::env::var_os("PATH")?) {
        if cfg!(windows) {
            for ext in ["exe", "cmd", "bat", "com"] {
                let c = d.join(format!("{name}.{ext}"));
                if c.is_file() {
                    return Some(c);
                }
            }
        }
        let c = d.join(name);
        if is_exec(&c) {
            return Some(c);
        }
    }
    None
}

fn is_exec(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    p.is_file()
}

/// Первая найденная утилита; `configured` из конфига важнее списка.
pub fn first(configured: &str, names: &[&str]) -> Option<PathBuf> {
    which(configured).or_else(|| names.iter().find_map(|n| which(n)))
}

/// Собирает stdout (не больше `limit` байт), убивая процесс при отмене или таймауте.
pub fn output(
    cmd: &mut Command,
    cancel: &CancellationToken,
    timeout: Duration,
    limit: u64,
) -> io::Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let out = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        // после лимита труба закрывается, и процесс завершается сам
        out.take(limit).read_to_end(&mut v).map(|_| v)
    });
    let start = Instant::now();
    let mut nap = Duration::from_millis(2);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if cancel.is_cancelled() || start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, tr!("прервано или вышло время", "interrupted or timed out")));
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(30));
    };
    let v = reader.join().map_err(|_| io::Error::other(tr!("сбой чтения", "read failed")))??;
    if status.success() || v.len() as u64 == limit {
        Ok(v)
    } else {
        Err(io::Error::other(trf!("завершилась с ошибкой: {status}", "failed: {status}")))
    }
}

/// Делит строку команды на аргументы с учётом кавычек.
pub fn split_command(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            None => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits() {
        assert_eq!(split_command("code --wait"), ["code", "--wait"]);
        assert_eq!(split_command("'/a b/c' \"x y\" ''"), ["/a b/c", "x y", ""]);
        assert!(split_command("  ").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn runs_and_times_out() {
        let c = CancellationToken::new();
        let r = output(Command::new("sh").args(["-c", "echo hi"]), &c, Duration::from_secs(5), 100);
        assert_eq!(r.unwrap(), b"hi\n");
        let t = Instant::now();
        let r = output(Command::new("sleep").arg("20"), &c, Duration::from_millis(80), 100);
        assert!(r.is_err() && t.elapsed() < Duration::from_secs(5));
    }
}
