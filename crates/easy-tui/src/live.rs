//! Журнал, который растёт на глазах: превью показывает его конец и само добавляет новые строки.
use crate::app::{App, Msg};
use crate::theme::Palette;
use easy_tui_core::{arcfs, storage, trashcan};
use ratatui::style::Color;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Live {
    pub path: PathBuf,
    /// Сколько байт файла уже показано.
    pub size: u64,
    /// До какого места посчитаны новые строки и сколько их.
    counted: u64,
    pub fresh: usize,
    busy: bool,
}

pub fn is_log(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".log") || ["syslog", "messages"].contains(&n.as_str())
}

/// Следить можно за обычным файлом на диске: опрос хранилища каждую секунду нагрузил бы сеть.
pub fn can_follow(p: &Path) -> bool {
    p.file_name().is_some_and(|n| is_log(&n.to_string_lossy())) && !storage::is_remote(p) && !arcfs::is_inside(p) && !trashcan::holds(p)
}

/// Цвет строки по первому слову, похожему на уровень: в «INFO no error» это INFO.
pub fn color(line: &str, p: &Palette) -> Color {
    let words = line.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(24);
    for w in words {
        let c = match w.to_ascii_lowercase().as_str() {
            "error" | "err" | "fatal" | "critical" | "crit" | "panic" | "severe" | "emerg" | "alert" => p.red,
            "warn" | "warning" => p.yellow,
            "info" | "notice" => p.fg,
            "debug" | "trace" | "verbose" => p.muted,
            _ => continue,
        };
        return c;
    }
    p.fg
}

/// Команды цвета терминала: без них в тексте остались бы обрывки вроде `[31m`.
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' && it.peek() == Some(&'[') {
            it.next();
            while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
        } else {
            out.push(c);
        }
    }
    out
}

/// Последние `limit` байт из первых `size`, с начала строки. `true` — начало файла не вошло.
pub fn tail(f: &mut File, size: u64, limit: u64) -> std::io::Result<(String, &'static str, bool)> {
    let mut mark = Vec::new();
    f.by_ref().take(3).read_to_end(&mut mark)?;
    let enc = encoding_rs::Encoding::for_bom(&mark).map(|e| e.0);
    let wide = enc.is_some_and(|e| e != encoding_rs::UTF_8);
    let mut from = size.saturating_sub(limit);
    if wide {
        from += from % 2;
    }
    f.seek(SeekFrom::Start(from))?;
    let mut b = Vec::new();
    f.take(size - from).read_to_end(&mut b)?;
    let cut = from > 0;
    if let (true, Some(e)) = (wide, enc) {
        let s = e.decode_with_bom_removal(&b).0.into_owned();
        let s = if cut { s.split_once('\n').map_or(s.clone(), |x| x.1.into()) } else { s };
        return Ok((s, e.name(), cut));
    }
    let start = if cut { b.iter().position(|c| *c == b'\n').map_or(0, |i| i + 1) } else { 0 };
    let (s, name) = crate::preview::decode(&b[start..]);
    Ok((s, name, cut))
}

/// Переводы строк между `from` и `to`.
fn count(p: &Path, from: u64, to: u64) -> std::io::Result<usize> {
    let mut f = File::open(p)?;
    f.seek(SeekFrom::Start(from))?;
    let (mut left, mut n, mut buf) = (to - from, 0, vec![0; 1 << 16]);
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        let k = f.read(&mut buf[..want])?;
        if k == 0 {
            break;
        }
        n += buf[..k].iter().filter(|c| **c == b'\n').count();
        left -= k as u64;
    }
    Ok(n)
}

impl App {
    /// Показан ли сейчас журнал, за которым можно следить.
    pub fn is_live(&self) -> bool {
        self.preview_key.as_ref().is_some_and(|k| k.live.is_some())
    }

    /// Виден конец журнала, и текст в нём не выделяют.
    pub fn follows(&self) -> bool {
        let Some(p) = &self.preview else { return true };
        self.preview_scroll + self.preview_rows() >= p.lines.len() && self.preview_sel.range.is_none() && self.preview_sel.from.is_none()
    }

    /// Начинает следить за файлом, если это другой файл. Возвращает размер, до которого его показывать.
    pub fn watch_log(&mut self, path: &Path, size: u64) -> u64 {
        if self.live.path != path {
            self.live = Live { path: path.into(), size, counted: size, ..Default::default() };
        }
        self.live.size
    }

    pub fn poll_log(&mut self) {
        if !self.is_live() || self.live.busy || !self.preview_ready() || self.editor.is_some() {
            return;
        }
        self.live.busy = true;
        let (path, from) = (self.live.path.clone(), self.live.counted);
        self.bg(move |tx| {
            let to = std::fs::metadata(&path).map_or(from, |m| m.len());
            // файл начали заново: всё в нём новое
            let from = if to < from { 0 } else { from };
            let n = if to > from { count(&path, from, to).unwrap_or(0) } else { 0 };
            let _ = tx.send(Msg::Grown(path, to, n));
        });
    }

    pub fn on_grown(&mut self, path: PathBuf, to: u64, lines: usize) {
        if self.live.path != path {
            return;
        }
        self.live.busy = false;
        if to < self.live.counted {
            self.live.fresh = 0;
        }
        self.live.fresh += lines;
        self.live.counted = to;
        if self.live.size != to && self.follows() {
            self.live.size = to;
            self.live.fresh = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn levels() {
        let p = Palette::new(&Default::default());
        assert_eq!(color("2026-12-28 10:00:01 [ERROR] нет связи", &p), p.red);
        assert_eq!(color("ts=1 level=warn msg=\"disk error\"", &p), p.yellow);
        assert_eq!(color("INFO finished without error", &p), p.fg);
        assert_eq!(color("12 errors were fixed", &p), p.fg);
        assert_eq!(plain("\u{1b}[31mERROR\u{1b}[0m x"), "ERROR x");
        assert!(is_log("Server.LOG") && is_log("syslog") && !is_log("log.txt") && !is_log("catalog"));
    }

    #[test]
    fn tail_starts_with_a_whole_line() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.log");
        std::fs::write(&p, "первая\nвторая\nтретья\n").unwrap();
        let read = |limit| tail(&mut File::open(&p).unwrap(), p.metadata().unwrap().len(), limit).unwrap();
        assert_eq!(read(1000), ("первая\nвторая\nтретья\n".into(), "UTF-8", false));
        // граница пришлась на середину буквы
        assert_eq!(read(16), ("третья\n".into(), "UTF-8", true));
        let mut f = File::create(&p).unwrap();
        f.write_all(&[0xff, 0xfe]).unwrap();
        for u in "первая\nвторая\nтретья\n".encode_utf16() {
            f.write_all(&u.to_le_bytes()).unwrap();
        }
        assert_eq!(read(17), ("третья\n".into(), "UTF-16LE", true));
        assert_eq!(read(1000).0, "первая\nвторая\nтретья\n");
        assert_eq!(count(&p, 0, 1000).unwrap(), 3);
    }
}
