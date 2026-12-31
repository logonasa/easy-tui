//! Кто держит файл или диск и проверка накопителя.
use crate::app::{App, Focus, Modal, Msg};
use crate::icons::Icons;
use crate::markdown::fit;
use crate::preview::clean;
use crate::tasks_ui::{amount, graph, lasts, per_second};
use crate::theme::Palette;
use crate::ui::{list, popup, put, window};
use easy_tui_core::drivetest::{Cell, Test};
use easy_tui_core::eject::{self, Drive, Refusal};
use easy_tui_core::holders::{self, Holder};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::tasks::{Job, Kind, Status, Task};
use easy_tui_core::{storage, tr, trf};
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

/// Что повторить, когда мешавшие программы закрыты.
#[derive(Clone)]
pub enum Again {
    Look,
    Eject(String, Drive),
    Delete { trash: bool },
}

pub struct Holding {
    title: String,
    /// О каких путях речь.
    paths: Vec<PathBuf>,
    again: Again,
    pub rows: Vec<Holder>,
    pub sel: usize,
    /// Программы, которые не закрылись по-хорошему.
    stubborn: Vec<u32>,
    /// Закрывается или ищется.
    pub busy: bool,
    note: String,
}

pub struct Choice {
    pub name: String,
    pub path: PathBuf,
    /// Полная проверка есть только для съёмных накопителей.
    pub full: bool,
    pub sel: usize,
}

impl App {
    /// Диск, выбранный в боковой панели, или тот, где открыта текущая папка.
    pub fn picked_disk(&self) -> Option<PathBuf> {
        let here = self.real_cwd();
        if self.focus == Focus::Sidebar {
            return self.side_items().get(self.side).map(|(_, p)| p.path.clone()).filter(|p| self.disks.iter().any(|d| d.path == *p));
        }
        self.disks.iter().filter(|d| here.starts_with(&d.path)).max_by_key(|d| d.path.components().count()).map(|d| d.path.clone())
    }

    // ---- кто держит ----

    pub fn who_holds(&mut self) {
        let v = match self.picked_disk().filter(|_| self.focus == Focus::Sidebar) {
            Some(d) => vec![d],
            None => self.panel().targets(),
        };
        if v.is_empty() {
            return;
        }
        if v.iter().any(|p| storage::is_remote(p)) {
            return self.err(tr!("для сетевых хранилищ этого не узнать", "this is not available for network storage"));
        }
        self.look_holders(v, Again::Look);
    }

    fn look_holders(&mut self, paths: Vec<PathBuf>, again: Again) {
        self.say(tr!("ищу программы…", "looking for programs…"));
        self.bg(move |tx| {
            let rows = holders::find(&paths);
            let _ = tx.send(Msg::Holders(paths, again, rows));
        });
    }

