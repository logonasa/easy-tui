//! Сравнение двух файлов или файла с последним коммитом git (`i f`).
use crate::app::{App, Modal, Msg};
use crate::markdown::fit;
use crate::preview::{clean, decode, looks_binary};
use crate::theme::Palette;
use crate::ui::{popup, put, row, short_path, SPIN};
use crossterm::event::MouseEventKind;
use easy_tui_core::entry::human_size;
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::{arcfs, git, tr, trf, CancellationToken};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

const LIMIT: u64 = 10 << 20;
/// Сколько одинаковых строк видно вокруг отличия.
const AROUND: usize = 3;

type Side = Option<(u32, String)>;

pub struct Row {
    left: Side,
    right: Side,
    same: bool,
}

/// Строка окна.
#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    /// Пропущено одинаковых строк.
    Gap(usize),
    Both(usize),
    Left(usize),
    Right(usize),
}

pub struct Outcome {
    names: [String; 2],
    rows: Vec<Row>,
    note: Option<String>,
}

pub struct Diff {
    pub gen: u64,
    pub busy: bool,
    error: Option<String>,
    out: Outcome,
    /// Показывать файл целиком.
    all: bool,
    /// Рядом или друг под другом; `None` — по ширине окна.
    split: Option<bool>,
    view: Vec<View>,
    /// Для какого вида собран `view`.
    built: Option<(bool, bool)>,
    top: usize,
    left: usize,
    height: usize,
    cancel: CancellationToken,
}

impl Drop for Diff {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn compare(a: &str, b: &str) -> Vec<Row> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let deadline = Some(Instant::now() + Duration::from_secs(5));
    let side = |v: &[&str], i: usize| Some((i as u32 + 1, v[i].to_string()));
    let mut rows = Vec::new();
    for op in capture_diff_slices_deadline(Algorithm::Patience, &a, &b, deadline) {
        let (l, r) = (op.old_range(), op.new_range());
        let same = matches!(op, DiffOp::Equal { .. });
        for i in 0..l.len().max(r.len()) {
            rows.push(Row { left: l.clone().nth(i).and_then(|i| side(&a, i)), right: r.clone().nth(i).and_then(|i| side(&b, i)), same });
        }
    }
    rows
}

fn arrange(rows: &[Row], all: bool, split: bool) -> Vec<View> {
    let mut v = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let n = rows[i..].iter().take_while(|r| r.same == rows[i].same).count();
        let end = i + n;
        if rows[i].same {
            let head = if i == 0 { 0 } else { AROUND };
            let tail = if end == rows.len() { 0 } else { AROUND };
            // прятать одну-две строки незачем
            if all || n <= head + tail + 2 {
                v.extend((i..end).map(View::Both));
            } else {
                v.extend((i..i + head).map(View::Both));
                v.push(View::Gap(n - head - tail));
                v.extend((end - tail..end).map(View::Both));
            }
        } else if split {
            v.extend((i..end).map(View::Both));
        } else {
            v.extend((i..end).filter(|k| rows[*k].left.is_some()).map(View::Left));
            v.extend((i..end).filter(|k| rows[*k].right.is_some()).map(View::Right));
        }
        i = end;
    }
    v
}

/// Отличающаяся середина похожих строк, в символах.
fn middle(a: &str, b: &str) -> Option<[(usize, usize); 2]> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let min = a.len().min(b.len());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a.iter().rev().zip(b.iter().rev()).take(min - head).take_while(|(x, y)| x == y).count();
    // совсем разные строки выделять по буквам бессмысленно
    ((head + tail) * 3 > a.len().max(b.len())).then_some([(head, a.len() - tail), (head, b.len() - tail)])
}

fn read(p: &Path, cancel: &CancellationToken) -> Result<Vec<u8>, String> {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let inside = arcfs::is_inside(p);
    let size = arcfs::stat(p).filter(|_| inside).map(|s| s.size).or_else(|| p.metadata().ok().map(|m| m.len())).unwrap_or(0);
    if size > LIMIT {
        return Err(trf!("«{name}» слишком большой для сравнения: {}, предел {}", "“{name}” is too large to compare: {}, the limit is {}", human_size(size), human_size(LIMIT)));
    }
    let real = if inside { arcfs::fetch(p, cancel).map_err(|e| format!("{e:#}"))? } else { p.to_path_buf() };
    if !real.is_file() {
        return Err(trf!("«{name}» — не обычный файл", "“{name}” is not a regular file"));
    }
    std::fs::read(&real).map_err(|e| format!("{name}: {e}"))
}

