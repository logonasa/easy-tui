//! Окно Processes: пауза, лимит скорости и подробности операции.
use crate::app::{App, Focus, Modal, Msg};
use easy_tui_core::resume::{self, Trail};
use crate::edit::Edit;
use crate::icons::Icons;
use crate::markdown::fit;
use crate::preview::clean;
use crate::theme::lerp;
use crate::ui::{self, edit_line, frame, popup, put, title, window, SPIN};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::flow::SLOWEST;
use easy_tui_core::keymap::{Action, Code, Key};
use easy_tui_core::tasks::{Kind, Status, Task};
use easy_tui_core::{tr, trf};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Pause,
    Limit,
    Cancel,
}

/// Куда в этом кадре можно нажать мышкой.
#[derive(Default, Clone)]
pub struct Spots {
    pub rows: Vec<(Rect, usize)>,
    pub buttons: Vec<(Rect, u64, Button)>,
}

pub struct Limit {
    /// Операция, для которой можно задать отдельный лимит.
    task: Option<u64>,
    /// Вернуться к подробностям операции.
    back: Option<u64>,
    sel: usize,
    own: Edit,
    all: bool,
}

const MB: u64 = 1 << 20;
const RATES: [u64; 4] = [0, MB, 5 * MB, 20 * MB];
const OWN: usize = RATES.len();
const SCOPE: usize = OWN + 1;

/// «5», «2.5»: без лишнего нуля.
fn number(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(String::from).unwrap_or(s)
}

pub fn amount(n: u64) -> String {
    let v = n as f64;
    match n {
        0..=1023 => trf!("{n} Б", "{n} B"),
        1024..=1_048_575 => trf!("{:.0} КБ", "{:.0} KB", v / 1024.0),
        1_048_576..=1_073_741_823 => trf!("{:.1} МБ", "{:.1} MB", v / MB as f64),
        _ => trf!("{:.1} ГБ", "{:.1} GB", v / (1u64 << 30) as f64),
    }
}

pub fn per_second(n: u64) -> String {
    trf!("{}/с", "{}/s", amount(n))
}

pub fn rate(n: u64) -> String {
    match n {
        0 => tr!("нет", "none").into(),
        n if n < MB => per_second(n),
        n => trf!("{} МБ/с", "{} MB/s", number(n as f64 / MB as f64)),
    }
}

