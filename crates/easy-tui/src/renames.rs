//! Переименование по правилам (`R`): поля сверху, под ними «было → станет».
use crate::app::{App, Modal, Msg};
use crate::edit::Edit;
use crate::markdown::fit;
use crate::preview::clean;
use crate::ui::{edit_line, popup, put, row, SPIN};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::renamer::{self, Case, Item, Number, Rule, Taken, Trouble};
use easy_tui_core::undo::Step;
use easy_tui_core::{rename, tr, trf, CancellationToken};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

const FIELDS: usize = 6;
/// Сколько первых полей печатают.
const TEXTS: usize = 4;
const LABEL: u16 = 12;

pub struct Renames {
    pub gen: u64,
    pub edits: [Edit; TEXTS],
    number: Number,
    case: Case,
    pub field: usize,
    files: Vec<PathBuf>,
    items: Vec<Item>,
    taken: Taken,
    plan: Vec<(String, Option<Trouble>)>,
    pub busy: bool,
    top: usize,
    cancel: CancellationToken,
    form: Rect,
    body: Rect,
}

impl Drop for Renames {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Renames {
    fn rule(&self) -> Rule {
        let [find, with, before, after] = self.edits.each_ref().map(|e| e.get());
        Rule { find, with, before, after, number: self.number, case: self.case }
    }

    pub fn update(&mut self) {
        self.plan = self.rule().plan(&self.items, &self.taken);
    }

    fn changed(&self) -> usize {
        self.plan.iter().zip(&self.items).filter(|(n, i)| n.0 != i.name).count()
    }

    fn troubles(&self) -> usize {
        self.plan.iter().filter(|x| x.1.is_some()).count()
    }

    fn scroll(&mut self, d: isize) {
        let max = self.plan.len().saturating_sub(self.body.height as usize);
        self.top = self.top.saturating_add_signed(d).min(max);
    }

    fn change(&mut self, back: bool) {
        fn next<T: Copy + PartialEq>(all: &[T], now: T, back: bool) -> T {
            let i = all.iter().position(|x| *x == now).unwrap_or(0);
            all[if back { i + all.len() - 1 } else { i + 1 } % all.len()]
        }
        match self.field {
            4 => self.number = next(&[Number::No, Number::End, Number::Start], self.number, back),
            5 => self.case = next(&[Case::Keep, Case::Lower, Case::Upper, Case::First], self.case, back),
            _ => return,
        }
        self.update();
    }
}

impl App {
    pub fn open_renames(&mut self) {
        let files = self.panel().targets();
        if files.is_empty() {
            return;
        }
        self.gen += 1;
        let (gen, cancel) = (self.gen, CancellationToken::new());
        self.modal = Some(Modal::Renames(Box::new(Renames {
            gen,
            edits: Default::default(),
            number: Number::No,
            case: Case::Keep,
            field: 0,
            files: files.clone(),
            items: vec![],
            taken: Taken::new(),
            plan: vec![],
            busy: true,
            top: 0,
            cancel: cancel.clone(),
            form: Rect::default(),
            body: Rect::default(),
        })));
        self.bg(move |tx| {
            let r = renamer::load(&files, &cancel);
            if !cancel.is_cancelled() {
                let _ = tx.send(Msg::Renames(gen, r));
            }
        });
    }

    pub fn on_renames(&mut self, gen: u64, r: Option<(Vec<Item>, Taken)>) {
        let Some(Modal::Renames(w)) = &mut self.modal else { return };
        if w.gen != gen {
            return;
        }
        w.busy = false;
        match r {
            Some((items, taken)) => {
                (w.items, w.taken) = (items, taken);
                w.update();
            }
            None => {
                self.modal = None;
                self.err(tr!("среди имён есть не в UTF-8: переименуйте такие файлы в терминале", "some names are not UTF-8: rename those files in a terminal"));
            }
        }
    }