pub fn outcome(names: [String; 2], a: Vec<u8>, b: Vec<u8>) -> Outcome {
    if a == b {
        return Outcome { names, rows: vec![], note: Some(tr!("файлы одинаковые", "the files are identical").into()) };
    }
    if looks_binary(&a) || looks_binary(&b) {
        let note = trf!("двоичные файлы различаются: {} и {}", "binary files differ: {} and {}", human_size(a.len() as u64), human_size(b.len() as u64));
        return Outcome { names, rows: vec![], note: Some(note) };
    }
    let rows = compare(&decode(&a).0, &decode(&b).0);
    let note = rows.iter().all(|r| r.same).then(|| tr!("текст одинаковый, отличаются только концы строк или кодировка", "the text is the same, only line endings or encoding differ").into());
    Outcome { names, rows, note }
}

/// Сколько строк добавлено и убрано.
pub fn delta(a: &[u8], b: &[u8]) -> (usize, usize) {
    if looks_binary(a) || looks_binary(b) {
        return (0, 0);
    }
    let rows = compare(&decode(a).0, &decode(b).0);
    let n = |f: fn(&Row) -> bool| rows.iter().filter(|r| !r.same && f(r)).count();
    (n(|r| r.right.is_some()), n(|r| r.left.is_some()))
}

impl Diff {
    /// Пустое сравнение для показа внутри другого окна.
    pub fn pane() -> Diff {
        Diff::pane_of(Outcome { names: Default::default(), rows: vec![], note: None })
    }

    pub fn pane_of(out: Outcome) -> Diff {
        Diff { gen: 0, busy: false, error: None, out, all: false, split: Some(false), view: vec![], built: None, top: 0, left: 0, height: 1, cancel: CancellationToken::new() }
    }

    pub fn draw_pane(&mut self, f: &mut Frame, r: Rect, p: &Palette) {
        self.build(false);
        match &self.out.note {
            Some(n) => put(f, r, 0, Line::styled(n.clone(), Style::new().fg(p.yellow))),
            None => self.body(f, r, false, p),
        }
    }

    fn body(&mut self, f: &mut Frame, r: Rect, split: bool, p: &Palette) {
        self.height = r.height as usize;
        self.moved(0);
        let last = self.out.rows.iter().rev().flat_map(|r| [&r.left, &r.right]).flatten().map(|s| s.0).take(2).max().unwrap_or(1);
        let paint = Paint { p, digits: last.to_string().len().max(3), left: self.left };
        for (i, v) in self.view.iter().skip(self.top).take(self.height).enumerate() {
            put(f, r, i, paint.line(&self.out.rows, *v, split, r.width as usize));
        }
    }

    pub fn scroll_key(&mut self, k: Key) {
        let page = self.height.saturating_sub(2).max(1) as isize;
        match k.code {
            Code::PageUp | Code::Char('K') => self.moved(-page),
            Code::PageDown | Code::Char(' ' | 'J') => self.moved(page),
            Code::Left => self.left = self.left.saturating_sub(8),
            Code::Right => self.left += 8,
            Code::Char('n') => self.hop(false),
            Code::Char('N' | 'p') => self.hop(true),
            Code::Char('a') => (self.all, self.top) = (!self.all, 0),
            _ => {}
        }
    }

    pub fn moved(&mut self, d: isize) {
        let max = self.view.len().saturating_sub(self.height);
        self.top = self.top.saturating_add_signed(d).min(max);
    }

    fn changed(&self, i: usize) -> bool {
        match self.view.get(i) {
            Some(View::Both(r)) => !self.out.rows[*r].same,
            Some(View::Gap(_)) | None => false,
            _ => true,
        }
    }

    /// К следующему или предыдущему отличию.
    fn hop(&mut self, back: bool) {
        let starts: Vec<usize> = (0..self.view.len()).filter(|i| self.changed(*i) && (*i == 0 || !self.changed(i - 1))).collect();
        // отличие показывается не у самого края, поэтому сравниваем с тем же отступом
        let now = self.top + if self.top == 0 { 0 } else { AROUND };
        let to = if back { starts.iter().rev().find(|s| **s < now) } else { starts.iter().find(|s| **s > now) };
        if let Some(s) = to {
            self.top = 0;
            self.moved(s.saturating_sub(AROUND) as isize);
        }
    }

