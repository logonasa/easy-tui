//! Замена текста в файлах (`g R` или `Ctrl+R` в поиске `g r`): строка как есть и под ней какой станет.
use crate::app::{App, Modal, Msg};
use crate::edit::Edit;
use crate::markdown::fit;
use crate::preview::clean;
use crate::search::{self, Lines};
use crate::theme::Palette;
use crate::ui::{edit_line, popup, put, row, short_path, window, SPIN};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::replace::{Edit as Change, Patch};
use easy_tui_core::tasks::Job;
use easy_tui_core::{tr, trf, CancellationToken};
use grep_matcher::{Captures, Matcher};
use grep_regex::RegexMatcher;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Номер «поля», которое на самом деле список.
const LIST: usize = 2;
const LABEL: usize = 10;

pub struct Replace {
    pub find: Edit,
    pub with: Edit,
    pub field: usize,
    base: PathBuf,
    m: Option<Arc<RegexMatcher>>,
    files: Vec<File>,
    /// Файл и строка в нём; `None` — сам файл.
    sel: (usize, Option<usize>),
    pub busy: bool,
    old: bool,
    note: Option<String>,
    cancel: CancellationToken,
    gen: u64,
    fields: Rect,
    body: Rect,
    top: usize,
}

struct File {
    found: Lines,
    /// Строки, которые менять не надо.
    off: Vec<bool>,
}

impl Drop for Replace {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Что и на что меняется в строке: место в байтах, прежний и новый текст.
fn changes(m: &RegexMatcher, text: &[u8], with: &str) -> Vec<(usize, String, String)> {
    let mut out = vec![];
    let mut add = |a: usize, b: usize, new: Option<String>| {
        if let (Ok(old), Some(new), true) = (std::str::from_utf8(&text[a..b]), new, a < b) {
            out.push((a, old.to_string(), new));
        }
        true
    };
    // `$1` значит что-то, только если в запросе есть скобки
    if m.capture_count() > 1 {
        if let Ok(mut c) = m.new_captures() {
            let _ = m.captures_iter(text, &mut c, |c| {
                let mut new = vec![];
                c.interpolate(|n| m.capture_index(n), text, with.as_bytes(), &mut new);
                let x = c.get(0).unwrap_or(grep_matcher::Match::zero(0));
                add(x.start(), x.end(), String::from_utf8(new).ok())
            });
        }
    } else {
        let _ = m.find_iter(text, |x| add(x.start(), x.end(), Some(with.to_string())));
    }
    out
}

impl File {
    /// В файле другая кодировка, и новый текст испортил бы его.
    fn alien(&self, with: &str) -> bool {
        !self.found.utf8 && !with.is_ascii()
    }
    fn all_off(&self) -> bool {
        self.off.iter().all(|x| *x)
    }
}

impl Replace {
    fn rows(&self) -> Vec<(usize, Option<(usize, bool)>)> {
        let mut v = vec![];
        for (i, f) in self.files.iter().enumerate() {
            v.push((i, None));
            if i == self.sel.0 {
                v.extend((0..f.off.len()).flat_map(|h| [(i, Some((h, false))), (i, Some((h, true)))]));
            }
        }
        v
    }

    fn by(&mut self, d: isize) {
        for _ in 0..d.unsigned_abs() {
            let (f, h) = self.sel;
            let n = |f: usize| self.files[f].off.len();
            self.sel = match (d > 0, h) {
                _ if self.files.is_empty() => return,
                (true, None) => (f, Some(0)),
                (true, Some(h)) if h + 1 < n(f) => (f, Some(h + 1)),
                (true, _) if f + 1 < self.files.len() => (f + 1, None),
                (false, Some(0)) => (f, None),
                (false, Some(h)) => (f, Some(h - 1)),
                (false, None) if f > 0 => (f - 1, Some(n(f - 1) - 1)),
                _ => return,
            };
        }
    }

    fn toggle(&mut self) {
        let Some(f) = self.files.get_mut(self.sel.0) else { return };
        match self.sel.1 {
            Some(h) => f.off[h] = !f.off[h],
            None => {
                let off = !f.all_off();
                f.off.fill(off);
            }
        }
    }