    /// `false` — окно закрыть.
    pub fn renames_key(&mut self, w: &mut Renames, raw: Key, k: Key) -> bool {
        match k.code {
            Code::Esc => return false,
            Code::Enter => return !self.rename_now(w),
            Code::Up => w.field = (w.field + FIELDS - 1) % FIELDS,
            Code::Tab if k.shift => w.field = (w.field + FIELDS - 1) % FIELDS,
            Code::Down | Code::Tab => w.field = (w.field + 1) % FIELDS,
            Code::PageDown => w.scroll(w.body.height as isize),
            Code::PageUp => w.scroll(-(w.body.height as isize)),
            _ if w.field < TEXTS => {
                w.edits[w.field].key(raw);
                w.update();
            }
            Code::Left | Code::Right | Code::Char(' ' | 'h' | 'l') => w.change(matches!(k.code, Code::Left | Code::Char('h'))),
            _ => {}
        }
        true
    }

    /// `true` — переименование началось.
    fn rename_now(&mut self, w: &mut Renames) -> bool {
        if w.busy {
            return false;
        }
        if let Some(i) = w.plan.iter().position(|x| x.1.is_some()) {
            // показываем первое, что мешает
            w.top = i;
            w.scroll(0);
            return false;
        }
        if w.changed() == 0 {
            return false;
        }
        let pairs = w.files.iter().zip(&w.plan).zip(&w.items).filter(|((_, n), i)| n.0 != i.name).map(|((f, n), _)| (f.clone(), n.0.clone()));
        let (files, names): (Vec<PathBuf>, Vec<String>) = pairs.unzip();
        self.pm().sel.clear();
        self.say(trf!("переименовано файлов: {}. Вернуть — u", "files renamed: {}. Press u to undo", files.len()));
        self.bg(move |tx| {
            let r = rename::bulk_rename(&files, &names).map_err(|e| format!("{e:#}"));
            let now: Vec<PathBuf> = files.iter().zip(&names).map(|(f, n)| f.with_file_name(n)).collect();
            let first = now.first().cloned();
            if r.is_ok() {
                let _ = tx.send(Msg::Undoable(Step::Renamed(now.into_iter().zip(files).collect())));
            }
            let _ = tx.send(Msg::Did(r.map(|_| first)));
        });
        true
    }

