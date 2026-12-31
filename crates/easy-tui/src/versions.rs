//! Прошлые версии файла (`i h`): слева список, справа что изменилось.
use crate::app::{App, Modal, Msg};
use crate::diff::{self, Diff, Outcome};
use crate::markdown::fit;
use crate::preview::clean;
use crate::ui::{popup, put, window, SPIN};
use chrono::{DateTime, Datelike, Local};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::versions::{self, Version};
use easy_tui_core::{arcfs, tr, trf};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unicode_width::UnicodeWidthStr;

const LIMIT: u64 = 20 << 20;

/// Каким файл был: сейчас (`old` пусто) или раньше.
#[derive(Clone)]
pub struct State {
    at: Option<SystemTime>,
    old: Option<Version>,
    /// Добавлено и убрано строк по сравнению с предыдущим состоянием.
    delta: Option<(usize, usize)>,
}

pub struct Versions {
    pub gen: u64,
    pub busy: bool,
    path: PathBuf,
    name: String,
    states: Vec<State>,
    sel: usize,
    /// Сравнивать с нынешним файлом, а не с предыдущей версией.
    now: bool,
    /// Для какой строки и вида собрано сравнение.
    shown: Option<(usize, bool)>,
    asking: bool,
    diff: Diff,
    error: Option<String>,
    body: Rect,
    top: usize,
}

pub enum Load {
    States(Vec<State>),
    Delta(usize, (usize, usize)),
    Diff((usize, bool), Result<Outcome, String>),
}

fn read(path: &Path, s: &State) -> Result<Vec<u8>, String> {
    match &s.old {
        Some(v) => versions::read(v).map_err(|e| format!("{e:#}")),
        None if path.metadata().is_ok_and(|m| m.len() > LIMIT) => Err(tr!("файл слишком большой", "the file is too large").into()),
        None => std::fs::read(path).map_err(|e| e.to_string()),
    }
}

/// «сегодня 14:20», «29.12 19:48», «29.12.2025».
fn when(t: Option<SystemTime>, now: DateTime<Local>, seconds: bool) -> String {
    let Some(t) = t.map(DateTime::<Local>::from) else { return "—".into() };
    let days = now.date_naive().signed_duration_since(t.date_naive()).num_days();
    match days {
        0 => trf!("сегодня {}", "today {}", t.format(if seconds { "%H:%M:%S" } else { "%H:%M" })),
        1 => trf!("вчера {}", "yesterday {}", t.format("%H:%M")),
        _ if t.year() == now.year() || (0..180).contains(&days) => t.format(tr!("%d.%m %H:%M", "%b %d %H:%M")).to_string(),
        _ => t.format(tr!("%d.%m.%Y", "%b %d %Y")).to_string(),
    }
}

impl App {
    pub fn open_versions(&mut self) {
        let Some(e) = self.panel().current().cloned() else { return };
        if e.is_dir || e.broken || arcfs::is_inside(&e.path) {
            return self.say(tr!("прошлые версии есть только у файлов", "only files have previous versions"));
        }
        self.gen += 1;
        let (gen, path) = (self.gen, e.path.clone());
        self.modal = Some(Modal::Versions(Box::new(Versions {
            gen,
            busy: true,
            path: e.path,
            name: e.name,
            states: vec![],
            sel: 0,
            now: false,
            shown: None,
            asking: false,
            diff: Diff::pane(),
            error: None,
            body: Rect::default(),
            top: 0,
        })));
        self.bg(move |tx| {
            let send = |l| tx.send(Msg::Versions(gen, l)).is_ok();
            let old = versions::default_dir().map(|d| versions::list(&d, &path)).unwrap_or_default();
            let at = path.metadata().and_then(|m| m.modified()).ok();
            let mut v = vec![State { at, old: None, delta: None }];
            v.extend(old.into_iter().map(|o| State { at: Some(o.at), old: Some(o), delta: None }));
            // файл мог уже стать таким, как последняя отложенная версия: вторая такая же строка не нужна
            if v.get(1).is_some_and(|x| read(&path, x).is_ok_and(|b| read(&path, &v[0]).is_ok_and(|n| n == b))) {
                v.remove(1);
            }
            if !send(Load::States(v.clone())) {
                return;
            }
            let mut new = read(&path, &v[0]);
            for (i, s) in v[1..].iter().enumerate() {
                let old = read(&path, s);
                if let (Ok(a), Ok(b)) = (&old, &new) {
                    if !send(Load::Delta(i, diff::delta(a, b))) {
                        return;
                    }
                }
                new = old;
            }
        });
    }