    /// Сколько будет замен, всего найдено и в скольких файлах заменим.
    fn total(&self) -> (usize, usize, usize) {
        let with = self.with.get();
        let (mut on, mut all, mut files) = (0, 0, 0);
        for f in &self.files {
            let here: usize = f.found.lines.iter().zip(&f.off).filter(|(_, off)| !**off).map(|(l, _)| l.count).sum();
            let here = if f.alien(&with) { 0 } else { here };
            all += f.found.lines.iter().map(|l| l.count).sum::<usize>();
            on += here;
            files += usize::from(here > 0);
        }
        (on, all, files)
    }

    fn patches(&self) -> Vec<Patch> {
        let (Some(m), with) = (&self.m, self.with.get()) else { return vec![] };
        let one = |f: &File| {
            let lines = f.found.lines.iter().zip(&f.off).filter(|(_, off)| !**off);
            let edits = lines.flat_map(|(l, _)| changes(m, &l.text, &with).into_iter().map(|(at, old, new)| Change { line: l.line, at, old, new }));
            Patch { path: self.base.join(&f.found.path), edits: edits.filter(|e| e.old != e.new).collect() }
        };
        self.files.iter().filter(|f| !f.alien(&with)).map(one).filter(|p| !p.edits.is_empty()).collect()
    }
}

impl App {
    /// `find` — запрос из поиска `g r`: тогда сразу печатаем, на что менять.
    pub fn open_replace(&mut self, find: &str) {
        let n = find.chars().count();
        let mut w = Box::new(Replace {
            find: Edit::selected(find, n),
            with: Edit::default(),
            field: usize::from(n > 0),
            base: self.cwd(),
            m: None,
            files: vec![],
            sel: (0, None),
            busy: false,
            old: false,
            note: None,
            cancel: CancellationToken::new(),
            gen: 0,
            fields: Rect::default(),
            body: Rect::default(),
            top: 0,
        });
        self.look_for(&mut w, Duration::ZERO);
        self.modal = Some(Modal::Replace(w));
    }

    /// Начинает поиск заново.
    pub fn look_for(&mut self, w: &mut Replace, pause: Duration) {
        self.gen += 1;
        w.cancel.cancel();
        w.cancel = CancellationToken::new();
        w.gen = self.gen;
        let q = w.find.get();
        self.last_grep = q.clone();
        (w.m, w.note, w.old, w.busy) = (None, None, true, !q.is_empty());
        if q.is_empty() {
            w.files.clear();
            (w.old, w.sel) = (false, (0, None));
            return;
        }
        match search::matcher(&q) {
            Ok((m, note)) => (w.m, w.note) = (Some(Arc::new(m)), note),
            Err(e) => {
                w.files.clear();
                (w.busy, w.old, w.note) = (false, false, Some(e));
                return;
            }
        }
        let (gen, base, cancel, m) = (w.gen, w.base.clone(), w.cancel.clone(), w.m.clone());
        self.bg(move |tx| {
            std::thread::sleep(pause);
            let Some(m) = m.filter(|_| !cancel.is_cancelled()) else { return };
            let note = search::lines(&base, &m, &cancel, &|f| {
                let _ = tx.send(Msg::Lines(gen, f));
            });
            if !cancel.is_cancelled() {
                let _ = tx.send(Msg::LinesEnd(gen, note));
            }
        });
    }

    pub fn on_lines(&mut self, gen: u64, f: Option<Lines>, note: Option<String>) {
        let Some(Modal::Replace(w)) = &mut self.modal else { return };
        if w.gen != gen {
            return;
        }
        if std::mem::take(&mut w.old) {
            w.files.clear();
            w.sel = (0, None);
        }
        match f {
            Some(f) => {
                // файлы приходят вразнобой, а список должен стоять на месте
                let at = w.files.partition_point(|x| x.found.path < f.path);
                if at <= w.sel.0 && !w.files.is_empty() && (w.sel != (0, None)) {
                    w.sel.0 += 1;
                }
                w.files.insert(at, File { off: vec![false; f.lines.len()], found: f });
            }
            None => {
                w.busy = false;
                let v: Vec<String> = w.note.take().into_iter().chain(note).collect();
                w.note = (!v.is_empty()).then(|| v.join(" · "));
            }
        }
    }

