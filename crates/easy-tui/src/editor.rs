//! Маленький редактор в окне превью: правка строк, отмена, выделение и бережное сохранение.
use crate::app::{App, Msg, RunnerView};
use crate::markdown::fit;
use crate::preview::{looks_binary, Paint};
use crate::ui::put;
use crate::theme::Palette;
use anyhow::{bail, Context, Result};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::entry::human_size;
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::{arcfs, state, storage, tr, trf, versions};
use encoding_rs::Encoding;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Больше — уже не «поправить пару строк», а работа для настоящего редактора.
const MAX: u64 = 2 << 20;
const TAB: usize = 4;
/// Сколько действий можно отменить.
const HISTORY: usize = 1000;

/// Строка и символ в ней.
pub type Pos = (usize, usize);

/// Как файл записан на диске.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Format {
    enc: &'static Encoding,
    bom: bool,
    crlf: bool,
}

/// Текст и то, как его записать обратно без потерь.
fn parse(b: &[u8]) -> Result<(String, Format)> {
    if looks_binary(b) {
        bail!("{}", tr!("это не текст", "this is not a text file"));
    }
    let (enc, bom) = match Encoding::for_bom(b) {
        Some((e, _)) => (e, true),
        None => {
            let name = crate::preview::decode(b).1;
            (Encoding::for_label(name.as_bytes()).unwrap_or(encoding_rs::UTF_8), false)
        }
    };
    let s = enc.decode_with_bom_removal(b).0.into_owned();
    let lines = s.matches('\n').count();
    // при смешанных концах строк \r остаётся в тексте и вернётся на место
    let crlf = lines > 0 && s.matches("\r\n").count() == lines;
    let f = Format { enc, bom, crlf };
    let s = if crlf { s.replace("\r\n", "\n") } else { s };
    if encode(&s, f).ok().as_deref() != Some(b) {
        bail!("{}", tr!("кодировка не определяется точно, правка испортила бы файл", "the encoding is uncertain, editing could damage the file"));
    }
    Ok((s, f))
}