    fn look_version(&mut self) {
        let Some(Modal::Versions(v)) = &mut self.modal else { return };
        let want = (v.sel, v.now && v.sel > 0);
        if v.asking || v.shown == Some(want) || v.states.is_empty() {
            return;
        }
        v.asking = true;
        let (gen, path, this) = (v.gen, v.path.clone(), v.states[v.sel].clone());
        // «с нынешним»: что произойдёт, если вернуть эту версию
        let from = if want.1 { v.states.first().cloned() } else { v.states.get(v.sel + 1).cloned() };
        self.bg(move |tx| {
            let r = (|| {
                let old = from.map_or(Ok(vec![]), |s| read(&path, &s))?;
                Ok(diff::outcome(Default::default(), old, read(&path, &this)?))
            })();
            let _ = tx.send(Msg::Versions(gen, Load::Diff(want, r)));
        });
    }

    pub fn on_versions(&mut self, gen: u64, l: Load) {
        let Some(Modal::Versions(v)) = &mut self.modal else { return };
        if v.gen != gen {
            return;
        }
        match l {
            Load::States(s) if s.len() < 2 => {
                self.modal = None;
                return self.say(tr!("прошлых версий нет: они появляются, когда вы правите файл здесь (e) и сохраняете", "no previous versions: they appear when you edit the file here (e) and save it"));
            }
            Load::States(s) => (v.states, v.busy) = (s, false),
            Load::Delta(i, d) => {
                if let Some(s) = v.states.get_mut(i) {
                    s.delta = Some(d);
                }
            }
            Load::Diff(what, r) => {
                (v.asking, v.shown) = (false, Some(what));
                match r {
                    Ok(o) => (v.error, v.diff) = (None, Diff::pane_of(o)),
                    Err(e) => v.error = Some(e),
                }
            }
        }
        self.look_version();
    }

    /// `false` — окно закрыть.
    pub fn versions_key(&mut self, v: &mut Versions, k: Key) -> bool {
        let last = v.states.len().saturating_sub(1);
        match k.code {
            Code::Esc | Code::Char('q') => return false,
            Code::Up | Code::Char('k') => v.sel = v.sel.saturating_sub(1),
            Code::Down | Code::Char('j') => v.sel = (v.sel + 1).min(last),
            Code::Home => v.sel = 0,
            Code::End => v.sel = last,
            Code::Tab => v.now = !v.now,
            Code::Enter | Code::Char('c') => return !self.take_version(v, k.code == Code::Char('c')),
            _ => v.diff.scroll_key(k),
        }
        true
    }

    /// Возвращает выбранную версию или кладёт её рядом. Нынешний файл при этом сам становится прошлой версией.
    fn take_version(&mut self, v: &Versions, beside: bool) -> bool {
        let Some(old) = v.states.get(v.sel).and_then(|s| s.old.clone()) else {
            if !v.busy {
                self.say(tr!("это файл, какой он сейчас: выберите версию ниже", "this is the file as it is now: choose a version below"));
            }
            return false;
        };
        let (path, name, keep) = (v.path.clone(), v.name.clone(), self.set.config.keep_versions.max(1));
        let at = when(Some(old.at), Local::now(), false);
        self.bg(move |tx| {
            let r = crate::editor::put_version(&path, &old, beside, keep).map(|p| match p {
                Some(p) => (p.clone(), trf!("версия «{at}» сохранена рядом: {}", "version “{at}” saved as {}", crate::trash::name_of(&p))),
                None => (path, trf!("{name}: возвращена версия «{at}». Прежняя осталась в списке, i h", "{name}: version “{at}” is back. The previous one is still in the list, i h")),
            });
            let _ = tx.send(Msg::Restored(r.map_err(|e| format!("{e:#}"))));
        });
        true
    }

    pub fn on_restored(&mut self, r: Result<(PathBuf, String), String>) {
        match r {
            Ok((p, s)) => {
                self.cache.retain(|c| c.0.path != p);
                self.preview_key = None;
                self.reload_all();
                self.say(s);
            }
            Err(e) => self.err(trf!("версия не возвращена: {e}", "the version was not restored: {e}")),
        }
    }

    pub fn versions_moved(&mut self) {
        self.look_version();
    }