    /// `false` — окно закрыть.
    pub fn replace_key(&mut self, w: &mut Replace, raw: Key, k: Key) -> bool {
        match k.code {
            Code::Esc => {
                self.open_grep();
                return false;
            }
            Code::Tab if k.shift => w.field = (w.field + LIST) % (LIST + 1),
            Code::Tab => w.field = (w.field + 1) % (LIST + 1),
            Code::PageDown | Code::PageUp => {
                w.field = LIST;
                w.by(if k.code == Code::PageDown { 10 } else { -10 });
            }
            Code::Enter if w.field < LIST => w.field += 1,
            Code::Down if w.field < LIST => w.field += 1,
            Code::Up if w.field < LIST => w.field = 0,
            Code::Up if w.sel == (0, None) => w.field = 1,
            Code::Down => w.by(1),
            Code::Up => w.by(-1),
            Code::Enter => return !self.replace_now(w),
            Code::Char(' ') if w.field == LIST => w.toggle(),
            _ if w.field == 0 => {
                if w.find.key(raw) {
                    self.look_for(w, Duration::from_millis(200));
                }
            }
            _ if w.field == 1 => {
                w.with.key(raw);
            }
            _ => {}
        }
        true
    }

    fn replace_now(&mut self, w: &Replace) -> bool {
        if w.busy || w.old {
            self.say(tr!("поиск ещё идёт", "still searching"));
            return false;
        }
        let v = w.patches();
        if v.is_empty() {
            self.say(tr!("менять нечего", "nothing to change"));
            return false;
        }
        let n: usize = v.iter().map(|p| p.edits.len()).sum();
        self.say(trf!("замен: {n}, файлов: {}. Вернуть — u", "changes: {n}, files: {}. Press u to undo", v.len()));
        self.submit(Job::Replace(v, self.set.config.keep_versions));
        true
    }

    pub fn replace_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Replace(w)) = &mut self.modal else { return };
        match k {
            MouseEventKind::ScrollUp => w.by(-3),
            MouseEventKind::ScrollDown => w.by(3),
            MouseEventKind::Down(MouseButton::Left) if w.fields.contains(at) => w.field = (at.y - w.fields.y) as usize,
            MouseEventKind::Down(MouseButton::Left) if w.body.contains(at) => {
                if let Some((f, h)) = w.rows().get(w.top + (at.y - w.body.y) as usize).copied() {
                    (w.field, w.sel) = (LIST, (f, h.map(|h| h.0)));
                    // щелчок по самой галочке её и меняет
                    if at.x < w.body.x + if h.is_some() { 6 } else { 4 } {
                        w.toggle();
                    }
                }
            }
            _ => {}
        }
    }
}

/// Куски строки по порядку; `true` — изменённый.
fn pieces(text: &[u8], v: &[(usize, String, String)], new: bool) -> Vec<(String, bool)> {
    let (mut out, mut from) = (vec![], 0);
    let part = |b: &[u8]| clean(&String::from_utf8_lossy(b));
    for (at, a, b) in v {
        out.push((part(&text[from..*at]), false));
        out.push((clean(if new { b } else { a }), true));
        from = at + a.len();
    }
    out.push((part(&text[from..]), false));
    out
}