fn encode(s: &str, f: Format) -> Result<Vec<u8>> {
    let s = if f.crlf { s.replace('\n', "\r\n") } else { s.to_string() };
    let mut out = Vec::new();
    let wide = f.enc == encoding_rs::UTF_16LE || f.enc == encoding_rs::UTF_16BE;
    if wide {
        let le = f.enc == encoding_rs::UTF_16LE;
        for u in f.bom.then_some(0xfeff).into_iter().chain(s.encode_utf16()) {
            out.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        return Ok(out);
    }
    if f.bom {
        out.extend([0xef, 0xbb, 0xbf]);
    }
    let (b, _, lost) = f.enc.encode(&s);
    if lost {
        bail!("{}", trf!("в кодировке {} нет какого-то из набранных знаков", "{} has no way to write one of the characters you typed", f.enc.name()));
    }
    out.extend_from_slice(&b);
    Ok(out)
}

/// Замена текста. Обратная ей получается перестановкой `was` и `now`.
#[derive(Clone)]
struct Step {
    at: Pos,
    was: String,
    now: String,
    cursor: Pos,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ask {
    /// Выйти без сохранения?
    Leave,
    /// Файл на диске уже другой.
    Changed,
}

pub enum Saved {
    Done(Vec<u8>),
    Changed,
    Failed(String),
    /// Сохранено рядом под этим именем.
    Beside(PathBuf),
}

pub struct Editor {
    pub path: PathBuf,
    name: String,
    lines: Vec<String>,
    pub cursor: Pos,
    /// Другой конец выделения.
    mark: Option<Pos>,
    /// Столбец на экране, к которому возвращаются стрелки вверх и вниз.
    goal: Option<usize>,
    top: usize,
    left: usize,
    format: Format,
    indent: String,
    /// Что лежит на диске, по нашим сведениям.
    disk: Vec<u8>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Сколько шагов было в `undo` при сохранении; `None` — к сохранённому уже не вернуться.
    clean: Option<usize>,
    saving: bool,
    close: bool,
    ask: Option<Ask>,
    paint: Paint,
    /// Подсветка ещё не дошла до видимых строк.
    pub painting: bool,
    body: Rect,
    /// Мышью выделяют.
    drag: bool,
    /// Превью развернул сам редактор.
    pub grew: bool,
}

fn end_of(at: Pos, s: &str) -> Pos {
    match s.rfind('\n') {
        None => (at.0, at.1 + s.chars().count()),
        Some(i) => (at.0 + s.matches('\n').count(), s[i + 1..].chars().count()),
    }
}

fn byte(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map_or(s.len(), |x| x.0)
}

/// Что показать вместо символа и сколько столбцов это займёт.
fn cell(c: char) -> (char, usize) {
    match c {
        '\t' => (' ', TAB),
        '\r' => ('␍', 1),
        c if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => ('·', 1),
        c => (c, c.width().unwrap_or(0)),
    }
}

impl Editor {
    pub fn open(path: PathBuf, name: String, line: usize, pal: &Palette) -> Result<Editor> {
        let m = fs::metadata(&path)?;
        if !m.is_file() {
            bail!("{}", tr!("править можно только файлы", "only files can be edited"));
        }
        if m.len() > MAX {
            bail!("{}", trf!("файл больше {}: откройте его в редакторе (Enter)", "the file is larger than {}: open it in an editor (Enter)", human_size(MAX)));
        }
        let mut disk = Vec::new();
        fs::File::open(&path)?.take(MAX + 1).read_to_end(&mut disk)?;
        let (text, format) = parse(&disk)?;
        let paint = Paint::new(&name, &text, pal);
        let mut e = Editor::with(path, name, &text, format, paint);
        e.disk = disk;
        e.cursor.0 = line.min(e.lines.len() - 1);
        e.top = e.cursor.0;
        Ok(e)
    }

    fn with(path: PathBuf, name: String, text: &str, format: Format, paint: Paint) -> Editor {
        let lines: Vec<String> = text.split('\n').map(String::from).collect();
        let lead = |s: &String| s.len() - s.trim_start_matches(' ').len();
        let indent = if lines.iter().any(|l| l.starts_with('\t')) || name == "Makefile" {
            "\t".into()
        } else {
            " ".repeat(lines.iter().map(lead).filter(|n| [2, 4, 8].contains(n)).min().unwrap_or(4))
        };
        Editor {
            path,
            name,
            lines,
            cursor: (0, 0),
            mark: None,
            goal: None,
            top: 0,
            left: 0,
            format,
            indent,
            disk: vec![],
            undo: vec![],
            redo: vec![],
            clean: Some(0),
            saving: false,
            close: false,
            ask: None,
            paint,
            painting: false,
            body: Rect::default(),
            drag: false,
            grew: false,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn dirty(&self) -> bool {
        self.clean != Some(self.undo.len())
    }

    fn len(&self, row: usize) -> usize {
        self.lines[row].chars().count()
    }

    /// Выделение, начало раньше конца.
    fn range(&self) -> Option<(Pos, Pos)> {
        self.mark.filter(|m| *m != self.cursor).map(|m| (m.min(self.cursor), m.max(self.cursor)))
    }

    fn slice(&self, (a, b): (Pos, Pos)) -> String {
        if a.0 == b.0 {
            let l = &self.lines[a.0];
            return l[byte(l, a.1)..byte(l, b.1)].into();
        }
        let (first, last) = (&self.lines[a.0], &self.lines[b.0]);
        let mut v = vec![&first[byte(first, a.1)..]];
        v.extend(self.lines[a.0 + 1..b.0].iter().map(String::as_str));
        v.push(&last[..byte(last, b.1)]);
        v.join("\n")
    }

    /// Единственное место, где меняется текст.
    fn put(&mut self, at: Pos, was: &str, now: &str) {
        let to = end_of(at, was);
        let tail = self.lines[to.0][byte(&self.lines[to.0], to.1)..].to_string();
        let keep = byte(&self.lines[at.0], at.1);
        let mut new = self.lines[at.0][..keep].to_string() + now;
        self.cursor = end_of(at, now);
        new += &tail;
        self.lines.splice(at.0..=to.0, new.split('\n').map(String::from));
        self.paint.forget(at.0);
        self.mark = None;
        self.goal = None;
    }

    fn replace(&mut self, (a, b): (Pos, Pos), now: &str) {
        let was = self.slice((a, b));
        if was.is_empty() && now.is_empty() {
            return;
        }
        let cursor = self.cursor;
        self.put(a, &was, now);
        self.redo.clear();
        if self.clean.is_some_and(|n| n > self.undo.len()) {
            self.clean = None;
        }
        // набранное подряд слово отменяется целиком
        let word = now.chars().count() == 1 && now.chars().all(char::is_alphanumeric);
        let fresh = self.clean != Some(self.undo.len());
        let typed = |l: &&mut Step| fresh && word && was.is_empty() && l.was.is_empty() && l.now.chars().all(char::is_alphanumeric) && end_of(l.at, &l.now) == a;
        if let Some(l) = self.undo.last_mut().filter(typed) {
            l.now += now;
            return;
        }
        self.undo.push(Step { at: a, was, now: now.into(), cursor });
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
            self.clean = self.clean.and_then(|n| n.checked_sub(1));
        }
    }

    pub fn insert(&mut self, s: &str) {
        let r = self.range().unwrap_or((self.cursor, self.cursor));
        self.replace(r, s);
    }

    /// Вставка из терминала: переводы строк он присылает по-своему.
    pub fn paste(&mut self, s: &str) {
        self.insert(&s.replace("\r\n", "\n").replace('\r', "\n"));
    }

    fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.put(s.at, &s.now, &s.was);
        self.cursor = s.cursor;
        self.redo.push(s);
        true
    }

    fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.put(s.at, &s.was, &s.now);
        self.undo.push(s);
        true
    }

    fn before(&self, p: Pos) -> Pos {
        match p {
            (0, 0) => p,
            (r, 0) => (r - 1, self.len(r - 1)),
            (r, c) => (r, c - 1),
        }
    }

    fn after(&self, p: Pos) -> Pos {
        match p {
            (r, c) if c < self.len(r) => (r, c + 1),
            (r, _) if r + 1 < self.lines.len() => (r + 1, 0),
            _ => p,
        }
    }

    /// На слово влево или вправо.
    fn word(&self, right: bool) -> Pos {
        let l: Vec<char> = self.lines[self.cursor.0].chars().collect();
        let is = |c: char| c.is_alphanumeric() || c == '_';
        let (r, mut c) = self.cursor;
        if right {
            if c == l.len() {
                return self.after(self.cursor);
            }
            while c < l.len() && is(l[c]) {
                c += 1;
            }
            while c < l.len() && !is(l[c]) {
                c += 1;
            }
        } else {
            if c == 0 {
                return self.before(self.cursor);
            }
            while c > 0 && !is(l[c - 1]) {
                c -= 1;
            }
            while c > 0 && is(l[c - 1]) {
                c -= 1;
            }
        }
        (r, c)
    }

    fn column(&self, (r, c): Pos) -> usize {
        self.lines[r].chars().take(c).map(|c| cell(c).1).sum()
    }

    /// Символ, который стоит в столбце экрана.
    fn at_column(&self, r: usize, x: usize) -> usize {
        let (mut w, mut n) = (0, 0);
        for c in self.lines[r].chars() {
            let cw = cell(c).1;
            if w + cw.div_ceil(2).max(1) > x {
                break;
            }
            w += cw;
            n += 1;
        }
        n
    }

    fn vertical(&mut self, d: isize) {
        let x = self.goal.unwrap_or_else(|| self.column(self.cursor));
        let r = self.cursor.0.saturating_add_signed(d).min(self.lines.len() - 1);
        self.cursor = (r, self.at_column(r, x));
        self.goal = Some(x);
    }

    /// Перемещение курсора. `false` — это не клавиша перемещения.
    fn motion(&mut self, k: Key) -> bool {
        let page = (self.body.height as isize - 1).max(1);
        let (from, goal) = (self.cursor, self.goal);
        // без Shift стрелка снимает выделение и встаёт на его край
        if let (Some((a, b)), false, false, Code::Left | Code::Right) = (self.range(), k.shift, k.ctrl, k.code) {
            self.cursor = if k.code == Code::Left { a } else { b };
            self.mark = None;
            return true;
        }
        self.goal = None;
        match k.code {
            Code::Up | Code::Down | Code::PageUp | Code::PageDown => {
                self.goal = goal;
                self.vertical(match k.code {
                    Code::Up => -1,
                    Code::Down => 1,
                    Code::PageUp => -page,
                    _ => page,
                });
            }
            Code::Left if k.ctrl || k.alt => self.cursor = self.word(false),
            Code::Right if k.ctrl || k.alt => self.cursor = self.word(true),
            Code::Left => self.cursor = self.before(self.cursor),
            Code::Right => self.cursor = self.after(self.cursor),
            Code::Home if k.ctrl => self.cursor = (0, 0),
            Code::End if k.ctrl => self.cursor = (self.lines.len() - 1, self.len(self.lines.len() - 1)),
            Code::Home => {
                // сначала к тексту, потом в самое начало
                let l = &self.lines[from.0];
                let text = l.chars().take_while(|c| c.is_whitespace()).count();
                self.cursor.1 = if from.1 == text { 0 } else { text };
            }
            Code::End => self.cursor.1 = self.len(from.0),
            _ => {
                self.goal = goal;
                return false;
            }
        }
        if k.shift {
            self.mark = self.mark.or(Some(from));
        } else {
            self.mark = None;
        }
        true
    }

    fn edit(&mut self, raw: Key) {
        match raw.code {
            Code::Char(c) if !raw.ctrl && !raw.alt => self.insert(c.encode_utf8(&mut [0; 4])),
            Code::Enter => {
                let (r, c) = self.range().map_or(self.cursor, |x| x.0);
                let lead: String = self.lines[r].chars().take(c).take_while(|c| matches!(c, ' ' | '\t')).collect();
                self.insert(&format!("\n{lead}"));
            }
            Code::Tab if !raw.shift => {
                let s = self.indent.clone();
                self.insert(&s);
            }
            Code::Backspace => {
                let r = self.range().unwrap_or((self.before(self.cursor), self.cursor));
                self.replace(r, "");
            }
            Code::Delete => {
                let r = self.range().unwrap_or((self.cursor, self.after(self.cursor)));
                self.replace(r, "");
            }
            _ => {}
        }
    }

    /// Держит курсор в видимой части.
    fn scroll(&mut self, h: usize, w: usize) {
        let (r, x) = (self.cursor.0, self.column(self.cursor));
        self.top = self.top.clamp((r + 1).saturating_sub(h), r);
        self.left = self.left.clamp((x + 1).saturating_sub(w), x);
    }
}

/// Записывает правку. Файл остаётся тем же: права, владелец, метки и ссылки на него не меняются.
/// Прежнее содержимое остаётся среди прошлых версий, `keep` — сколько их хранить.
fn save(path: &Path, disk: &[u8], new: &[u8], force: bool, keep: usize) -> Result<bool> {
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
    let spare = state::file(&format!("edit-{}.bak", std::process::id()));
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
        return Err(match spare.filter(|_| !back) {
            Some(p) => e.context(trf!("запись оборвалась, ваш текст цел: {}", "writing was interrupted, your text is safe in {}", p.display())),
            None => {
                let _ = state::file(&format!("edit-{}.bak", std::process::id())).map(fs::remove_file);
                e
            }
        });
    }
    if let Some(p) = spare {
        let _ = fs::remove_file(p);
    }
    Ok(true)
}