    pub fn on_holders(&mut self, paths: Vec<PathBuf>, again: Again, rows: Vec<Holder>) {
        self.status = None;
        let first = paths.first().map(|p| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())).unwrap_or_default();
        if rows.is_empty() && matches!(again, Again::Look) {
            if matches!(self.modal, Some(Modal::Holders(_))) {
                self.modal = None;
            }
            return self.say(trf!("«{first}» никто не держит", "nothing is using “{first}”"));
        }
        // на Windows удаление могло не получиться по другой причине
        if rows.is_empty() || !matches!(self.modal, None | Some(Modal::Holders(_))) {
            return;
        }
        let title = trf!("Держат «{}»", "Using “{}”", clean(&first));
        self.modal = Some(Modal::Holders(Box::new(Holding { title, paths, again, rows, sel: 0, stubborn: vec![], busy: false, note: String::new() })));
    }

    /// `true` — окно остаётся открытым.
    pub fn holders_key(&mut self, h: &mut Holding, k: Key) -> bool {
        let n = h.rows.len().max(1);
        match k.code {
            Code::Esc | Code::Char('q') => return false,
            Code::Up | Code::Char('k') => h.sel = (h.sel + n - 1) % n,
            Code::Down | Code::Char('j') | Code::Tab => h.sel = (h.sel + 1) % n,
            Code::Char('r') if !h.busy => return self.try_again(h),
            Code::Enter | Code::Char('x') if !h.busy => {
                let Some(x) = h.rows.get(h.sel).cloned() else { return true };
                if x.fixed {
                    h.note = tr!("это сам easy-tui, его терминал или система", "this is easy-tui, its terminal or the system").into();
                    return true;
                }
                let force = h.stubborn.contains(&x.pid);
                h.busy = true;
                h.note = trf!("закрываю {}…", "closing {}…", x.name);
                self.bg(move |tx| {
                    let r = holders::close(&x, force);
                    let _ = tx.send(Msg::HolderClosed(x, r));
                });
            }
            _ => {}
        }
        true
    }

    /// `true` — окно остаётся открытым.
    fn try_again(&mut self, h: &mut Holding) -> bool {
        match h.again.clone() {
            Again::Look => {
                self.look_holders(h.paths.clone(), Again::Look);
                return true;
            }
            Again::Eject(name, d) => self.do_eject(name, d),
            Again::Delete { trash } => {
                let v: Vec<PathBuf> = h.paths.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect();
                self.submit(if trash { Job::Trash(v) } else { Job::Delete(v) });
            }
        }
        false
    }

    pub fn on_holder_closed(&mut self, x: Holder, r: Result<bool, String>) {
        let Some(Modal::Holders(mut h)) = self.modal.take_if(|m| matches!(m, Modal::Holders(_))) else { return };
        h.busy = false;
        match r {
            Ok(true) => {
                h.note = trf!("закрыто: {}", "closed: {}", x.name);
                h.rows.retain(|y| y.pid != x.pid);
                h.sel = h.sel.min(h.rows.len().saturating_sub(1));
            }
            Ok(false) => {
                h.note = trf!("{} не закрывается. Enter ещё раз — завершить, несохранённое пропадёт", "{} is still running. Enter again to kill it, unsaved work will be lost", x.name);
                h.stubborn.push(x.pid);
            }
            Err(e) => h.note = e,
        }
        let clear = h.rows.iter().all(|y| y.fixed) && !matches!(h.again, Again::Look);
        if clear {
            self.try_again(&mut h);
        } else if !h.rows.is_empty() {
            self.modal = Some(Modal::Holders(h));
        } else {
            self.say(h.note);
        }
    }

    pub fn on_ejected(&mut self, name: String, d: Drive, r: Result<(), Refusal>) {
        self.want_disks = true;
        match r {
            Ok(()) => self.say(trf!("«{name}» отключён, можно вынимать", "“{name}” is safe to remove")),
            Err(e) => {
                let rows = e.busy.unwrap_or_default();
                if !rows.is_empty() {
                    let paths = d.mounts.clone();
                    self.on_holders(paths, Again::Eject(name.clone(), d), rows);
                }
                self.err(format!("{name}: {}", e.text));
            }
        }
    }

    /// Windows не даёт удалить открытый файл: показываем, кто его открыл.
    pub fn held_after(&mut self, t: &Task) {
        if !cfg!(windows) || !matches!(t.kind, Kind::Trash | Kind::Delete) || t.items.is_empty() {
            return;
        }
        let (paths, trash) = (t.items.clone(), t.kind == Kind::Trash);
        self.bg(move |tx| {
            let rows = holders::find(&paths);
            let _ = tx.send(Msg::Holders(paths, Again::Delete { trash }, rows));
        });
    }

    /// Щелчок по строке выбирает её, а по выбранной — как Enter. Мимо окна — закрыть.
    pub fn drive_mouse(&mut self, k: MouseEventKind, at: Position) {
        if k != MouseEventKind::Down(MouseButton::Left) {
            return;
        }
        let r = self.areas.menu;
        let row = r.contains(at).then(|| (at.y - r.y) as usize + self.areas.menu_top);
        let enter = Key::new(Code::Enter);
        let Some(mut m) = self.modal.take() else { return };
        let keep = match (&mut m, row) {
            (Modal::Holders(h), Some(i)) if i < h.rows.len() => std::mem::replace(&mut h.sel, i) != i || self.holders_key(h, enter),
            (Modal::Drive(c), Some(i)) => std::mem::replace(&mut c.sel, i) != i || self.drive_key(c, enter),
            _ => true,
        };
        if keep {
            self.modal = Some(m);
        }
    }

    // ---- проверка накопителя ----

    pub fn open_drive_test(&mut self) {
        let Some(path) = self.picked_disk() else {
            return self.err(tr!("выберите диск в боковой панели (S)", "select a drive in the sidebar (S)"));
        };
        if storage::is_remote(&path) {
            return self.err(tr!("проверить можно только накопитель, подключённый к этому компьютеру", "only drives connected to this computer can be tested"));
        }
        let name = self.disk_name(&path);
        self.bg(move |tx| {
            let full = eject::find(&path).is_ok();
            let _ = tx.send(Msg::DriveAsk(Choice { name, path, full, sel: 0 }));
        });
    }

    /// `true` — окно остаётся открытым.
    pub fn drive_key(&mut self, c: &mut Choice, k: Key) -> bool {
        let n = if c.full { 2 } else { 1 };
        match k.code {
            Code::Esc | Code::Char('q') => return false,
            Code::Up | Code::Down | Code::Tab | Code::Char('j' | 'k') => c.sel = (c.sel + 1) % n,
            Code::Char(d @ '1'..='2') if (d as usize - '1' as usize) < n => {
                c.sel = d as usize - '1' as usize;
                return self.start_test(c);
            }
            Code::Enter => return self.start_test(c),
            _ => {}
        }
        true
    }

    fn start_test(&mut self, c: &Choice) -> bool {
        let t = self.submit(Job::Test(c.path.clone(), c.sel == 1));
        self.modal = Some(Modal::Task { id: t.id, scroll: 0 });
        false
    }
}