    fn build(&mut self, split: bool) {
        if self.built != Some((self.all, split)) {
            self.view = arrange(&self.out.rows, self.all, split);
            self.built = Some((self.all, split));
        }
    }
}

impl App {
    /// Что сравнивать: два отмеченных файла; по одному в двух панелях; файл с git; одноимённый в другой панели.
    pub fn open_diff(&mut self) {
        let marked = |i: usize| -> Vec<PathBuf> {
            let p = &self.panels[i];
            if p.sel.is_empty() { vec![] } else { p.targets() }
        };
        let is_dir = |p: &PathBuf| self.panels.iter().flat_map(|x| &x.entries).any(|e| e.path == *p && e.is_dir);
        let own = self.panel().targets();
        let others = || (0..self.panels.len()).filter(|i| *i != self.active);
        let hint = tr!("отметьте два файла (Space) или по одному в двух панелях", "mark two files (Space), or one in each of two panels");
        let one_there = others().map(marked).find(|v| v.len() == 1).map(|v| v[0].clone());
        let (a, b, only) = match own.as_slice() {
            [a, b] => (a.clone(), Some(b.clone()), true),
            [a] => match one_there.filter(|_| !self.panel().sel.is_empty()) {
                Some(b) => (a.clone(), Some(b), true),
                None => {
                    let name = a.file_name();
                    let twin = others().flat_map(|i| &self.panels[i].entries).find(|e| !e.is_dir && e.path != *a && e.path.file_name() == name);
                    (a.clone(), twin.map(|e| e.path.clone()), false)
                }
            },
            _ => return self.err(hint),
        };
        if is_dir(&a) || b.as_ref().is_some_and(is_dir) {
            return self.err(tr!("это папка; папки сравнивает синхронизация (i s)", "this is a folder; use sync (i s) to compare folders"));
        }
        self.gen += 1;
        let (gen, cancel) = (self.gen, CancellationToken::new());
        self.modal = Some(Modal::Diff(Box::new(Diff {
            gen,
            busy: true,
            error: None,
            out: Outcome { names: Default::default(), rows: vec![], note: None },
            all: false,
            split: None,
            view: vec![],
            built: None,
            top: 0,
            left: 0,
            height: 1,
            cancel: cancel.clone(),
        })));
        let bin = self.git.clone().filter(|_| !only && !arcfs::is_inside(&a));
        self.bg(move |tx| {
            let full = |p: &Path| p.display().to_string();
            let work = || -> Result<Outcome, String> {
                let old = bin.and_then(|g| git::committed(&g, &a, LIMIT, &cancel));
                let tracked = old.is_some();
                if let Some(old) = old {
                    let new = read(&a, &cancel)?;
                    let o = outcome([tr!("последний коммит", "last commit").into(), full(&a)], old, new);
                    if o.note.is_none() || b.is_none() {
                        let note = o.note.map(|_| tr!("с последнего коммита ничего не изменилось", "nothing has changed since the last commit").into());
                        return Ok(Outcome { note, ..o });
                    }
                }
                let Some(b) = b else {
                    return Err(if tracked { String::new() } else { trf!("сравнить не с чем: {hint}", "nothing to compare with: {hint}") });
                };
                Ok(outcome([full(&a), full(&b)], read(&a, &cancel)?, read(&b, &cancel)?))
            };
            let _ = tx.send(Msg::Diff(gen, work()));
        });
    }

    pub fn on_diff(&mut self, gen: u64, r: Result<Outcome, String>) {
        if let Some(Modal::Diff(d)) = self.modal.as_mut() {
            if d.gen == gen {
                d.busy = false;
                match r {
                    Ok(o) => d.out = o,
                    Err(e) => d.error = Some(e),
                }
                d.built = None;
            }
        }
    }