/// Возвращает прошлую версию на место файла или, если `beside`, кладёт рядом и отдаёт путь.
pub fn put_version(path: &Path, v: &versions::Version, beside: bool, keep: usize) -> Result<Option<PathBuf>> {
    let b = versions::read(v)?;
    if beside {
        return put_beside(path, &b).map(Some);
    }
    save(path, &[], &b, true, keep)?;
    Ok(None)
}

fn put_beside(path: &Path, b: &[u8]) -> Result<PathBuf> {
    let dir = path.parent().context("no parent")?;
    let to = easy_tui_core::naming::reserve(dir, path.file_name().context("no name")?, false)?;
    fs::write(&to, b)?;
    Ok(to)
}

impl App {
    pub fn open_editor(&mut self) {
        let Some(e) = self.panel().current().cloned() else { return };
        if e.is_dir || e.broken {
            return self.say(tr!("править можно только файлы", "only files can be edited"));
        }
        if arcfs::is_inside(&e.path) {
            return self.say(tr!("файл в архиве не поправить: сначала скопируйте его (Ctrl+C)", "a file in an archive cannot be edited: copy it out first (Ctrl+C)"));
        }
        // курсор встаёт на строку, которую сейчас читают
        let line = self.preview.as_ref().filter(|_| self.preview_ready()).and_then(|p| {
            let found = self.reveal.as_ref().filter(|r| r.0 == e.path).and_then(|r| if let crate::docs::Spot::Line(n) = r.1 { Some(n) } else { None });
            found.or_else(|| p.lines.get(self.preview_scroll..)?.iter().zip(&p.rows[self.preview_scroll..]).find(|x| x.1.skip > 0)?.0.spans.first()?.content.trim().parse().ok())
        });
        let pal = self.pal.clone();
        self.bg(move |tx| {
            let r = Editor::open(e.path, e.name, line.unwrap_or(1).saturating_sub(1), &pal);
            let _ = tx.send(Msg::Edit(r.map(Box::new).map_err(|e| format!("{e:#}"))));
        });
    }