pub fn lasts(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => trf!("{s} с", "{s} s"),
        60..=3599 => trf!("{} мин {} с", "{} min {} s", s / 60, s % 60),
        _ => trf!("{} ч {} мин", "{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// Лимит из поля ввода, в байтах за секунду. Слишком маленький поднимается до наименьшего возможного.
fn parse_rate(s: &str) -> Option<u64> {
    let v: f64 = s.trim().replace(',', ".").parse().ok()?;
    (v > 0.0 && v <= 1e6).then(|| ((v * MB as f64) as u64).max(SLOWEST))
}

/// Последние `w` замеров столбиками; высота — от самого быстрого.
pub fn graph(v: &[u64], w: usize, ascii: bool) -> String {
    const UP: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    const PLAIN: [&str; 8] = ["_", ".", ":", "-", "=", "+", "*", "#"];
    let v = &v[v.len().saturating_sub(w)..];
    let top = v.iter().copied().max().unwrap_or(0).max(1) as f64;
    v.iter().map(|x| (if ascii { PLAIN } else { UP })[(*x as f64 / top * 7.0).round() as usize]).collect()
}

impl App {
    fn task(&self, id: u64) -> Option<Arc<Task>> {
        self.tasks.tasks.iter().find(|t| t.id == id).cloned()
    }

    /// Замеры для графика и «ещё 4 мин».
    pub fn sample_speed(&self) {
        for t in self.tasks.tasks.iter().filter(|t| t.in_bytes() && t.status() == Status::Running) {
            t.flow().sample(t.moved());
        }
    }

    /// Клавиши окна Processes. `false` — действие не отсюда.
    pub fn task_action(&mut self, a: Action) -> bool {
        let cur = self.tasks.tasks.get(self.task_sel).cloned();
        match (a, cur) {
            (Action::Open | Action::EnterDir, Some(t)) => self.modal = Some(Modal::Task { id: t.id, scroll: 0 }),
            (Action::Toggle, Some(t)) => self.toggle_pause(&t),
            (Action::Trash, Some(t)) if t.interrupted() => self.forget_copy(t.id),
            (Action::Trash, Some(t)) if t.active() => self.tasks.cancel(&t),
            (Action::Trash, Some(t)) => self.tasks.tasks.retain(|x| x.id != t.id),
            (Action::SpeedLimit, _) => self.open_limit(None),
            (Action::Delete, _) => self.tasks.clear_finished(),
            (Action::FocusProcesses, _) => self.processes_big = !self.processes_big,
            (Action::Cancel, _) => {
                self.focus = Focus::Files;
                self.processes_big = false;
            }
            (Action::Open | Action::EnterDir | Action::Toggle | Action::Trash, None) => {}
            _ => return false,
        }
        self.task_sel = self.task_sel.min(self.tasks.tasks.len().saturating_sub(1));
        true
    }

    fn toggle_pause(&mut self, t: &Task) {
        if t.active() {
            self.tasks.pause(t, !t.paused());
        } else if t.interrupted() {
            match self.tasks.resume(t.id) {
                // подробности остаются открытыми, но уже новой операции
                Some(n) => {
                    if let Some(Modal::Task { id, .. }) = &mut self.modal {
                        *id = n.id;
                    }
                }
                None => {
                    self.forget_copy(t.id);
                    self.err(tr!("журнал этого копирования пропал: вставьте файлы заново", "the record of this copy is gone: paste the files again"));
                }
            }
        }
    }

    /// Что скопировано, остаётся на месте; убирается только недописанный файл.
    fn forget_copy(&mut self, id: u64) {
        if let Some(t) = self.tasks.forget(id) {
            self.bg(move |_| t.discard());
        }
        self.task_sel = self.task_sel.min(self.tasks.tasks.len().saturating_sub(1));
        if matches!(self.modal, Some(Modal::Task { id: x, .. }) if x == id) {
            self.modal = None;
        }
    }

    /// Ищет копирования, прерванные в прошлый раз.
    pub fn find_unfinished(&self) {
        self.bg(|tx| {
            let v = resume::default_dir().map(|d| Trail::scan(&d)).unwrap_or_default();
            if !v.is_empty() {
                let _ = tx.send(Msg::Unfinished(v));
            }
        });
    }

    /// `back` — операция, из подробностей которой открыли выбор.
    pub fn open_limit(&mut self, back: Option<u64>) {
        let t = match back {
            Some(id) => self.task(id),
            None if self.focus == Focus::Processes => self.tasks.tasks.get(self.task_sel).cloned(),
            None => None,
        };
        // до начала копирования ещё не известно, в байтах ли прогресс
        let t = t.filter(|t| t.active() && matches!(t.kind, Kind::Copy | Kind::Move));
        let own = t.as_ref().and_then(|t| t.flow().own_limit());
        let now = own.unwrap_or(self.tasks.limit.rate());
        let sel = RATES.iter().position(|r| *r == now).unwrap_or(OWN);
        let text = if sel == OWN { number(now as f64 / MB as f64) } else { String::new() };
        let l = Limit { task: t.map(|t| t.id), back, sel, own: Edit::selected(&text, text.chars().count()), all: own.is_none() };
        self.modal = Some(Modal::Limit(Box::new(l)));
    }

    fn set_limit(&mut self, l: &Limit, n: u64) {
        let one = l.task.filter(|_| !l.all).and_then(|id| self.task(id));
        match one {
            Some(t) => {
                t.flow().set_limit(Some(n));
                self.say(trf!("лимит скорости: {} — «{}»", "speed limit: {} — “{}”", rate(n), t.title));
            }
            None => {
                self.tasks.limit_all(n);
                let s = self.storage.clone();
                self.bg(move |_| s.set_limit(n));
                self.say(trf!("лимит скорости для всех: {}", "speed limit for everything: {}", rate(n)));
            }
        }
    }

    /// `true` — окно остаётся открытым.
    pub fn limit_key(&mut self, l: &mut Limit, raw: Key, k: Key) -> bool {
        let rows = if l.task.is_some() { SCOPE + 1 } else { SCOPE };
        match k.code {
            Code::Esc => return self.leave_limit(l),
            Code::Up => l.sel = (l.sel + rows - 1) % rows,
            Code::Down | Code::Tab => l.sel = (l.sel + 1) % rows,
            Code::Char(' ') => l.all = !l.all || l.task.is_none(),
            Code::Enter => return self.pick_limit(l),
            // цифры сразу попадают в своё значение
            Code::Char(c) if c.is_ascii_digit() || (l.sel == OWN && matches!(c, '.' | ',')) => {
                if l.sel != OWN {
                    l.own = Edit::default();
                }
                l.sel = OWN;
                l.own.key(raw);
            }
            Code::Char('k') => l.sel = (l.sel + rows - 1) % rows,
            Code::Char('j') => l.sel = (l.sel + 1) % rows,
            Code::Backspace | Code::Delete | Code::Left | Code::Right | Code::Home | Code::End if l.sel == OWN => {
                l.own.key(raw);
            }
            _ => {}
        }
        true
    }

    fn pick_limit(&mut self, l: &mut Limit) -> bool {
        let n = match l.sel {
            SCOPE => {
                l.all = !l.all;
                return true;
            }
            OWN => match parse_rate(&l.own.get()) {
                Some(n) => n,
                None => {
                    self.err(tr!("впишите число, например 2.5", "type a number, for example 2.5"));
                    return true;
                }
            },
            i => RATES[i],
        };
        self.set_limit(l, n);
        self.leave_limit(l)
    }

    fn leave_limit(&mut self, l: &Limit) -> bool {
        self.modal = l.back.map(|id| Modal::Task { id, scroll: 0 });
        false
    }

    /// `true` — окно остаётся открытым.
    pub fn details_key(&mut self, id: &mut u64, scroll: &mut usize, k: Key) -> bool {
        let Some(t) = self.task(*id) else { return false };
        match k.code {
            Code::Char(' ') => {
                self.toggle_pause(&t);
                if let Some(n) = self.tasks.tasks.iter().find(|n| t.interrupted() && n.items == t.items && n.id > t.id) {
                    *id = n.id;
                }
            }
            Code::Char('d') if t.interrupted() => {
                self.forget_copy(*id);
                return false;
            }
            Code::Char('L' | 'l') if t.active() && t.kind != Kind::Test => {
                self.open_limit(Some(*id));
                return false;
            }
            Code::Char('d') if t.active() => self.tasks.cancel(&t),
            Code::Up | Code::Char('k') => *scroll = scroll.saturating_sub(1),
            Code::Down | Code::Char('j') => *scroll += 1,
            Code::Esc | Code::Enter | Code::Char('q') => return false,
            _ => {}
        }
        true
    }

    /// Нажатие в окне Processes или в подробностях. `false` — мимо кнопок.
    pub fn press_task(&mut self, at: Position) -> bool {
        let s = self.areas.tasks.clone();
        if let Some((_, id, b)) = s.buttons.iter().find(|b| b.0.contains(at)) {
            let Some(t) = self.task(*id) else { return true };
            match b {
                Button::Pause => self.toggle_pause(&t),
                Button::Cancel if t.interrupted() => self.forget_copy(t.id),
                Button::Cancel => self.tasks.cancel(&t),
                Button::Limit => {
                    let back = matches!(self.modal, Some(Modal::Task { .. })).then_some(*id);
                    self.open_limit(back);
                }
            }
            return true;
        }
        if self.modal.is_none() {
            if let Some((_, i)) = s.rows.iter().find(|r| r.0.contains(at)) {
                if std::mem::replace(&mut self.task_sel, *i) == *i && self.focus == Focus::Processes {
                    self.task_action(Action::Open);
                }
                return true;
            }
        }
        false
    }

    pub fn limit_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Limit(mut l)) = self.modal.take() else { return };
        let r = self.areas.menu;
        let hit = r.contains(at).then(|| (at.y - r.y) as usize);
        let hit = hit.and_then(|y| if y <= OWN { Some(y) } else { (y == SCOPE + 1 && l.task.is_some()).then_some(SCOPE) });
        let keep = match (k, hit) {
            (MouseEventKind::Down(MouseButton::Left), Some(i)) => {
                l.sel = i;
                i == OWN || self.pick_limit(&mut l)
            }
            (MouseEventKind::Down(MouseButton::Left), None) if !r.contains(at) => self.leave_limit(&l),
            _ => true,
        };
        if keep {
            self.modal = Some(Modal::Limit(l));
        }
    }
}