    /// `false` — окно закрыть.
    pub fn diff_key(&mut self, d: &mut Diff, k: Key) -> bool {
        let page = d.height.saturating_sub(2).max(1) as isize;
        match k.code {
            Code::Esc | Code::Char('q') => return false,
            Code::Up | Code::Char('k') => d.moved(-1),
            Code::Down | Code::Char('j') => d.moved(1),
            Code::PageUp => d.moved(-page),
            Code::PageDown | Code::Char(' ') => d.moved(page),
            Code::Home | Code::Char('g') => d.top = 0,
            Code::End | Code::Char('G') => d.moved(isize::MAX / 2),
            Code::Left => d.left = d.left.saturating_sub(8),
            Code::Right => d.left += 8,
            Code::Char('n') => d.hop(false),
            Code::Char('N' | 'p') => d.hop(true),
            Code::Char('a') => {
                d.all = !d.all;
                d.top = 0;
            }
            Code::Tab => {
                d.split = Some(!d.built.is_some_and(|b| b.1));
                d.top = 0;
            }
            _ => {}
        }
        true
    }

    pub fn diff_mouse(&mut self, k: MouseEventKind) {
        if let Some(Modal::Diff(d)) = &mut self.modal {
            match k {
                MouseEventKind::ScrollUp => d.moved(-3),
                MouseEventKind::ScrollDown => d.moved(3),
                _ => {}
            }
        }
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) => {
            let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
            Color::Rgb(m(r, x), m(g, y), m(b, z))
        }
        _ => a,
    }
}

struct Paint<'a> {
    p: &'a Palette,
    digits: usize,
    left: usize,
}

