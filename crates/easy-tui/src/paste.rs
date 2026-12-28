//! Вставка файлов и окно, где решают, что делать с совпавшими именами.
use crate::app::{App, Msg};
use crate::markdown::fit;
use crate::preview::clean;
use crate::sysclip;
use crate::theme::Palette;
use crate::tools::{Tool, What};
use crate::ui::{popup, put, window};
use easy_tui_core::clash::{self, Choice, Clash, Same};
use easy_tui_core::entry::human_size;
use easy_tui_core::fsops::Conflict;
use easy_tui_core::tasks::Job;
use easy_tui_core::{tr, trf, CancellationToken};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::cmp::Ordering;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

/// Откуда взяты файлы: вырезанное убирается из буфера, только когда вставка началась.
#[derive(Clone, Copy)]
pub enum Source {
    /// Свой буфер, его номер.
    Own(u64),
    System,
}

pub struct Pending {
    pub items: Vec<PathBuf>,
    pub dest: PathBuf,
    pub cut: bool,
    pub source: Source,
    pub rows: Vec<Clash>,
}

/// Ширина столбца с решением.
const CHOICE: usize = 18;

fn choice(c: Choice) -> &'static str {
    match c {
        Choice::Replace => tr!("заменить", "replace"),
        Choice::Skip => tr!("пропустить", "skip"),
        Choice::Both => tr!("оставить оба", "keep both"),
    }
}

fn compare(c: &Clash) -> String {
    let kind = |d: bool| if d { tr!("папка", "folder") } else { tr!("файл", "file") };
    if c.mixed() {
        return format!("{} → {}", kind(c.new.is_dir), kind(c.old.is_dir));
    }
    let age = match (c.same, c.newer()) {
        (Same::Exact, _) => return tr!("одинаковые", "identical").into(),
        (Same::Likely, _) => return tr!("похоже, одинаковые", "probably identical").into(),
        (_, Some(Ordering::Greater)) => tr!(" новее", " newer"),
        (_, Some(Ordering::Less)) => tr!(" старее", " older"),
        _ => "",
    };
    format!("{}{age} → {}", human_size(c.new.size), human_size(c.old.size))
}

impl Pending {
    /// Решение текущей строки — всем остальным.
    pub fn same_for_all(&mut self, i: usize) {
        if let Some(c) = self.rows.get(i).map(|r| r.choice) {
            self.rows.iter_mut().for_each(|r| r.set(c));
        }
    }

    fn title(&self) -> String {
        let n = self.rows.len();
        // внутри папок файлов может быть больше, чем вставляют
        if self.rows.iter().all(|r| r.rel.components().count() == 1) {
            return trf!("Совпали имена: {n} из {}", "Same names: {n} of {}", self.items.len());
        }
        trf!("Совпали имена: {n}", "Same names: {n}")
    }
}

impl App {
    /// `policy` — `Rename` вставляет без вопросов, добавляя `_1`.
    pub fn start_paste(&mut self, p: Pending, policy: Conflict) {
        if let Some(c) = self.checking.take() {
            c.cancel();
        }
        if policy == Conflict::Rename {
            return self.finish_paste(p, policy);
        }
        let cancel = CancellationToken::new();
        self.checking = Some(cancel.clone());
        self.say(tr!("сверяю имена…", "checking names…"));
        self.bg(move |tx| {
            let r = clash::find(&p.items, &p.dest, p.cut, &cancel).map_err(|e| format!("{e:#}"));
            if !cancel.is_cancelled() {
                let _ = tx.send(Msg::Clashes(p, r));
            }
        });
    }

    pub fn on_clashes(&mut self, mut p: Pending, r: Result<Vec<Clash>, String>) {
        self.checking = None;
        self.status = None;
        p.rows = match r {
            Ok(v) => v,
            Err(e) => return self.err(e),
        };
        if p.rows.is_empty() {
            return self.finish_paste(p, Conflict::Overwrite);
        }
        if self.modal.is_some() || self.editor.is_some() {
            return self.err(tr!("совпали имена: закройте окно и вставьте ещё раз", "some names are taken: close the window and paste again"));
        }
        self.open_tool(p.dest.clone(), false, What::Clash(p));
    }

    pub fn finish_paste(&mut self, p: Pending, policy: Conflict) {
        if p.cut {
            match p.source {
                Source::Own(gen) => {
                    self.clip.take_if(|c| c.gen == gen);
                }
                Source::System => self.bg(|_| sysclip::clear()),
            }
        }
        let plan = (policy == Conflict::Overwrite).then(|| p.rows.iter().map(|r| (r.at.clone(), r.choice)).collect());
        self.submit(Job::Paste { items: p.items, dest: p.dest, cut: p.cut, policy, plan });
    }
}

pub fn draw(f: &mut Frame, area: Rect, t: &mut Tool, p: &Palette) {
    let What::Clash(x) = &t.what else { return };
    let h = (x.rows.len() as u16 + 5).min((area.height * 3 / 4).max(6));
    let keys = tr!("Space — сменить, a — всем так же, Enter — готово", "Space to change, a same for all, Enter when done");
    let r = popup(f, area, 84, h, &x.title(), keys, p);
    let w = r.width as usize;
    let rows: Vec<String> = x.rows.iter().map(compare).collect();
    // в узком окне остаются имя и решение
    let longest = rows.iter().map(|s| s.width()).max().unwrap_or(0).max(20);
    let mid = if w >= longest + CHOICE + 18 { longest + 2 } else { 0 };
    let name = w.saturating_sub(mid + CHOICE + 2);
    let muted = Style::new().fg(p.muted);
    let head = if mid > 0 { fit(tr!("Вставляем → лежит", "Pasting → existing"), mid) } else { String::new() };
    put(f, r, 0, Line::styled(format!("  {}{head}{}", fit(tr!("Файл", "File"), name), tr!("Что сделать", "Action")), muted));
    t.body = Rect { y: r.y + 2, height: r.height.saturating_sub(3), ..r };
    let h = t.body.height as usize;
    t.top = window(t.sel, h, x.rows.len());
    for (n, c) in x.rows.iter().enumerate().skip(t.top).take(h) {
        let on = n == t.sel;
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        let col = match c.choice {
            Choice::Replace => p.orange,
            Choice::Skip => p.muted,
            Choice::Both => p.green,
        };
        let button = format!("[ {} ]", choice(c.choice));
        let mut s = vec![
            Span::styled(if on { "> " } else { "  " }, bg.fg(p.orange)),
            Span::styled(fit(&clean(&c.rel.display().to_string()), name.saturating_sub(1)) + " ", bg.fg(p.fg)),
        ];
        if mid > 0 {
            s.push(Span::styled(fit(&rows[n], mid), bg.fg(if c.same == Same::No { p.fg } else { p.muted })));
        }
        s.push(Span::styled(fit(&button, CHOICE), bg.fg(col).add_modifier(Modifier::BOLD)));
        put(f, t.body, n - t.top, Line::from(s));
    }
}

/// Щелчок по кнопке с решением.
pub fn on_button(t: &Tool, x: u16) -> bool {
    x as usize + CHOICE >= t.body.width as usize
}
