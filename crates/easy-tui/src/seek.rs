//! Поиск файлов по условиям (`g w`): сверху поля, под ними найденное.
use crate::app::{App, Modal, Msg, Yes};
use crate::edit::Edit;
use crate::markdown::fit;
use crate::preview::clean;
use crate::ui::{edit_line, popup, put, row, short_path, window, SPIN};
use chrono::{DateTime, Local};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::entry::human_size;
use easy_tui_core::keymap::{Action, Code, Key};
use easy_tui_core::query::{self, Age, Item, Order, Query, Size, What};
use easy_tui_core::{tr, trf, CancellationToken};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// Полей над списком; следующий номер — сам список.
const FIELDS: usize = 5;
const LABEL: u16 = 11;

pub struct Seek {
    pub name: Edit,
    q: Query,
    pub field: usize,
    base: PathBuf,
    items: Vec<Item>,
    sel: usize,
    marked: HashSet<PathBuf>,
    pub busy: bool,
    /// Показано ещё прежнее: новый поиск пока ничего не дал.
    old: bool,
    seen: Arc<AtomicUsize>,
    cancel: CancellationToken,
    gen: u64,
    form: Rect,
    body: Rect,
    top: usize,
}

impl Drop for Seek {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn next<T: Copy + PartialEq>(all: &[T], now: T, back: bool) -> T {
    let i = all.iter().position(|x| *x == now).unwrap_or(0);
    all[if back { i + all.len() - 1 } else { i + 1 } % all.len()]
}

impl Seek {
    fn in_list(&self) -> bool {
        self.field >= FIELDS
    }

    fn current(&self) -> Option<&Item> {
        self.items.get(self.sel).filter(|_| !self.old)
    }

    /// Отмеченное в том порядке, в каком оно на экране, или то, что под курсором.
    fn targets(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            return self.current().map(|i| i.path.clone()).into_iter().collect();
        }
        self.items.iter().filter(|i| self.marked.contains(&i.path)).map(|i| i.path.clone()).collect()
    }

    /// Сортирует; курсор остаётся на том же файле, если его уже двигали.
    fn sort(&mut self) {
        let at = self.items.get(self.sel).filter(|_| self.sel > 0).map(|i| i.path.clone());
        self.q.sort(&mut self.items);
        self.sel = at.and_then(|p| self.items.iter().position(|i| i.path == p)).unwrap_or(0);
    }

    /// `true` — искать заново.
    fn change(&mut self, back: bool) -> bool {
        match self.field {
            1 => self.q.what = next(What::ALL, self.q.what, back),
            2 => self.q.size = next(Size::ALL, self.q.size, back),
            3 => self.q.age = next(Age::ALL, self.q.age, back),
            4 => {
                self.q.order = next(Order::ALL, self.q.order, back);
                self.sel = 0;
                self.sort();
                return false;
            }
            _ => return false,
        }
        true
    }

    fn mark(&mut self) {
        let Some(p) = self.current().map(|i| i.path.clone()) else { return };
        if !self.marked.remove(&p) {
            self.marked.insert(p);
        }
    }
}

impl App {
    /// Прошлые условия остаются, имя выделено: его можно сразу печатать заново.
    pub fn open_seek(&mut self) {
        let q = self.last_query.clone();
        let mut w = Box::new(Seek {
            name: Edit::selected(&q.name, q.name.chars().count()),
            q,
            field: 0,
            base: self.cwd(),
            items: vec![],
            sel: 0,
            marked: HashSet::new(),
            busy: false,
            old: false,
            seen: Default::default(),
            cancel: CancellationToken::new(),
            gen: 0,
            form: Rect::default(),
            body: Rect::default(),
            top: 0,
        });
        self.seek(&mut w, Duration::ZERO);
        self.modal = Some(Modal::Seek(w));
    }