fn mark(a: &App, t: &Task) -> (&'static str, ratatui::style::Color) {
    let (p, ascii) = (&a.pal, a.icons == Icons::Ascii);
    match t.status() {
        _ if t.paused() => (if ascii { "=" } else { "⏸" }, p.yellow),
        Status::Queued => (if ascii { "." } else { "○" }, p.muted),
        Status::Running => (if ascii { ["|", "/", "-", "\\"][a.anim % 4] } else { SPIN[a.anim % 8] }, p.blue),
        Status::Done => (if ascii { "+" } else { "✓" }, p.green),
        Status::Failed(_) => (if ascii { "x" } else { "✗" }, p.red),
        Status::Cancelled => (if ascii { "-" } else { "⊘" }, p.orange),
        Status::Interrupted(_) => (if ascii { "=" } else { "⏸" }, p.orange),
    }
}

fn left(t: &Task) -> String {
    let n = t.progress.total.load(Relaxed).saturating_sub(t.progress.done.load(Relaxed));
    if t.in_bytes() { trf!(" · осталось {}", " · {} left", amount(n)) } else { String::new() }
}

fn info(t: &Task) -> String {
    match t.status() {
        Status::Failed(e) => clean(e.lines().next().unwrap_or("")),
        Status::Cancelled => tr!("отменено", "cancelled").into(),
        Status::Done => String::new(),
        Status::Interrupted(_) => tr!("прервано", "interrupted").to_string() + &left(t),
        _ if t.paused() => tr!("пауза", "paused").to_string() + &left(t),
        Status::Queued => tr!("в очереди", "queued").into(),
        Status::Running => {
            let mut v = vec![];
            if let Some(s) = t.speed() {
                v.push(per_second(s));
            }
            if let Some(d) = t.eta() {
                v.push(trf!("ещё {}", "{} left", lasts(d)));
            }
            v.join(" · ")
        }
    }
}