pub fn draw_holders(f: &mut Frame, a: &mut App, area: Rect, h: &Holding) {
    let p = a.pal.clone();
    let rows = h.rows.len() as u16;
    let hint = match h.again {
        Again::Look => tr!("Enter закрыть · r обновить · Esc", "Enter to close it · r refresh · Esc"),
        _ => tr!("Enter закрыть · r попробовать снова · Esc", "Enter to close it · r try again · Esc"),
    };
    let r = popup(f, area, 76, (rows + 4).min(area.height * 2 / 3).max(6), &h.title, hint, &p);
    let body = Rect { height: r.height.saturating_sub(2), ..r };
    a.areas.menu = body;
    let top = window(h.sel, body.height as usize, h.rows.len());
    a.areas.menu_top = top;
    let name = h.rows.iter().map(|x| x.name.width()).max().unwrap_or(0).clamp(8, 28) + 2;
    for (i, x) in h.rows.iter().enumerate().skip(top).take(body.height as usize) {
        let on = i == h.sel;
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        let file = x.file.as_ref().map(|f| {
            if h.paths.iter().any(|b| b == f) && f.is_dir() {
                return tr!("работает в этой папке", "is working in this folder").to_string();
            }
            let base = h.paths.iter().find_map(|b| f.strip_prefix(b).ok()).filter(|r| !r.as_os_str().is_empty()).unwrap_or(f);
            clean(&base.display().to_string())
        });
        let right = if x.fixed { tr!("закрыть нельзя", "cannot be closed").to_string() } else { file.unwrap_or_default() };
        let w = (r.width as usize).saturating_sub(name + 2);
        put(f, body, i - top, Line::from(vec![
            Span::styled(if on { "> " } else { "  " }, bg.fg(p.orange)),
            Span::styled(fit(&clean(&x.name), name), bg.fg(if x.fixed { p.muted } else { p.fg })),
            Span::styled(fit(&right, w), bg.fg(p.muted)),
        ]));
    }
    let c = if h.stubborn.is_empty() { p.muted } else { p.orange };
    put(f, r, r.height.saturating_sub(1) as usize, Line::styled(fit(&h.note, r.width as usize), Style::new().fg(c)));
}

pub fn draw_choice(f: &mut Frame, a: &mut App, area: Rect, c: &Choice) {
    let p = a.pal.clone();
    let mut v = vec![tr!("Быстро: скорость, около минуты", "Quick: speed, about a minute").to_string()];
    if c.full {
        v.push(tr!("Полностью: скорость и честный ли объём", "Full: speed and real capacity").into());
    }
    let text: Vec<(&str, bool)> = if c.full {
        vec![
            (tr!("Проверка пишет в свободное место и убирает за собой.", "The test writes to free space and cleans up."), false),
            (tr!("Полная на больших накопителях идёт часами.", "The full test takes hours on large drives."), false),
            (tr!("Если флешка поддельная, полная проверка может испортить", "If the drive is a fake, the full test can damage the files"), true),
            (tr!("файлы на ней. Сначала скопируйте их в другое место.", "already on it. Copy them somewhere else first."), true),
        ]
    } else {
        vec![(tr!("Полная проверка есть только для съёмных накопителей.", "The full test is only for removable drives."), false)]
    };
    let h = (v.len() + text.len() + 3) as u16;
    let r = popup(f, area, 62, h, &trf!("Проверка: {}", "Test: {}", clean(&c.name)), tr!("Enter начать · Esc отмена", "Enter to start · Esc to cancel"), &p);
    let body = Rect { height: v.len() as u16, ..r }.intersection(r);
    a.areas.menu = body;
    a.areas.menu_top = 0;
    list(f, body, &v, Some(c.sel), &p);
    for (i, (s, warn)) in text.into_iter().enumerate() {
        put(f, r, v.len() + 1 + i, Line::styled(s, Style::new().fg(if warn { p.orange } else { p.muted })));
    }
}