    pub fn on_editor(&mut self, r: Result<Box<Editor>, String>) {
        let mut e = match r {
            Ok(e) => e,
            Err(e) => return self.err(e),
        };
        // пока файл читался, могли уйти
        if self.modal.is_some() || self.editor.is_some() || self.panel().current().is_none_or(|x| x.path != e.path) {
            return;
        }
        if self.runner_view == RunnerView::Full {
            self.runner_view = RunnerView::Split;
        }
        self.preview_sel = Default::default();
        if self.areas.preview.width == 0 {
            self.preview_big = true;
            e.grew = true;
        }
        self.focus = crate::app::Focus::Files;
        self.editor = Some(e);
    }

    fn close_editor(&mut self) {
        if let Some(e) = self.editor.take() {
            self.preview_big &= !e.grew;
            self.cache.retain(|c| c.0.path != e.path);
            self.preview_key = None;
            self.reload_all();
        }
    }

    fn save_editor(&mut self, force: bool, beside: bool) {
        let Some(e) = self.editor.as_mut().filter(|e| !e.saving) else { return };
        let new = match encode(&e.text(), e.format) {
            Ok(b) => b,
            Err(x) => {
                e.close = false;
                return self.err(format!("{x:#}"));
            }
        };
        e.saving = true;
        let (path, disk) = (e.path.clone(), e.disk.clone());
        let keep = self.set.config.keep_versions;
        self.bg(move |tx| {
            let r = (|| -> Result<Saved> {
                if beside {
                    return Ok(Saved::Beside(put_beside(&path, &new)?));
                }
                Ok(if save(&path, &disk, &new, force, keep)? { Saved::Done(new) } else { Saved::Changed })
            })();
            let _ = tx.send(Msg::Saved(path, r.unwrap_or_else(|e| Saved::Failed(format!("{e:#}")))));
        });
    }