fn bar(a: &App, t: &Task, w: usize) -> Vec<Span<'static>> {
    let p = &a.pal;
    let dull = t.paused() || matches!(t.status(), Status::Failed(_) | Status::Cancelled | Status::Interrupted(_));
    let full = (t.ratio() * w as f64).round() as usize;
    let (on, off) = if a.icons == Icons::Ascii { ("#", ".") } else { ("█", "░") };
    let cell = |x: usize| match x < full {
        true => Span::styled(on, Style::new().fg(if dull { p.muted } else { lerp(p.progress_grad, x as f32 / w as f32) })),
        false => Span::styled(off, Style::new().fg(p.border)),
    };
    let mut s = vec![Span::raw("[")];
    s.extend((0..w).map(cell));
    s.push(Span::raw("]"));
    s
}

/// Ряд кнопок; места нажатий запоминаются.
fn buttons(f: &mut Frame, a: &mut App, r: Rect, t: &Task) {
    if r.height == 0 {
        return;
    }
    let (p, ascii) = (a.pal.clone(), a.icons == Icons::Ascii);
    let stopped = t.interrupted();
    let pause = match (t.paused() || stopped, ascii) {
        (true, false) => tr!("▶ Продолжить", "▶ Resume"),
        (true, true) => tr!("> Продолжить", "> Resume"),
        (false, false) => tr!("⏸ Пауза", "⏸ Pause"),
        (false, true) => tr!("= Пауза", "= Pause"),
    };
    let mut v = vec![(pause.to_string(), Button::Pause, p.yellow)];
    if matches!(t.kind, Kind::Copy | Kind::Move) && !stopped {
        let s = trf!("{} Лимит: {}", "{} Limit: {}", if ascii { "v" } else { "▼" }, rate(t.flow().limit()));
        v.push((s, Button::Limit, p.aqua));
    }
    let x = if ascii { "x" } else { "✕" };
    v.push((if stopped { trf!("{x} Забыть", "{x} Forget") } else { trf!("{x} Отменить", "{x} Cancel") }, Button::Cancel, p.red));
    let mut x = r.x;
    for (s, b, c) in v {
        let at = Rect { x, width: s.width() as u16, height: 1, ..r };
        if at.right() > r.right() {
            break;
        }
        f.render_widget(Line::styled(s, Style::new().fg(c)), at);
        a.areas.tasks.buttons.push((at, t.id, b));
        x = at.right() + 3;
    }
}