/// Укладывает куски в ширину `w` так, чтобы первый изменённый был виден.
fn shorten(mut v: Vec<(String, bool)>, w: usize) -> Vec<(String, bool)> {
    v[0].0 = v[0].0.trim_start().to_string();
    let head = v[0].0.width();
    if head + v.get(1).map_or(0, |x| x.0.width()) > w {
        let mut keep: Vec<char> = vec![];
        let mut n = 1;
        for c in v[0].0.chars().rev() {
            n += c.width().unwrap_or(0);
            if n > w / 3 {
                break;
            }
            keep.push(c);
        }
        v[0].0 = std::iter::once('…').chain(keep.into_iter().rev()).collect();
    }
    let mut room = w;
    for x in &mut v {
        let n = x.0.width();
        if n > room {
            x.0 = fit(&x.0, room);
        }
        room -= n.min(room);
    }
    v
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, x: &mut Replace) {
    let p = &a.pal;
    let muted = Style::new().fg(p.muted);
    let w = area.width.saturating_sub(6).clamp(60, 120);
    let (on, all, files) = x.total();
    let count = if x.busy { trf!("найдено: {all} {}", "found: {all} {}", SPIN[a.anim % 8]) } else { trf!("замен: {on} из {all}, файлов: {files}", "changes: {on} of {all}, files: {files}") };
    let bottom = match (x.find.text.is_empty(), x.field) {
        (true, _) => tr!("Esc — назад", "Esc to go back").to_string(),
        _ if w.min(area.width) < 80 => trf!("{count} · Enter", "{count} · Enter"),
        (_, LIST) => trf!("{count} · Space убрать · Enter заменить", "{count} · Space to skip · Enter to replace"),
        _ => trf!("{count} · Enter дальше · Esc назад", "{count} · Enter for next · Esc to go back"),
    };
    let dir = short_path(&x.base.display().to_string(), (w.min(area.width) / 2) as usize);
    let r = popup(f, area, w, area.height * 3 / 4, &trf!("Заменить в: {dir}", "Replace in: {dir}"), &bottom, p);
    x.fields = Rect { height: 2, ..r }.intersection(r);
    edit_line(f, row(r, 0), &fit(tr!("Найти", "Find"), LABEL), &x.find, x.field == 0, false, p);
    edit_line(f, row(r, 1), &fit(tr!("Заменить", "Replace"), LABEL), &x.with, x.field == 1, false, p);
    let (with, mut top) = (x.with.get(), 2);
    let empty = (with.is_empty() && !x.files.is_empty()).then(|| tr!("пусто: найденный текст исчезнет", "empty: the found text will be removed").to_string());
    if let Some(s) = x.note.clone().or(empty) {
        put(f, r, 2, Line::styled(fit(&s, r.width as usize), Style::new().fg(p.orange)));
        top = 3;
    } else {
        put(f, r, 2, Line::styled("─".repeat(r.width as usize), Style::new().fg(p.border)));
        top += 1;
    }
    x.body = Rect { y: r.y + top, height: r.height.saturating_sub(top), ..r };
    if x.files.is_empty() {
        let v: &[&str] = match (x.find.text.is_empty(), x.busy) {
            (true, _) => &[
                tr!("Сначала покажу все места, менять начну только по Enter в списке.", "You see every place first. Nothing changes until you press Enter in the list."),
                tr!("Строчными буквами — без учёта регистра. PDF и Word не меняются.", "Lowercase ignores case. PDF and Word files are not changed."),
                tr!("Можно регулярное выражение, а скобки из него вставить как $1.", "Regular expressions work, and groups can be used as $1."),
            ],
            (_, true) => &[tr!("ищу…", "searching…")],
            _ => &[tr!("ничего не найдено", "nothing found")],
        };
        for (i, s) in v.iter().enumerate() {
            put(f, x.body, i, Line::styled(s.to_string(), muted));
        }
        return;
    }
    let Some(m) = x.m.clone() else { return };
    let rows = x.rows();
    let h = x.body.height as usize;
    // у выбранной строки должно быть видно и «было», и «станет»
    let at = rows.iter().rposition(|(f, h)| (*f, h.map(|h| h.0)) == x.sel).unwrap_or(0);
    x.top = window(at, h, rows.len());
    let digits = x.files.get(x.sel.0).and_then(|f| f.found.lines.last()).map_or(1, |l| l.line.to_string().len());
    for (y, (i, line)) in rows.iter().skip(x.top).take(h).enumerate() {
        let file = &x.files[*i];
        let here = x.field == LIST && (*i, line.map(|l| l.0)) == x.sel;
        put(f, x.body, y, match line {
            None => file_line(a, file, here, *i == x.sel.0, file.alien(&with), r.width as usize),
            Some((n, new)) => change_line(file, *n, *new, here, digits, &m, &with, r.width as usize, p),
        });
    }
}