/// Сжимает весь ход проверки до ширины окна.
fn squeeze(v: &[u64], w: usize) -> Vec<u64> {
    if v.len() <= w || w == 0 {
        return v.to_vec();
    }
    (0..w).map(|i| {
        let s = &v[i * v.len() / w..((i + 1) * v.len() / w).max(i * v.len() / w + 1)];
        s.iter().sum::<u64>() / s.len() as u64
    }).collect()
}

/// Середина окна операции: скорости, карта и вывод.
pub fn draw_test(f: &mut Frame, r: Rect, t: &Task, icons: Icons, p: &Palette) {
    let x: Test = t.test.lock().unwrap().clone();
    let ascii = icons == Icons::Ascii;
    let muted = Style::new().fg(p.muted);
    for (i, (name, mean, v)) in [(tr!("Запись ", "Write  "), x.write_mean, &x.write), (tr!("Чтение ", "Read   "), x.read_mean, &x.read)].into_iter().enumerate() {
        let s = if mean > 0 { format!("{:>11}  ", per_second(mean)) } else { format!("{:>11}  ", "–") };
        let w = (r.width as usize).saturating_sub(name.width() + s.width());
        put(f, r, i, Line::from(vec![Span::styled(name, muted), Span::styled(s, Style::new().fg(p.fg).add_modifier(Modifier::BOLD)), Span::styled(graph(&squeeze(v, w), w, ascii), Style::new().fg(p.aqua))]));
    }
    let map = x.cells.iter().map(|c| match (c, ascii) {
        (Cell::Good, false) => Span::styled("■", Style::new().fg(p.green)),
        (Cell::Good, true) => Span::styled("#", Style::new().fg(p.green)),
        (Cell::Bad, false) => Span::styled("✗", Style::new().fg(p.red)),
        (Cell::Bad, true) => Span::styled("x", Style::new().fg(p.red)),
        (Cell::Written, false) => Span::styled("■", muted),
        (Cell::Written, true) => Span::styled("=", muted),
        (Cell::Empty, false) => Span::styled("□", muted),
        (Cell::Empty, true) => Span::styled(".", muted),
    });
    let mut map: Vec<Span> = map.collect();
    map.push(Span::styled(if ascii { tr!("  # цело  x испорчено", "  # good  x bad") } else { tr!("  ■ цело  ✗ испорчено", "  ■ good  ✗ bad") }, muted));
    put(f, r, 3, Line::from(map));
    let (done, all) = (t.progress.done.load(std::sync::atomic::Ordering::Relaxed), t.progress.total.load(std::sync::atomic::Ordering::Relaxed) / 2);
    let state = match t.status() {
        Status::Done if x.full => (trf!("объём честный: проверено {}, всё цело", "the capacity is real: {} checked, all good", amount(x.good)), p.green),
        Status::Done => (trf!("записано и прочитано верно: {}", "written and read back correctly: {}", amount(x.good)), p.green),
        Status::Failed(e) => (clean(e.lines().next().unwrap_or("")), p.red),
        Status::Cancelled => (tr!("прервано", "stopped").into(), p.orange),
        _ => {
            let left = t.eta().filter(|_| !t.paused()).map(|d| trf!(" · ещё {}", " · {} left", lasts(d))).unwrap_or_default();
            let s = if x.reading { trf!("проверено {} из {}", "checked {} of {}", amount(done.saturating_sub(all)), amount(all)) } else { trf!("записано {} из {}", "written {} of {}", amount(done), amount(all)) };
            (s + &left, p.fg)
        }
    };
    put(f, r, 4, Line::styled(state.0, Style::new().fg(state.1)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squeezes_long_tests() {
        assert_eq!(squeeze(&[1, 3, 5, 7], 2), [2, 6]);
        assert_eq!(squeeze(&[4, 4], 10), [4, 4]);
        assert_eq!(squeeze(&(0..1000).collect::<Vec<_>>(), 7).len(), 7);
    }
}