pub fn processes(f: &mut Frame, a: &mut App, r: Rect) {
    let (p, on) = (a.pal.clone(), a.focus == Focus::Processes);
    let ts = a.tasks.tasks.clone();
    let limit = match a.tasks.limit.rate() {
        0 => String::new(),
        n => trf!(" · лимит {}", " · limit {}", rate(n)),
    };
    let bottom = Line::styled(format!(" {}/{}{limit} ", a.tasks.active(), ts.len()), Style::new().fg(p.fg));
    let inner = frame(f, r, title(a.icons.pick("\u{f085}", "", ""), "Processes", on, &p), Some(bottom), on, &p);
    a.areas.tasks = Spots::default();
    if ts.is_empty() {
        put(f, inner, 0, Line::styled(tr!(" нет операций", " no operations"), Style::new().fg(p.muted)));
        return;
    }
    // под выбранной операцией ещё строка с кнопками
    let extra = ts.get(a.task_sel).is_some_and(|t| t.active() || t.interrupted()) as usize;
    let fits = ((inner.height as usize).saturating_sub(extra) / 2).max(1);
    let off = window(a.task_sel, fits, ts.len());
    let w = inner.width as usize;
    let mut row = 0;
    for (k, t) in ts.iter().enumerate().skip(off).take(fits) {
        let sel = k == a.task_sel;
        let (sign, mc) = mark(a, t);
        let icon = a.icons.task(t.kind);
        let pct = format!("{:>4.0}%", t.ratio() * 100.0);
        let edge = if sel { "▌" } else { " " };
        let name = clean(&t.title);
        let room = w.saturating_sub(3 + icon.width() + 2 + pct.width() + 2);
        let name = if name.width() > room { fit(&name, room) } else { name };
        let left = room.saturating_sub(name.width() + 1);
        let text = info(t);
        let text = if left > 6 { fit(&text, text.width().min(left)) } else { String::new() };
        let used = 1 + icon.width() + 1 + name.width() + 1 + sign.width() + 1 + text.width();
        let ic = match t.kind {
            Kind::Trash | Kind::Delete => p.red,
            Kind::Move => p.orange,
            Kind::Copy => p.blue,
            _ => p.purple,
        };
        put(f, inner, row, Line::from(vec![
            Span::styled(edge, Style::new().fg(p.fg)),
            Span::styled(format!("{icon} "), Style::new().fg(ic)),
            Span::styled(name, Style::new().fg(p.fg)),
            Span::styled(format!(" {sign} "), Style::new().fg(mc)),
            Span::styled(text, Style::new().fg(if matches!(t.status(), Status::Failed(_)) { p.red } else { p.muted })),
            Span::raw(" ".repeat(w.saturating_sub(used + pct.width()))),
            Span::styled(pct, Style::new().fg(p.fg)),
        ]));
        let mut s = vec![Span::styled(edge, Style::new().fg(p.fg))];
        s.extend(bar(a, t, w.saturating_sub(4)));
        put(f, inner, row + 1, Line::from(s));
        let at = Rect { y: inner.y + row as u16, height: 2, ..inner };
        a.areas.tasks.rows.push((at.intersection(inner), k));
        row += 2;
        if sel && (t.active() || t.interrupted()) {
            if row < inner.height as usize {
                let at = Rect { x: inner.x + 2, y: inner.y + row as u16, width: inner.width.saturating_sub(2), height: 1 };
                buttons(f, a, at, t);
            }
            row += 1;
        }
    }
}