impl Paint<'_> {
    /// Одна сторона: номер, знак и текст, ровно `w` столбцов.
    fn side(&self, s: &Side, color: Option<Color>, sign: &str, mark: Option<(usize, usize)>, w: usize) -> Vec<Span<'static>> {
        let p = self.p;
        let Some((n, text)) = s else {
            return vec![Span::styled(" ".repeat(w), Style::new().bg(p.bg))];
        };
        let bg = color.map_or(p.panel, |c| mix(p.panel, c, 0.16));
        let strong = color.map_or(p.panel, |c| mix(p.panel, c, 0.42));
        let mut v = vec![
            Span::styled(format!("{n:>d$} ", d = self.digits), Style::new().fg(p.border).bg(bg)),
            Span::styled(format!("{sign} "), Style::new().fg(color.unwrap_or(p.muted)).bg(bg)),
        ];
        let mut room = w.saturating_sub(self.digits + 3);
        let mut skip = self.left;
        let (a, b) = mark.unwrap_or((0, 0));
        let mut chars = text.chars();
        for (len, st) in [(a, bg), (b - a, strong), (usize::MAX, bg)] {
            let part = clean(&chars.by_ref().take(len).collect::<String>());
            // прокрутка вбок отрезает начало строки
            let cut: String = part.chars().skip(skip).collect();
            skip = skip.saturating_sub(part.chars().count());
            let cut = if cut.width() > room { fit(&cut, room) } else { cut };
            room -= cut.width().min(room);
            v.push(Span::styled(cut, Style::new().fg(p.fg).bg(st)));
        }
        v.push(Span::styled(" ".repeat(room), Style::new().bg(bg)));
        v
    }

    fn line(&self, rows: &[Row], v: View, split: bool, w: usize) -> Line<'static> {
        let p = self.p;
        let marks = |r: &Row| match (&r.left, &r.right) {
            (Some(a), Some(b)) if !r.same => middle(&a.1, &b.1),
            _ => None,
        };
        Line::from(match v {
            View::Gap(n) => {
                let s = trf!("── одинаковых строк: {n} ", "── identical lines: {n} ");
                vec![Span::styled(format!("{s}{}", "─".repeat(w.saturating_sub(s.width()))), Style::new().fg(p.border))]
            }
            View::Both(i) if split => {
                let (r, half) = (&rows[i], w.saturating_sub(1) / 2);
                let m = marks(r);
                let c = |c| (!r.same).then_some(c);
                let mut v = self.side(&r.left, c(p.red), if r.same { " " } else { "-" }, m.map(|m| m[0]), half);
                v.push(Span::styled("│", Style::new().fg(p.border)));
                v.extend(self.side(&r.right, c(p.green), if r.same { " " } else { "+" }, m.map(|m| m[1]), w - 1 - half));
                v
            }
            View::Both(i) => self.side(&rows[i].right, None, " ", None, w),
            View::Left(i) => self.side(&rows[i].left, Some(p.red), "-", marks(&rows[i]).map(|m| m[0]), w),
            View::Right(i) => self.side(&rows[i].right, Some(p.green), "+", marks(&rows[i]).map(|m| m[1]), w),
        })
    }
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, d: &mut Diff) {
    let p = &a.pal;
    let keys = tr!("n / N — отличия, a — файл целиком, Tab — вид, ←→ — вбок, Esc — закрыть", "n / N for changes, a whole file, Tab layout, ←→ sideways, Esc to close");
    let r = popup(f, area, area.width, area.height, tr!("Сравнение", "Compare"), keys, p);
    let split = d.split.unwrap_or(r.width >= 110);
    d.build(split);
    let w = r.width as usize;
    if d.busy {
        return put(f, r, 0, Line::styled(trf!("сравниваю… {}", "comparing… {}", SPIN[a.anim % 8]), Style::new().fg(p.muted)));
    }
    if let Some(e) = &d.error {
        return put(f, r, 0, Line::styled(fit(&clean(e), w), Style::new().fg(p.red)));
    }
    let name = |i: usize, w: usize| short_path(&d.out.names[i], w);
    if split {
        let half = w.saturating_sub(1) / 2;
        put(f, r, 0, Line::from(vec![
            Span::styled(fit(&format!("- {}", name(0, half.saturating_sub(3))), half + 1), Style::new().fg(p.red)),
            Span::styled(format!("+ {}", name(1, half.saturating_sub(3))), Style::new().fg(p.green)),
        ]));
    } else {
        put(f, r, 0, Line::from(vec![
            Span::styled(format!("- {}", name(0, w / 2 - 4)), Style::new().fg(p.red)),
            Span::styled(format!("  + {}", name(1, w / 2 - 4)), Style::new().fg(p.green)),
        ]));
    }
    let (del, add) = d.out.rows.iter().filter(|r| !r.same).fold((0, 0), |(x, y), r| (x + r.left.is_some() as usize, y + r.right.is_some() as usize));
    let head = match &d.out.note {
        Some(n) => Line::styled(n.clone(), Style::new().fg(p.yellow)),
        None => Line::from(vec![
            Span::styled(trf!("убрано строк: {del}", "lines removed: {del}"), Style::new().fg(p.red)),
            Span::styled(trf!("  добавлено: {add}", "  added: {add}"), Style::new().fg(p.green)),
        ]),
    };
    f.render_widget(head, row(r, 1));
    let body = Rect { y: r.y + 2, height: r.height.saturating_sub(2), ..r };
    d.body(f, body, split, p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_arranges_changes() {
        let a: String = (1..=30).map(|i| format!("строка {i}\n")).collect();
        let b = a.replace("строка 15\n", "строка пятнадцать\nещё\n").replace("строка 30\n", "");
        let rows = compare(&a, &b);
        let v = arrange(&rows, false, false);
        assert_eq!(v[0], View::Gap(11));
        assert_eq!(v.iter().filter(|x| matches!(x, View::Left(_))).count(), 2);
        assert_eq!(v.iter().filter(|x| matches!(x, View::Right(_))).count(), 2);
        assert!(arrange(&rows, true, true).len() == rows.len() && arrange(&rows, true, true).iter().all(|x| matches!(x, View::Both(_))));
        assert!(arrange(&compare("x\n", "x\n"), false, true) == [View::Both(0)] && compare("", "").is_empty());
    }

    #[test]
    fn marks_the_middle() {
        assert_eq!(middle("port = 80;", "port = 8080;"), Some([(9, 9), (9, 11)]));
        assert_eq!(middle("aaaa", "bbbb"), None);
        assert_eq!(middle("aa", "aaa"), Some([(2, 2), (2, 3)]));
    }

    #[test]
    fn kinds_of_outcome() {
        let o = |a: &[u8], b: &[u8]| outcome(Default::default(), a.to_vec(), b.to_vec());
        assert!(o(b"a", b"a").note.is_some() && o(b"a\0", b"b\0").rows.is_empty());
        assert!(o(b"a\r\nb\r\n", b"a\nb\n").note.is_some());
        assert!(o(b"a\n", b"b\n").note.is_none());
    }
}