    pub fn on_saved(&mut self, path: PathBuf, r: Saved) {
        let Some(e) = self.editor.as_mut().filter(|e| e.path == path) else { return };
        e.saving = false;
        let close = std::mem::take(&mut e.close);
        match r {
            Saved::Done(b) => {
                e.disk = b;
                let (name, dirty) = (e.name.clone(), e.dirty());
                self.say(trf!("сохранено: {name}", "saved: {name}"));
                if close && !dirty {
                    self.close_editor();
                } else {
                    self.reload_all();
                }
            }
            Saved::Beside(p) => {
                self.close_editor();
                self.say(trf!("ваша правка сохранена рядом: {}", "your version is saved as {}", crate::trash::name_of(&p)));
            }
            Saved::Changed => {
                e.ask = Some(Ask::Changed);
                e.clean = None;
            }
            Saved::Failed(s) => {
                e.clean = None;
                self.err(trf!("не сохранено: {s}", "not saved: {s}"));
            }
        }
    }

    fn begin_save(&mut self, force: bool, close: bool) {
        if let Some(e) = self.editor.as_mut().filter(|e| !e.saving) {
            e.close = close;
            // правки, сделанные во время записи, снова пометят текст несохранённым
            e.clean = Some(e.undo.len());
            self.save_editor(force, false);
            if let Some(e) = self.editor.as_mut().filter(|e| !e.saving) {
                e.clean = None; // записать не удалось даже начать
            }
        }
    }