/// Подробности одной операции.
pub fn details(f: &mut Frame, a: &mut App, area: Rect, id: u64, scroll: &mut usize) {
    let p = a.pal.clone();
    a.areas.tasks = Spots::default();
    let Some(t) = a.task(id) else { return };
    let st = t.status();
    let test = t.kind == Kind::Test;
    let hint = if t.interrupted() {
        tr!("Пробел продолжить · d забыть · Esc закрыть", "Space resume · d forget · Esc close")
    } else if t.active() && test {
        tr!("Пробел пауза · d прервать · Esc свернуть", "Space pause · d stop · Esc hide")
    } else if t.active() {
        tr!("Пробел пауза · L лимит · d отменить · Esc свернуть", "Space pause · L limit · d cancel · Esc close")
    } else {
        tr!("Esc закрыть", "Esc to close")
    };
    let width = 70.min(area.width);
    let errors: Vec<Line> = match &st {
        Status::Failed(e) if !test => e.lines().flat_map(|l| crate::preview::wrap(Line::raw(clean(l)), width.saturating_sub(4) as usize, 0)).collect(),
        _ => vec![],
    };
    let h = if errors.is_empty() { 11 } else { (errors.len() as u16 + 6).min(area.height * 2 / 3).max(11) };
    let name = if test { trf!("Проверка: {}", "Test: {}", clean(&t.title)) } else { clean(&t.title) };
    let r = popup(f, area, width, h, &name, hint, &p);
    if test {
        crate::drives::draw_test(f, Rect { y: r.y + 1, height: r.height.saturating_sub(1), ..r }, &t, a.icons, &p);
        if t.active() && r.height > 7 {
            buttons(f, a, Rect { y: r.y + 7, height: 1, ..r }, &t);
        }
        return;
    }
    let (sign, mc) = mark(a, &t);
    let muted = Style::new().fg(p.muted);
    let (done, total) = (t.progress.done.load(Relaxed), t.progress.total.load(Relaxed));
    let mut head = vec![Span::styled(format!("{sign} "), Style::new().fg(mc)), Span::styled(format!("{:.0}%", t.ratio() * 100.0), Style::new().fg(p.fg).add_modifier(Modifier::BOLD))];
    if total > 0 && t.in_bytes() {
        head.push(Span::raw(trf!("   {} из {}", "   {} of {}", amount(done.min(total)), amount(total))));
        let (n, all) = (t.progress.files.load(Relaxed), t.progress.files_total.load(Relaxed));
        head.push(Span::styled(trf!("   файлов {n} из {all}", "   files {n} of {all}"), muted));
    } else if total > 0 && !matches!(t.kind, Kind::Compress | Kind::Extract | Kind::Convert) {
        head.push(Span::raw(trf!("   {done} из {total}", "   {done} of {total}")));
    }
    put(f, r, 1, Line::from(head));
    put(f, r, 2, Line::from(bar(a, &t, (r.width as usize).saturating_sub(2))));
    if !errors.is_empty() {
        let room = (r.height as usize).saturating_sub(4);
        *scroll = (*scroll).min(errors.len().saturating_sub(room));
        for (i, l) in errors.into_iter().skip(*scroll).take(room).enumerate() {
            put(f, r, 4 + i, l.style(Style::new().fg(p.red)));
        }
        return;
    }
    if let Some(v) = t.speed() {
        let s = format!("{:<11}", per_second(v));
        let g = graph(&t.flow().history(), (r.width as usize).saturating_sub(s.width() + 1), a.icons == Icons::Ascii);
        put(f, r, 4, Line::from(vec![Span::styled(s, Style::new().fg(p.fg)), Span::raw(" "), Span::styled(g, Style::new().fg(p.aqua))]));
    }
    let time = match (&st, t.eta()) {
        (Status::Interrupted(e), _) if e.is_empty() => tr!("прервано, когда программа закрылась", "interrupted when the program closed").to_string(),
        (Status::Interrupted(e), _) => clean(e),
        _ if t.paused() => tr!("на паузе", "paused").to_string(),
        (Status::Queued, _) => tr!("ждёт очереди", "waiting in the queue").into(),
        (Status::Running, Some(d)) => trf!("ещё {}   прошло {}", "{} left   {} elapsed", lasts(d), lasts(t.elapsed())),
        (Status::Done, _) => trf!("готово за {}", "done in {}", lasts(t.elapsed())),
        (Status::Cancelled, _) => tr!("отменено", "cancelled").into(),
        _ => trf!("прошло {}", "{} elapsed", lasts(t.elapsed())),
    };
    put(f, r, 5, Line::raw(time));
    let now = t.progress.current.lock().unwrap().clone();
    if t.active() && !now.is_empty() {
        let s = trf!("сейчас: {}", "now: {}", clean(&now));
        put(f, r, 6, Line::styled(fit(&s, s.width().min(r.width as usize)), muted));
    }
    if (t.active() || t.interrupted()) && r.height > 8 {
        buttons(f, a, Rect { y: r.y + 8, height: 1, ..r }, &t);
    }
}