    pub fn versions_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Versions(v)) = &mut self.modal else { return };
        let list = v.body.contains(at);
        match k {
            MouseEventKind::ScrollUp if list => v.sel = v.sel.saturating_sub(1),
            MouseEventKind::ScrollDown if list => v.sel = (v.sel + 1).min(v.states.len().saturating_sub(1)),
            MouseEventKind::ScrollUp => v.diff.moved(-3),
            MouseEventKind::ScrollDown => v.diff.moved(3),
            MouseEventKind::Down(MouseButton::Left) if list => {
                let n = v.top + (at.y - v.body.y) as usize;
                if n < v.states.len() {
                    v.sel = n;
                }
            }
            _ => {}
        }
        self.look_version();
    }
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, v: &mut Versions) {
    let p = &a.pal;
    let keys = tr!("Enter — вернуть, c — копия рядом, Tab — сравнить с нынешним, Esc", "Enter to restore, c to copy beside, Tab to compare with now, Esc");
    let r = popup(f, area, 120, area.height * 3 / 4, &trf!("Версии: {}", "Versions: {}", clean(&v.name)), keys, p);
    if v.busy {
        return put(f, r, 0, Line::styled(trf!("читаю… {}", "reading… {}", SPIN[a.anim % 8]), Style::new().fg(p.muted)));
    }
    let now = Local::now();
    // сохраняли по нескольку раз в минуту: без секунд версии не различить
    let times: Vec<String> = v.states.iter().map(|s| when(s.at, now, false)).collect();
    let seconds = times.windows(2).any(|t| t[0] == t[1]);
    let rows: Vec<(String, Vec<Span>)> = (v.states.iter().enumerate())
        .map(|(i, s)| {
            let t = when(s.at, now, seconds);
            let what = match s.delta {
                _ if i + 1 == v.states.len() => vec![Span::styled(tr!("первая", "first"), Style::new().fg(p.muted))],
                Some((add, del)) => vec![Span::styled(format!("+{add}"), Style::new().fg(p.green)), Span::styled(format!(" −{del}"), Style::new().fg(p.red))],
                None => vec![],
            };
            (if i == 0 { trf!("сейчас · {t}", "now · {t}") } else { t }, what)
        })
        .collect();
    let time = rows.iter().map(|r| r.0.width()).max().unwrap_or(0);
    let what = rows.iter().map(|r| r.1.iter().map(Span::width).sum::<usize>()).max().unwrap_or(0).max(6);
    let w = ((time + what + 5) as u16).min(r.width);
    v.body = Rect { width: w, ..r };
    v.top = window(v.sel, r.height as usize, rows.len());
    for (y, (i, (t, what))) in rows.into_iter().enumerate().skip(v.top).take(r.height as usize).enumerate() {
        let bg = Style::new().bg(if i == v.sel { p.cursor } else { p.panel });
        let mut l = vec![Span::styled(if i == v.sel { "> " } else { "  " }, bg.fg(p.orange)), Span::styled(format!("{}  ", fit(&t, time)), bg.fg(p.fg))];
        l.extend(what.into_iter().map(|s| Span { style: s.style.bg(if i == v.sel { p.cursor } else { p.panel }), ..s }));
        put(f, v.body, y, Line::from(l).style(bg));
    }
    // в узком окне остаётся только список
    if r.width < w + 24 {
        return;
    }
    for y in 0..r.height as usize {
        put(f, Rect { x: r.x + w, width: 1, ..r }, y, Line::styled("│", Style::new().fg(p.border)));
    }
    let right = Rect { x: r.x + w + 2, width: r.width - w - 2, ..r };
    let head = match (v.sel, v.now, v.sel + 1 == v.states.len()) {
        (1.., true, _) => tr!("что изменится, если вернуть", "what restoring will change"),
        (_, _, true) => tr!("самая ранняя из сохранённых", "the earliest one kept"),
        _ => tr!("что изменилось с предыдущей версии", "what has changed since the previous version"),
    };
    put(f, right, 0, Line::styled(fit(head, right.width as usize), Style::new().fg(p.muted)));
    let body = Rect { y: right.y + 1, height: right.height.saturating_sub(1), ..right };
    match &v.error {
        Some(e) => put(f, body, 0, Line::styled(clean(e), Style::new().fg(p.red))),
        None if v.shown.is_some() => v.diff.draw_pane(f, body, p),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn dates_are_short() {
        let t = |y, m, d| Local.with_ymd_and_hms(y, m, d, 14, 5, 0).unwrap();
        let now = t(2027, 1, 2);
        let s = |x: DateTime<Local>| when(Some(x.into()), now, false);
        assert_eq!([s(now), s(t(2027, 1, 1)), s(t(2026, 12, 29)), s(t(2025, 3, 1))], ["today 14:05", "yesterday 14:05", "Dec 29 14:05", "Mar 01 2025"]);
    }
}