    pub fn editor_key(&mut self, raw: Key, k: Key) {
        let Some(e) = &mut self.editor else { return };
        if let Some(ask) = e.ask.take() {
            match (ask, k.code) {
                (Ask::Leave, Code::Enter | Code::Char('y')) => self.begin_save(false, true),
                (Ask::Leave, Code::Char('n')) => self.close_editor(),
                (Ask::Changed, Code::Char('c')) => self.save_editor(false, true),
                (Ask::Changed, Code::Char('r')) => self.begin_save(true, false),
                (_, Code::Esc) => {}
                _ => e.ask = Some(ask), // случайная клавиша ничего не решает
            }
            return;
        }
        match k.code {
            Code::Esc if e.saving => {}
            Code::Esc if e.range().is_some() => e.mark = None,
            Code::Esc if e.dirty() => e.ask = Some(Ask::Leave),
            Code::Esc => self.close_editor(),
            Code::Char('s') if k.ctrl => {
                if e.dirty() {
                    self.begin_save(false, false);
                } else {
                    self.say(tr!("правок нет", "nothing to save"));
                }
            }
            Code::Char('z') if k.ctrl && !k.shift => {
                if !e.undo() {
                    self.say(tr!("отменять нечего", "nothing to undo"));
                }
            }
            Code::Char('y' | 'Z' | 'z') if k.ctrl => {
                e.redo();
            }
            Code::Char('a') if k.ctrl => {
                e.mark = Some((0, 0));
                e.cursor = (e.lines.len() - 1, e.len(e.lines.len() - 1));
            }
            Code::Char(c @ ('c' | 'x')) if k.ctrl => {
                // без выделения — вся строка
                let r = e.range().unwrap_or(((e.cursor.0, 0), e.after((e.cursor.0, e.len(e.cursor.0)))));
                let s = e.slice(r);
                if c == 'x' {
                    e.replace(r, "");
                }
                self.yank = s.clone();
                self.copy_selected(&s);
            }
            Code::Char('v') if k.ctrl => {
                let s = self.yank.clone();
                if s.is_empty() {
                    self.say(tr!("текст из других программ вставляет терминал: Cmd+V или Ctrl+Shift+V", "your terminal pastes text from other programs: Cmd+V or Ctrl+Shift+V"));
                } else {
                    e.paste(&s);
                }
            }
            _ => {
                if !e.motion(raw) {
                    e.edit(raw);
                }
            }
        }
    }

    pub fn editor_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(e) = &mut self.editor else { return };
        let b = e.body;
        if b.width == 0 || b.height == 0 {
            return;
        }
        let point = |e: &Editor| {
            let r = (e.top + at.y.clamp(b.y, b.bottom() - 1).saturating_sub(b.y) as usize).min(e.lines.len() - 1);
            (r, e.at_column(r, e.left + at.x.saturating_sub(b.x) as usize))
        };
        match k {
            MouseEventKind::Down(MouseButton::Left) if self.areas.preview.contains(at) => {
                e.cursor = point(e);
                (e.mark, e.goal, e.drag) = (Some(e.cursor), None, true);
            }
            MouseEventKind::Down(MouseButton::Left) => return self.say(tr!("идёт правка: Ctrl+S — сохранить, Esc — выйти", "editing: Ctrl+S to save, Esc to leave")),
            MouseEventKind::Drag(MouseButton::Left) if e.drag => {
                if at.y < b.y {
                    e.top = e.top.saturating_sub(1);
                } else if at.y >= b.bottom() {
                    e.top = (e.top + 1).min(e.lines.len().saturating_sub(b.height as usize));
                }
                e.cursor = point(e);
            }
            MouseEventKind::Up(MouseButton::Left) => e.drag = false,
            MouseEventKind::ScrollUp => e.vertical(-3),
            MouseEventKind::ScrollDown => e.vertical(3),
            _ => {}
        }
        if matches!(k, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) {
            e.mark = None;
        }
    }
}

/// Заголовок окна шириной до `w` и подпись снизу.
pub fn titles(e: &Editor, w: usize) -> (String, String) {
    let state = match (e.saving, e.dirty()) {
        (true, _) => tr!(" · сохраняю…", " · saving…"),
        (_, true) => tr!(" · не сохранено", " · not saved"),
        _ => "",
    };
    let mut bottom = format!("{}:{}", e.cursor.0 + 1, e.cursor.1 + 1);
    if e.format.enc != encoding_rs::UTF_8 {
        bottom += &format!(" {}", e.format.enc.name());
    }
    if e.format.crlf {
        bottom += " CRLF";
    }
    // состояние важнее длинного имени
    let state = tr!(" · правка", " · editing").to_string() + state;
    let name = fit(&crate::preview::clean(&e.name), w.saturating_sub(state.width()).max(6));
    (name.trim_end().to_string() + &state, bottom)
}

/// Вопрос занимает нижние строки окна: в рамку он не поместился бы.
fn question(e: &Editor) -> Option<[&'static str; 4]> {
    Some(match e.ask? {
        Ask::Leave => [tr!("Правка не сохранена", "Your changes are not saved"), tr!("Enter — сохранить и выйти", "Enter — save and leave"), tr!("n — выйти без сохранения", "n — leave without saving"), tr!("Esc — править дальше", "Esc — keep editing")],
        Ask::Changed => [tr!("Файл изменила другая программа", "Another program changed the file"), tr!("c — сохранить копию рядом", "c — save a copy next to it"), tr!("r — заменить чужую версию", "r — replace their version"), tr!("Esc — править дальше", "Esc — keep editing")],
    })
}