pub fn limits(f: &mut Frame, a: &mut App, area: Rect, l: &Limit) {
    let p = a.pal.clone();
    let h = if l.task.is_some() { 9 } else { 8 };
    let r = popup(f, area, 58, h, tr!("Лимит скорости", "Speed limit"), tr!("Enter выбрать · Esc назад", "Enter to select · Esc to go back"), &p);
    a.areas.menu = r;
    let line = |i: usize, s: String| {
        let on = l.sel == i;
        let st = Style::new().fg(if on { p.yellow } else { p.fg }).bg(if on { p.cursor } else { p.panel });
        Line::styled(fit(&format!("{} {s}", if on { ">" } else { " " }), r.width as usize), st)
    };
    for (i, n) in RATES.iter().enumerate() {
        put(f, r, i, line(i, if *n == 0 { tr!("Без лимита", "No limit").into() } else { rate(*n) }));
    }
    let label = tr!("Своё, МБ/с: ", "Custom, MB/s: ");
    if l.sel == OWN {
        edit_line(f, ui::row(r, OWN as u16), &format!("> {label}"), &l.own, true, false, &p);
    } else {
        put(f, r, OWN, line(OWN, format!("{label}{}", l.own.get())));
    }
    if l.task.is_some() {
        let s = tr!("для всех операций и облаков", "for all operations and cloud uploads");
        put(f, r, SCOPE + 1, line(SCOPE, format!("[{}] {s}", if l.all { "x" } else { " " })));
    } else {
        put(f, r, SCOPE, Line::styled(tr!("  действует на копирование и выгрузку в облака", "  applies to copying and cloud uploads"), Style::new().fg(p.muted)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(parse_rate("2,5"), Some(5 * MB / 2));
        assert_eq!(parse_rate(" 0.0001 "), Some(SLOWEST));
        assert!(["", "0", "-1", "abc", "inf", "nan", "1e9"].iter().all(|s| parse_rate(s).is_none()));
        assert_eq!((number(5.0), number(2.5)), ("5".into(), "2.5".into()));
    }

    #[test]
    fn graphs() {
        assert_eq!(graph(&[0, 50, 100], 10, false), "▁▅█");
        assert_eq!(graph(&[9, 9, 0, 0], 2, false), "▁▁");
        assert_eq!(graph(&[], 5, true), "");
    }
}