fn file_line(a: &App, x: &File, on: bool, open: bool, alien: bool, w: usize) -> Line<'static> {
    let p = &a.pal;
    let bg = Style::new().bg(if on { p.cursor } else { p.panel });
    let n: usize = x.found.lines.iter().map(|l| l.count).sum();
    let n = if alien { tr!(" другая кодировка, пропущу", " another encoding, will skip").to_string() } else { format!(" {n}") };
    let fold = if open { a.icons.pick("▾", "▾", "v") } else { a.icons.pick("▸", "▸", ">") };
    let mark = match (x.all_off() || alien, x.off.contains(&true)) {
        (true, _) => "[ ] ",
        (_, true) => "[-] ",
        _ => "[x] ",
    };
    let room = w.saturating_sub(n.width() + 6);
    Line::from(vec![
        Span::styled(mark, bg.fg(p.orange)),
        Span::styled(format!("{fold} "), bg.fg(p.muted)),
        Span::styled(fit(&short_path(&clean(&x.found.path), room), room), bg.fg(if on { p.yellow } else { p.aqua })),
        Span::styled(n, bg.fg(if alien { p.orange } else { p.yellow })),
    ])
}

#[allow(clippy::too_many_arguments)]
fn change_line(x: &File, n: usize, new: bool, on: bool, digits: usize, m: &RegexMatcher, with: &str, w: usize, p: &Palette) -> Line<'static> {
    let (l, off) = (&x.found.lines[n], x.off[n]);
    let bg = Style::new().bg(if on { p.cursor } else { p.panel });
    let (sign, color) = if new { ("+ ", p.green) } else { ("- ", p.red) };
    let head = if new { " ".repeat(digits + 8) } else { format!("  {} {:>digits$}  ", if off { "[ ]" } else { "[x]" }, l.line) };
    let text = if off { p.muted } else { p.fg };
    let mut v = vec![Span::styled(head, bg.fg(if new || off { p.muted } else { p.orange })), Span::styled(sign, bg.fg(if off { p.muted } else { color }))];
    let room = w.saturating_sub(digits + 10);
    let parts = shorten(pieces(&l.text, &changes(m, &l.text, with), new), room);
    let used: usize = parts.iter().map(|x| x.0.width()).sum();
    v.extend(parts.into_iter().map(|(s, hot)| {
        let st = if hot && !off { bg.fg(color).add_modifier(Modifier::BOLD) } else { bg.fg(text) };
        Span::styled(s, st)
    }));
    v.push(Span::styled(" ".repeat(room.saturating_sub(used)), bg));
    Line::from(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(q: &str, text: &str, with: &str) -> String {
        let (m, _) = search::matcher(q).unwrap();
        pieces(text.as_bytes(), &changes(&m, text.as_bytes(), with), true).into_iter().map(|x| x.0).collect()
    }

    #[test]
    fn replaces_as_asked() {
        assert_eq!(to("old", "Old, old и old", "new"), "new, new и new");
        assert_eq!(to("Old", "Old, old", "new"), "new, old");
        assert_eq!(to("цена", "цена 5 $", "$1 {} $0"), "$1 {} $0 5 $", "без скобок в запросе доллар — просто доллар");
        assert_eq!(to(r"(\w+)@(\w+)", "я vasya@mail", "${2}:$1"), "я mail:vasya");
        assert_eq!(to("x*", "abc", "-"), "abc", "пустые совпадения не трогаем");
        assert_eq!(to("f(x", "f(x)", "g(x"), "g(x)");
    }

    #[test]
    fn long_lines_show_the_change() {
        let t = format!("{}ИГЛА хвост", "а".repeat(200));
        let (m, _) = search::matcher("ИГЛА").unwrap();
        let v = shorten(pieces(t.as_bytes(), &changes(&m, t.as_bytes(), "нить"), true), 30);
        assert!(v[0].0.starts_with('…') && v[1].0 == "нить" && v.iter().map(|x| x.0.width()).sum::<usize>() <= 30, "{v:?}");
        assert_eq!(shorten(vec![("  a".into(), false), ("bbbb".into(), true)], 3).iter().map(|x| x.0.width()).sum::<usize>(), 3);
    }
}