    pub fn renames_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Renames(w)) = &mut self.modal else { return };
        match k {
            MouseEventKind::ScrollUp => w.scroll(-3),
            MouseEventKind::ScrollDown => w.scroll(3),
            MouseEventKind::Down(MouseButton::Left) if w.form.contains(at) => {
                w.field = (at.y - w.form.y) as usize;
                if at.x >= w.form.x + LABEL {
                    w.change(at.x < w.form.x + LABEL + 2);
                }
            }
            _ => {}
        }
    }
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, w: &mut Renames) {
    let p = &a.pal;
    let muted = Style::new().fg(p.muted);
    let width = area.width.saturating_sub(6).clamp(60, 110);
    let height = (w.files.len() as u16).saturating_add(FIELDS as u16 + 5).clamp(14, (area.height * 4 / 5).max(14));
    let (bad, n) = (w.troubles(), w.changed());
    let bottom = match (w.busy, bad, n) {
        (true, ..) => SPIN[a.anim % 8].to_string(),
        (_, 0, 0) => tr!("↑↓ поле · ←→ выбрать · Esc", "↑↓ field · ←→ choose · Esc").into(),
        (_, 0, _) => trf!("изменится {n} · Enter переименовать · Esc", "{n} will change · Enter to rename · Esc"),
        _ => trf!("так нельзя: {bad} · Esc", "not possible: {bad} · Esc"),
    };
    let r = popup(f, area, width, height, &trf!("Переименовать, файлов: {}", "Rename files: {}", w.files.len()), &bottom, p);
    w.form = Rect { height: FIELDS as u16, ..r }.intersection(r);
    let labels = [tr!("Найти", "Find"), tr!("Заменить", "Replace"), tr!("В начало", "At start"), tr!("В конец", "At end"), tr!("Номер", "Number"), tr!("Буквы", "Letters")];
    for (i, label) in labels.iter().enumerate().take(TEXTS) {
        edit_line(f, row(r, i as u16), &fit(label, LABEL as usize), &w.edits[i], w.field == i, false, p);
        // что будет, если в поле ничего не написать
        let hint = match i {
            0 if w.edits[1].text.is_empty() => tr!("часть имени", "a part of the name"),
            0 => tr!("пусто: заменится всё имя", "empty: the whole name is replaced"),
            _ => "",
        };
        if w.edits[i].text.is_empty() && !hint.is_empty() {
            let x = r.x + LABEL + 2;
            let at = Rect { x, width: r.right().saturating_sub(x), ..row(r, i as u16) };
            f.render_widget(Line::styled(hint, Style::new().fg(p.border)), at);
        }
    }
    let number = match w.number {
        Number::No => tr!("нет", "none"),
        Number::End => tr!("в конце: имя 01", "at the end: name 01"),
        Number::Start => tr!("в начале: 01 имя", "at the start: 01 name"),
    };
    let case = match w.case {
        Case::Keep => tr!("как есть", "as they are"),
        Case::Lower => tr!("все строчные", "all lowercase"),
        Case::Upper => tr!("ВСЕ ПРОПИСНЫЕ", "ALL CAPITALS"),
        Case::First => tr!("Первая прописная", "First letter capital"),
    };
    let (l, g) = if a.icons == crate::icons::Icons::Ascii { ("<", ">") } else { ("◂", "▸") };
    for (i, value) in [(4, number), (5, case)] {
        let on = w.field == i;
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        put(f, r, i, Line::from(vec![
            Span::styled(fit(labels[i], LABEL as usize), bg.fg(if on { p.yellow } else { p.muted })),
            Span::styled(format!("{l} "), bg.fg(p.orange)),
            Span::styled(value, bg.fg(p.fg).add_modifier(if on { Modifier::BOLD } else { Modifier::empty() })),
            Span::styled(format!(" {g}"), bg.fg(p.orange)),
        ]));
    }
    let hint = tr!("В полях можно: {дата} {год} {папка} {имя} {№}", "Fields can contain: {date} {year} {folder} {name} {n}");
    put(f, r, FIELDS, Line::styled(fit(hint, r.width as usize), Style::new().fg(p.border)));
    w.body = Rect { y: r.y + FIELDS as u16 + 1, height: r.height.saturating_sub(FIELDS as u16 + 1), ..r };
    w.scroll(0);
    if w.busy {
        return put(f, w.body, 0, Line::styled(tr!("читаю имена и даты…", "reading names and dates…"), muted));
    }
    let arrow = if a.icons == crate::icons::Icons::Ascii { " -> " } else { " → " };
    let all = r.width as usize;
    let left = w.items.iter().map(|i| clean(&i.name).width()).max().unwrap_or(0).min(all.saturating_sub(arrow.width()) / 2);
    for (y, ((name, bad), i)) in w.plan.iter().zip(&w.items).skip(w.top).take(w.body.height as usize).enumerate() {
        let why = match bad {
            None => "",
            Some(Trouble::Bad) => tr!("  такое имя нельзя", "  not a valid name"),
            Some(Trouble::Twice) => tr!("  повторяется", "  used twice"),
            Some(Trouble::Taken) => tr!("  уже есть такой файл", "  this file already exists"),
        };
        let st = if bad.is_some() { Style::new().fg(p.red) } else if *name == i.name { muted } else { Style::new().fg(p.green) };
        let room = all.saturating_sub(left + arrow.width() + why.width());
        let name = clean(name);
        put(f, w.body, y, Line::from(vec![
            Span::styled(fit(&clean(&i.name), left), Style::new().fg(p.fg)),
            Span::styled(arrow, muted),
            Span::styled(fit(&name, name.width().min(room)), st),
            Span::styled(why, Style::new().fg(p.red)),
        ]));
    }
}