    /// Начинает поиск заново. Пауза нужна, чтобы не искать на каждую букву.
    pub fn seek(&mut self, w: &mut Seek, pause: Duration) {
        self.gen += 1;
        w.cancel.cancel();
        w.cancel = CancellationToken::new();
        w.gen = self.gen;
        w.seen = Default::default();
        w.q.name = w.name.get();
        w.marked.clear();
        self.last_query = w.q.clone();
        w.busy = !w.q.is_empty();
        w.old = true;
        if !w.busy {
            (w.old, w.sel) = (false, 0);
            w.items.clear();
            return;
        }
        let (gen, base, q, cancel, seen) = (w.gen, w.base.clone(), w.q.clone(), w.cancel.clone(), w.seen.clone());
        let hidden = self.panel().show_hidden;
        self.bg(move |tx| {
            std::thread::sleep(pause);
            if cancel.is_cancelled() {
                return;
            }
            query::run(&base, &q, hidden, &cancel, &seen, |v| {
                let _ = tx.send(Msg::Seek(gen, Some(v)));
            });
            if !cancel.is_cancelled() {
                let _ = tx.send(Msg::Seek(gen, None));
            }
        });
    }

    /// Очередная часть найденного; `None` — поиск закончен.
    pub fn on_seek(&mut self, gen: u64, v: Option<Vec<Item>>) {
        let Some(Modal::Seek(w)) = &mut self.modal else { return };
        if w.gen != gen {
            return;
        }
        if std::mem::take(&mut w.old) {
            w.items.clear();
            w.sel = 0;
        }
        match v {
            Some(v) => {
                w.items.extend(v);
                w.sort();
            }
            None => w.busy = false,
        }
    }

    /// `false` — окно закрыть.
    pub fn seek_key(&mut self, w: &mut Seek, raw: Key, k: Key) -> bool {
        let last = w.items.len().saturating_sub(1);
        match k.code {
            Code::Esc => return false,
            Code::Enter => {
                let Some(p) = w.current().map(|i| i.path.clone()) else { return true };
                self.jump(p);
                return false;
            }
            Code::Tab if w.in_list() => w.field = 0,
            Code::Tab => w.field = FIELDS,
            Code::PageDown => (w.field, w.sel) = (FIELDS, (w.sel + 10).min(last)),
            Code::PageUp => (w.field, w.sel) = (FIELDS, w.sel.saturating_sub(10)),
            Code::Down if w.in_list() => w.sel = (w.sel + 1).min(last),
            Code::Up if w.in_list() && w.sel > 0 => w.sel -= 1,
            Code::Down => w.field += 1,
            Code::Up => w.field = w.field.saturating_sub(1),
            _ if w.in_list() => return self.seek_act(w, k),
            _ if w.field == 0 => {
                if w.name.key(raw) {
                    self.seek(w, Duration::from_millis(200));
                }
            }
            Code::Left | Code::Right | Code::Char(' ' | 'h' | 'l') if w.change(matches!(k.code, Code::Left | Code::Char('h'))) => {
                self.seek(w, Duration::from_millis(200));
            }
            _ => {}
        }
        true
    }

    fn seek_act(&mut self, w: &mut Seek, k: Key) -> bool {
        match k.code {
            Code::Char(' ') => {
                w.mark();
                w.sel = (w.sel + 1).min(w.items.len().saturating_sub(1));
            }
            Code::Char('j') => w.sel = (w.sel + 1).min(w.items.len().saturating_sub(1)),
            Code::Char('k') => w.sel = w.sel.saturating_sub(1),
            Code::Home => w.sel = 0,
            Code::End => w.sel = w.items.len().saturating_sub(1),
            Code::Char('a') if k.ctrl && !w.old => {
                let all = w.marked.len() == w.items.len();
                w.marked = if all { HashSet::new() } else { w.items.iter().map(|i| i.path.clone()).collect() };
            }
            Code::Char(c @ ('c' | 'x')) if k.ctrl => {
                let v = w.targets();
                if !v.is_empty() {
                    self.take_to_clip(v, c == 'x');
                    return false;
                }
            }
            Code::Char(c @ ('d' | 'D')) if !k.ctrl && !k.alt => {
                let v = w.targets();
                if !v.is_empty() {
                    self.throw_away(v, if c == 'D' || k.shift { Action::Delete } else { Action::Trash }, true);
                    return false;
                }
            }
            _ => {}
        }
        true
    }