pub fn draw(f: &mut Frame, mut r: Rect, e: &mut Editor, focus: bool, p: &Palette) {
    if let Some(q) = question(e) {
        let h = (q.len() as u16).min(r.height);
        r.height -= h;
        for (i, s) in q.iter().take(h as usize).enumerate() {
            let c = if i == 0 { p.orange } else { p.fg };
            put(f, Rect { y: r.bottom(), height: h, ..r }, i, Line::styled(fit(&format!(" {s}"), r.width as usize), Style::new().fg(c).bg(p.panel_alt)));
        }
    }
    let digits = e.lines.len().to_string().len().max(3);
    let lead = (digits + 1).min(r.width as usize) as u16;
    e.body = Rect { x: r.x + lead, width: r.width - lead, ..r };
    let (h, w) = (e.body.height as usize, e.body.width as usize);
    if h == 0 || w == 0 {
        return;
    }
    if !e.drag {
        e.scroll(h, w);
    }
    e.painting = !e.paint.reach(&e.lines, e.top, Duration::from_millis(25));
    let range = e.range();
    for y in 0..h.min(e.lines.len() - e.top) {
        let n = e.top + y;
        let here = n == e.cursor.0;
        let bg = if here { p.cursor } else { p.panel };
        let num = Line::from(Span::styled(format!("{:>digits$} ", n + 1), Style::new().fg(if here { p.yellow } else { p.border })));
        f.render_widget(num, Rect { y: r.y + y as u16, height: 1, width: lead, ..r });
        let colors = e.paint.line(&e.lines, n);
        let row = Rect { y: r.y + y as u16, height: 1, ..e.body };
        let buf = f.buffer_mut();
        buf.set_style(row, Style::new().bg(bg));
        let mut x = 0;
        for (i, c) in e.lines[n].chars().chain(std::iter::once('\n')).enumerate() {
            let (g, cw) = if c == '\n' { (' ', 1) } else { cell(c) };
            let on = range.is_some_and(|(a, b)| a <= (n, i) && (n, i) < b);
            if x >= e.left + w || c == '\n' && !on {
                break;
            }
            let fg = if on { p.panel } else { colors.get(i).copied().unwrap_or(p.fg) };
            let st = Style::new().fg(fg).bg(if on { p.yellow } else { bg });
            if cw == 0 {
                continue; // составные знаки не рисуем, но в файле они остаются
            }
            for k in 0..cw {
                if x + k >= e.left && x + k < e.left + w {
                    let at = (row.x + (x + k - e.left) as u16, row.y);
                    let whole = x >= e.left && x + cw <= e.left + w;
                    let cell = &mut buf[at];
                    if c == '\t' || !whole {
                        cell.set_symbol(" ");
                    } else if k == 0 {
                        cell.set_char(g);
                    } else {
                        cell.set_symbol(""); // вторая половина широкого знака
                    }
                    cell.set_style(st);
                }
            }
            x += cw;
        }
    }
    let x = e.column(e.cursor);
    if focus && e.ask.is_none() && (e.top..e.top + h).contains(&e.cursor.0) && (e.left..e.left + w).contains(&x) {
        f.set_cursor_position(Position::new(e.body.x + (x - e.left) as u16, e.body.y + (e.cursor.0 - e.top) as u16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str) -> Editor {
        let (t, f) = parse(s.as_bytes()).unwrap();
        Editor::with("/x".into(), "x.txt".into(), &t, f, Paint::default())
    }
    fn press(e: &mut Editor, keys: &str) {
        for w in keys.split_whitespace() {
            let k = Key::parse(w).unwrap();
            if !e.motion(k) {
                e.edit(k);
            }
        }
    }

    #[test]
    fn typing_undo_and_redo() {
        let mut e = ed("один\n  два\n");
        assert!(!e.dirty());
        press(&mut e, "down end");
        for c in "ab c".chars() {
            e.edit(Key::new(Code::Char(c)));
        }
        press(&mut e, "enter");
        assert_eq!(e.text(), "один\n  дваab c\n  \n");
        press(&mut e, "backspace backspace backspace");
        assert_eq!((e.text().as_str(), e.cursor), ("один\n  дваab c\n", (1, 9)));
        let full = e.text();
        while e.undo() {}
        assert_eq!(e.text(), "один\n  два\n");
        assert!(!e.dirty());
        while e.redo() {}
        assert_eq!(e.text(), full);
        // к сохранённому состоянию после новой правки уже не вернуться
        e.clean = Some(e.undo.len());
        e.undo();
        e.insert("z");
        assert!(e.dirty() && e.clean.is_none());
    }

    #[test]
    fn selection_over_lines() {
        let mut e = ed("abc\nдеж\nxyz");
        press(&mut e, "right shift+down shift+down");
        assert_eq!(e.slice(e.range().unwrap()), "bc\nдеж\nx");
        e.insert("-\n-");
        assert_eq!((e.text().as_str(), e.cursor), ("a-\n-yz", (1, 1)));
        e.undo();
        assert_eq!(e.text(), "abc\nдеж\nxyz");
        press(&mut e, "ctrl+home shift+ctrl+end delete");
        assert_eq!(e.text(), "");
        press(&mut e, "backspace delete up down left right pageup end home");
        assert_eq!((e.text().as_str(), e.cursor), ("", (0, 0)));
        e.paste("1\r\n2\r3");
        assert_eq!(e.text(), "1\n2\n3");
    }

    #[test]
    fn columns_with_tabs_and_wide_letters() {
        let mut e = ed("\tx\n漢字y\nabcdefgh");
        assert_eq!(e.indent, "\t");
        assert_eq!((e.column((0, 1)), e.column((1, 2))), (4, 4));
        press(&mut e, "right down");
        assert_eq!(e.cursor, (1, 2));
        press(&mut e, "down");
        assert_eq!(e.cursor, (2, 4));
        press(&mut e, "ctrl+left");
        assert_eq!(e.cursor, (2, 0));
    }

    #[test]
    fn highlighting_goes_in_steps() {
        let text = "\"\"\"\n".to_string() + &"x = 1\n".repeat(300) + "\"\"\"\ny = 2";
        let pal = Palette::new(&Default::default());
        let lines: Vec<String> = text.split('\n').map(String::from).collect();
        let mut p = Paint::new("a.py", &text, &pal);
        assert!(!p.reach(&lines, 300, Duration::ZERO) && p.line(&lines, 300).is_empty());
        while !p.reach(&lines, 302, Duration::from_millis(1)) {}
        // внутри строки в тройных кавычках всё одного цвета
        let inside = p.line(&lines, 300);
        assert!(!inside.is_empty() && inside.iter().all(|c| *c == inside[0]) && p.line(&lines, 302)[0] != inside[0]);
        p.forget(5);
        assert!(p.line(&lines, 300).is_empty() && !p.line(&lines, 5).is_empty());
    }

    #[test]
    fn formats_survive() {
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain("да\r\nнет\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let cp1251 = encoding_rs::WINDOWS_1251.encode("Привет, это обычный русский текст для проверки\nвторая строка\n").0.into_owned();
        let all: [&[u8]; 8] = [b"", b"a\nb", b"a\r\nb\r\n", b"a\r\nb\nc", b"\xef\xbb\xbfx\n", "ы\n".as_bytes(), &utf16, &cp1251];
        for b in all {
            let (s, f) = parse(b).unwrap();
            assert_eq!(encode(&s, f).unwrap(), b);
            assert_eq!(s.contains("\r\n"), b == b"a\r\nb\nc");
        }
        assert!(parse(b"\0\x01\x02").is_err());
        let (s, f) = parse(&cp1251).unwrap();
        assert!(s.starts_with("Привет") && encode("漢", f).is_err());
    }

    #[test]
    fn saving_is_careful() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        fs::write(&p, "long old text").unwrap();
        assert!(save(&p, b"long old text", b"new", false, 0).unwrap());
        assert_eq!(fs::read(&p).unwrap(), b"new");
        fs::write(&p, "theirs").unwrap();
        assert!(!save(&p, b"new", b"mine", false, 0).unwrap());
        assert_eq!(fs::read(&p).unwrap(), b"theirs");
        assert!(save(&p, b"new", b"mine", true, 0).unwrap());
        // файл удалили: молча не создаём
        fs::remove_file(&p).unwrap();
        assert!(!save(&p, b"mine", b"x", false, 0).unwrap() && !p.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            fs::write(&p, "1").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
            let l = d.path().join("link");
            std::os::unix::fs::symlink(&p, &l).unwrap();
            let ino = p.metadata().unwrap().ino();
            assert!(save(&l, b"1", b"22", false, 0).unwrap());
            let m = p.metadata().unwrap();
            assert_eq!((m.ino(), m.mode() & 0o777, m.len()), (ino, 0o640, 2));
            assert!(l.symlink_metadata().unwrap().is_symlink());
        }
    }
}