    pub fn seek_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Seek(mut w)) = self.modal.take_if(|m| matches!(m, Modal::Seek(_))) else { return };
        let last = w.items.len().saturating_sub(1);
        match k {
            MouseEventKind::ScrollUp => w.sel = w.sel.saturating_sub(3),
            MouseEventKind::ScrollDown => w.sel = (w.sel + 3).min(last),
            MouseEventKind::Down(MouseButton::Left) if w.form.contains(at) => {
                w.field = (at.y - w.form.y) as usize;
                // по стрелке слева — назад, по остальному — вперёд
                if w.field > 0 && at.x >= w.form.x + LABEL && w.change(at.x < w.form.x + LABEL + 2) {
                    self.seek(&mut w, Duration::from_millis(200));
                }
            }
            MouseEventKind::Down(MouseButton::Left) if w.body.contains(at) => {
                let i = w.top + (at.y - w.body.y) as usize;
                if i < w.items.len() {
                    let again = w.in_list() && w.sel == i;
                    (w.field, w.sel) = (FIELDS, i);
                    if at.x < w.body.x + 2 {
                        w.mark();
                    } else if let Some(p) = w.current().filter(|_| again).map(|i| i.path.clone()) {
                        // второй щелчок по той же строке открывает её
                        return self.jump(p);
                    }
                }
            }
            _ => {}
        }
        self.modal = Some(Modal::Seek(w));
    }
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, w: &mut Seek) {
    let p = &a.pal;
    let muted = Style::new().fg(p.muted);
    let width = area.width.saturating_sub(6).clamp(60, 120);
    let dir = short_path(&w.base.display().to_string(), (width.min(area.width) / 2) as usize);
    let sum = |v: &mut dyn Iterator<Item = &Item>| human_size(v.filter_map(|i| i.size).sum());
    let keys = match (w.in_list(), w.marked.is_empty()) {
        _ if w.q.is_empty() => tr!("↑↓ поле · ←→ выбрать · Esc", "↑↓ field · ←→ choose · Esc").to_string(),
        (false, _) => tr!("Tab к списку · Enter перейти · Esc", "Tab to the list · Enter to go there · Esc").into(),
        (true, true) => tr!("Space отметить · Enter перейти · Tab к полям", "Space to mark · Enter to go there · Tab to fields").into(),
        (true, false) => tr!("Ctrl+C копировать · Ctrl+X вырезать · d в корзину", "Ctrl+C copy · Ctrl+X cut · d trash").into(),
    };
    let found = match (w.busy, w.marked.len()) {
        _ if w.q.is_empty() => String::new(),
        (true, _) => trf!("найдено {} из {} {} · ", "found {} of {} {} · ", w.items.len(), w.seen.load(Relaxed), SPIN[a.anim % 8]),
        (_, 0) => trf!("найдено {}, {} · ", "found {}, {} · ", w.items.len(), sum(&mut w.items.iter())),
        (_, n) => trf!("отмечено {n}, {} · ", "marked {n}, {} · ", sum(&mut w.items.iter().filter(|i| w.marked.contains(&i.path)))),
    };
    let r = popup(f, area, width, area.height * 3 / 4, &trf!("Найти в: {dir}", "Find in: {dir}"), &format!("{found}{keys}"), p);
    w.form = Rect { height: FIELDS as u16, ..r }.intersection(r);
    edit_line(f, row(r, 0), &fit(tr!("Имя", "Name"), LABEL as usize), &w.name, w.field == 0, false, p);
    let (l, g) = if a.icons == crate::icons::Icons::Ascii { ("<", ">") } else { ("◂", "▸") };
    let fields = [
        (tr!("Вид", "Kind"), w.q.what.label()),
        (tr!("Размер", "Size"), w.q.size.label()),
        (tr!("Изменён", "Modified"), w.q.age.label()),
        (tr!("Сначала", "First"), w.q.order.label()),
    ];
    for (i, (name, value)) in fields.into_iter().enumerate() {
        let on = w.field == i + 1;
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        put(f, r, i + 1, Line::from(vec![
            Span::styled(fit(name, LABEL as usize), bg.fg(if on { p.yellow } else { p.muted })),
            Span::styled(format!("{l} "), bg.fg(p.orange)),
            Span::styled(value, bg.fg(p.fg).add_modifier(if on { Modifier::BOLD } else { Modifier::empty() })),
            Span::styled(format!(" {g}"), bg.fg(p.orange)),
        ]));
    }
    put(f, r, FIELDS, Line::styled("─".repeat(r.width as usize), Style::new().fg(p.border)));
    w.body = Rect { y: r.y + FIELDS as u16 + 1, height: r.height.saturating_sub(FIELDS as u16 + 1), ..r };
    let note = match w.items.len() {
        _ if w.q.is_empty() => tr!("Наберите часть имени (можно *.mov) или выберите вид, размер и дату.", "Type a part of the name (*.mov works too) or choose the kind, size and date."),
        0 if w.busy => tr!("ищу…", "searching…"),
        0 => tr!("ничего не нашлось", "nothing found"),
        _ => "",
    };
    if !note.is_empty() {
        return put(f, w.body, 0, Line::styled(note, muted));
    }
    let (h, all) = (w.body.height as usize, r.width as usize);
    w.top = window(w.sel, h, w.items.len());
    // имя, размер, дата и папка; в узком окне папка уходит первой
    let side = if all >= 76 { (all - 24) * 2 / 5 } else { 0 };
    let room = all.saturating_sub(2 + 8 + 12 + if side > 0 { side + 2 } else { 0 });
    for (y, i) in w.items.iter().enumerate().skip(w.top).take(h) {
        let on = y == w.sel;
        let mark = w.marked.contains(&i.path);
        let bg = Style::new().bg(if on && w.in_list() { p.cursor } else { p.panel });
        let name = clean(&i.path.file_name().unwrap_or_default().to_string_lossy());
        let size = i.size.map_or(tr!("папка", "folder").into(), human_size);
        let date = i.time.map_or(String::new(), |t| DateTime::<Local>::from(t).format("%Y-%m-%d").to_string());
        let mut v = vec![
            Span::styled(if on { ">" } else { " " }, bg.fg(p.orange)),
            Span::styled(if mark { "*" } else { " " }, bg.fg(p.orange)),
            Span::styled(fit(&name, room), bg.fg(if mark || on { p.yellow } else { p.fg })),
            Span::styled(format!("{}{size}", " ".repeat(8usize.saturating_sub(size.width()))), bg.fg(p.green)),
            Span::styled(format!("  {date:<10}"), bg.fg(p.muted)),
        ];
        if side > 0 {
            let d = i.path.parent().and_then(|d| d.strip_prefix(&w.base).ok()).map_or(String::new(), |d| d.display().to_string());
            v.push(Span::styled(format!("  {}", fit(&short_path(&d, side), side)), bg.fg(p.aqua)));
        }
        put(f, w.body, y - w.top, Line::from(v));
    }
    if w.items.len() >= query::MAX {
        put(f, w.body, h - 1, Line::styled(trf!("показаны первые {}, уточните условия", "showing the first {}, narrow the search", query::MAX), Style::new().fg(p.orange)));
    }
}

impl App {
    /// Удаление в корзину или навсегда; `ask` — спросить в любом случае.
    pub fn throw_away(&mut self, v: Vec<PathBuf>, a: Action, ask: bool) {
        let remote = v.iter().any(|p| easy_tui_core::storage::is_remote(p));
        if a == Action::Trash && !remote && !ask && !self.set.config.confirm_trash {
            self.pm().sel.clear();
            self.submit(easy_tui_core::tasks::Job::Trash(v));
            return;
        }
        let lines = v.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
        let (title, yes) = if remote {
            (trf!("Удалить из хранилища, объектов: {} (корзины здесь нет)", "Delete from storage, items: {} (there is no trash here)", v.len()), Yes::Delete(v))
        } else if a == Action::Delete {
            (trf!("Удалить навсегда, объектов: {}", "Delete permanently, items: {}", v.len()), Yes::Delete(v))
        } else {
            (trf!("В корзину, объектов: {}", "Move to trash, items: {}", v.len()), Yes::Trash(v))
        };
        self.modal = Some(Modal::Confirm { title, lines, yes });
    }
}
