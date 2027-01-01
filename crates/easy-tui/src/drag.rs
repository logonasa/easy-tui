//! Мышь и перетаскивание файлов.
//!
//! Внутри окна перетаскиванием управляет сам easy-tui — это работает в любом терминале с мышью.
//! Когда курсор уходит за край окна, а терминал знает протокол kitty, файлы передаются системе,
//! и их можно бросить в другую программу. Файлы из других программ принимаются тем же протоколом.
use easy_tui_core::{tr, trf};
#[cfg(unix)]
use crate::app::Msg;
use crate::app::{App, Focus, Modal, RunnerView, Yes};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use easy_tui_core::fsops::Conflict;
use easy_tui_core::keymap::Action;
use easy_tui_core::tasks::Job;
use ratatui::layout::{Position, Rect};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// Тащим свои файлы внутри окна.
    Inside,
    /// Свои файлы отданы системе и могут уйти в другую программу.
    Outbound,
    /// Над окном чужие файлы.
    Foreign,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    Dir(PathBuf),
    /// Вставить пути в командную строку.
    Terminal,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Target {
    pub place: Place,
    /// Что подсветить.
    pub rect: Rect,
    pub fill: bool,
}

pub struct Drag {
    pub origin: Origin,
    pub items: Vec<PathBuf>,
    pub at: Position,
    pub target: Option<Target>,
}

/// Кнопка нажата, но ещё неясно, щелчок это или начало перетаскивания.
pub struct Press {
    items: Vec<PathBuf>,
    panel: usize,
    row: usize,
    /// Щелчок по строке под курсором открывает её.
    open: bool,
    /// Щелчок по одному из выделенных файлов снимает выделение.
    reset: bool,
}

pub const DROP_CHOICES: [&str; 3] = ["Переместить", "Копировать", "Отмена"];

/// Можно ли положить `items` в `dir`: не туда же, где они лежат, и не внутрь самих себя.
pub fn allowed(items: &[PathBuf], dir: &Path) -> bool {
    !items.iter().any(|p| dir.starts_with(p)) && !(!items.is_empty() && items.iter().all(|p| p.parent() == Some(dir)))
}

pub fn title(items: &[PathBuf]) -> String {
    let n = items.first().and_then(|p| p.file_name()).map_or(tr!("файлы", "files").into(), |n| crate::preview::clean(&n.to_string_lossy()));
    if items.len() > 1 { format!("{n} (+{})", items.len() - 1) } else { n }
}

/// Уходит ли курсор за край. За краем движения могут не приходить, а быстрое перескакивает
/// последнюю ячейку, поэтому учитывается и скорость (`guess`).
fn leaving(from: Position, to: Position, screen: Rect, guess: bool) -> bool {
    let axis = |a: u16, b: u16, size: u16| {
        let (b, d) = (b as i32, b as i32 - a as i32);
        let next = if guess { b + d } else { b };
        d < 0 && next <= 0 || d > 0 && next >= size as i32 - 1
    };
    axis(from.x, to.x, screen.width) || axis(from.y, to.y, screen.height)
}

impl App {
    /// Куда попадут файлы, если отпустить кнопку в этой точке.
    fn target(&self, at: Position, items: &[PathBuf]) -> Option<Target> {
        let a = &self.areas;
        if a.runner.contains(at) {
            return self.runner.as_ref().filter(|r| r.is_alive()).map(|_| Target { place: Place::Terminal, rect: a.runner, fill: false });
        }
        let line = |r: Rect| Rect { x: r.x + 1, y: at.y, width: r.width.saturating_sub(2), height: 1 };
        let inside = |r: Rect| at.y > r.y && at.y + 1 < r.bottom();
        if let Some((i, r)) = a.panels.iter().find(|(_, r)| r.contains(at)) {
            let p = &self.panels[*i];
            if easy_tui_core::trashcan::holds(&p.path) {
                return None;
            }
            if inside(*r) && !easy_tui_core::arcfs::holds(&p.path) {
                let e = p.view.get(p.offset + (at.y - r.y - 1) as usize).map(|x| &p.entries[*x]);
                if let Some(e) = e.filter(|e| e.is_dir && allowed(items, &e.path)) {
                    return Some(Target { place: Place::Dir(e.path.clone()), rect: line(*r), fill: true });
                }
            }
            if easy_tui_core::arcfs::holds(&p.path) {
                return None; // в архив положить нельзя
            }
            return allowed(items, &p.path).then(|| Target { place: Place::Dir(p.path.clone()), rect: *r, fill: false });
        }
        if a.sidebar.contains(at) && inside(a.sidebar) {
            let row = a.side_offset + (at.y - a.sidebar.y - 1) as usize;
            let i = self.side_rows().get(row).copied().flatten()?;
            let p = self.side_items().get(i)?.1.path.clone();
            // чужие файлы в корзину не принимаем: `items` у них ещё неизвестны
            let ok = if easy_tui_core::trashcan::is_root(&p) { !items.is_empty() } else { allowed(items, &p) };
            return ok.then(|| Target { place: Place::Dir(p), rect: line(a.sidebar), fill: true });
        }
        None
    }

    fn drag_to(&mut self, at: Position) {
        if let Some(mut d) = self.drag.take() {
            d.at = at;
            d.target = self.target(at, &d.items);
            self.drag = Some(d);
        }
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        let at = Position::new(m.column, m.row);
        if self.modal.is_some() {
            self.resizing = false;
            self.modal_mouse(m.kind, at);
            return;
        }
        if self.editor.is_some() && !self.resizing && !self.on_edge(m.kind, at) {
            return self.editor_mouse(m.kind, at);
        }
        if self.preview_mouse(m.kind, at) || self.select_text(m.kind, at) {
            return;
        }
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.press(at),
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.drag.is_none() {
                    if let Some(p) = self.press.take() {
                        self.drag = Some(Drag { origin: Origin::Inside, items: p.items, at: self.press_at, target: None });
                    }
                }
                let Some(d) = self.drag.as_ref().filter(|d| d.origin == Origin::Inside) else { return };
                let from = d.at;
                self.drag_to(at);
                // над каталогом скорость не в счёт: скорее всего, бросают именно в него
                let guess = !self.drag.as_ref().and_then(|d| d.target.as_ref()).is_some_and(|t| t.fill);
                let inside = self.drag.as_ref().is_some_and(|d| d.items.iter().any(|p| easy_tui_core::arcfs::is_inside(p)));
                let out = self.dnd_ready && !inside && leaving(from, at, self.areas.screen, guess);
                if out {
                    self.send_outside();
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.dnd_ready = false;
                if self.drag.as_ref().is_some_and(|d| d.origin == Origin::Inside) {
                    self.drag_to(at);
                    if let Some(d) = self.drag.take() {
                        self.drop_own(d, m.modifiers.contains(KeyModifiers::CONTROL));
                    }
                } else if let Some(p) = self.press.take() {
                    if p.reset {
                        let clear = self.set.config.clear_selection_on_move;
                        self.panels[p.panel].go(p.row, clear);
                    } else if p.open && self.panel().cursor == p.row {
                        self.act(Action::Open);
                    }
                }
            }
            MouseEventKind::ScrollUp => self.wheel(at, false),
            MouseEventKind::ScrollDown => self.wheel(at, true),
            _ => {}
        }
        if self.drag.is_some() {
            self.drag_to(at); // список под курсором мог прокрутиться
        }
    }

    /// Нажали на границу превью.
    fn on_edge(&self, k: MouseEventKind, at: Position) -> bool {
        let r = self.areas.preview;
        let edge = r.width > 0 && !self.preview_big && (r.top()..r.bottom()).contains(&at.y) && (at.x == r.x || at.x + 1 == r.x);
        edge && k == MouseEventKind::Down(MouseButton::Left)
    }

    /// Граница превью и выделение текста в нём. `true` — событие обработано.
    fn preview_mouse(&mut self, k: MouseEventKind, at: Position) -> bool {
        let r = self.areas.preview;
        if self.resizing {
            match k {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.resize_preview(self.areas.top.right().saturating_sub(at.x));
                    return true;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.resizing = false;
                    self.save_layout();
                    return true;
                }
                // отпускание кнопки могло прийтись на другое окно
                MouseEventKind::Down(_) => self.resizing = false,
                _ => return true,
            }
        }
        if self.on_edge(k, at) {
            self.press = None;
            self.drag = None;
            self.resizing = true;
            return true;
        }
        let r = r.inner(ratatui::layout::Margin::new(1, 1));
        let Some(p) = self.preview.clone().filter(|_| r.width > 0 && r.height > 0) else { return false };
        let point = |a: &App| {
            let row = a.preview_scroll + (at.y.clamp(r.y, r.bottom() - 1) - r.y) as usize;
            (row.min(p.lines.len().saturating_sub(1)), at.x.clamp(r.x, r.right() - 1) - r.x)
        };
        match k {
            MouseEventKind::Down(MouseButton::Left) if r.contains(at) && self.preview_ready() => {
                let to = point(self);
                self.preview_sel.press(&mut &*p, to);
                // встроенный терминал и список файлов это нажатие не касается
                self.press = None;
                if let Some(rn) = &mut self.runner {
                    rn.sel.range = None;
                }
                true
            }
            MouseEventKind::Down(_) => {
                self.preview_sel.range = None;
                false
            }
            _ if self.preview_sel.from.is_none() => false,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                // за верхним или нижним краем текст прокручивается сам
                let up = k == MouseEventKind::ScrollUp || at.y < r.y;
                if up || k == MouseEventKind::ScrollDown || at.y >= r.bottom() {
                    let max = p.lines.len().saturating_sub(r.height as usize);
                    self.preview_scroll = self.preview_scroll.saturating_add_signed(if up { -3 } else { 3 }).min(max);
                }
                let to = point(self);
                self.preview_sel.drag(to);
                true
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(s) = self.preview_sel.release(&mut &*p) {
                    self.copy_selected(&s);
                }
                true
            }
            _ => false,
        }
    }

    pub fn copy_selected(&mut self, s: &str) {
        let n = s.lines().count();
        self.copy_text(s, &if n > 1 { trf!("скопировано строк: {n}", "lines copied: {n}") } else { tr!("скопировано", "copied").into() });
    }

    /// Выделение текста во встроенном терминале. `true` — событие обработано.
    fn select_text(&mut self, k: MouseEventKind, at: Position) -> bool {
        let r = self.areas.runner.inner(ratatui::layout::Margin::new(1, 1));
        let Some(rn) = self.runner.as_mut().filter(|_| r.width > 0 && r.height > 0) else { return false };
        let cell = (at.y.clamp(r.y, r.bottom() - 1) - r.y, at.x.clamp(r.x, r.right() - 1) - r.x);
        match k {
            MouseEventKind::Down(MouseButton::Left) if r.contains(at) => {
                rn.select(cell, true);
                false // нажатие ещё и переводит сюда фокус
            }
            MouseEventKind::Down(_) => {
                rn.sel.range = None;
                false
            }
            _ if rn.sel.from.is_none() => false,
            MouseEventKind::Drag(MouseButton::Left) => {
                // за верхним или нижним краем текст прокручивается сам
                if at.y < r.y || at.y >= r.bottom() {
                    rn.scroll(at.y < r.y);
                }
                rn.select(cell, false);
                true
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                rn.scroll(k == MouseEventKind::ScrollUp);
                rn.select(cell, false);
                true
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(s) = rn.select_end() {
                    self.copy_selected(&s);
                }
                true
            }
            _ => false,
        }
    }

    fn wheel(&mut self, at: Position, down: bool) {
        let a = &self.areas;
        if a.player.all.contains(at) {
            self.wheel_player(at, down);
        } else if a.runner.contains(at) {
            if let Some(r) = &self.runner {
                r.scroll(!down);
            }
        } else if a.preview.contains(at) {
            let by = (a.preview.height as isize / 2).max(1);
            self.scroll_preview(if down { by } else { -by });
        } else if let Some(i) = a.panels.iter().find(|(_, r)| r.contains(at)).map(|x| x.0) {
            let clear = self.set.config.clear_selection_on_move;
            if self.drag.is_none() {
                self.active = i;
                self.focus = Focus::Files;
            }
            self.panels[i].by(if down { 3 } else { -3 }, clear);
        }
    }

    fn press(&mut self, at: Position) {
        self.press = None;
        self.drag = None;
        self.dnd_ready = false;
        self.press_at = at;
        let a = self.areas.clone();
        if a.player.all.contains(at) {
            self.press_player(at);
        } else if a.runner.contains(at) {
            self.focus = Focus::Runner;
        } else if let Some((i, r)) = a.panels.iter().find(|(_, r)| r.contains(at)) {
            self.active = *i;
            self.focus = Focus::Files;
            if at.y == r.y || at.y + 1 >= r.bottom() {
                return;
            }
            let clear = self.set.config.clear_selection_on_move;
            let p = &mut self.panels[*i];
            let row = p.offset + (at.y - r.y - 1) as usize;
            let Some(path) = p.view.get(row).map(|x| p.entries[*x].path.clone()) else { return };
            let open = row == p.cursor;
            // нажатие на выделенный файл не снимает выделение: возможно, сейчас потащат всю группу
            let reset = p.sel.contains(&path);
            let items = if reset {
                p.targets()
            } else {
                if !open {
                    p.go(row, clear);
                }
                vec![path]
            };
            if easy_tui_core::trashcan::is_root(&p.path) {
                return; // щелчок не должен возвращать файл, а имя в корзине не настоящее — тащить нечего
            }
            self.press = Some(Press { items, panel: *i, row, open, reset });
        } else if a.processes.contains(at) {
            self.press_task(at);
            if self.modal.is_none() {
                self.focus = Focus::Processes;
            }
        } else if a.clipboard.contains(at) {
            self.focus = Focus::Clipboard;
        } else if a.sidebar.contains(at) {
            let line = a.side_offset + at.y.saturating_sub(a.sidebar.y + 1) as usize;
            if let Some(Some(i)) = self.side_rows().get(line) {
                self.side = *i;
                self.focus = Focus::Sidebar;
                self.act(Action::Open);
            }
        }
    }

    /// Свои файлы отпущены над окном.
    fn drop_own(&mut self, d: Drag, copy: bool) {
        // из архива файлы только копируются
        let inside = d.items.iter().any(|p| easy_tui_core::arcfs::is_inside(p));
        let copy = copy || inside || d.items.iter().any(|p| easy_tui_core::trashcan::holds(p));
        match d.target.map(|t| t.place) {
            Some(Place::Terminal) if inside => self.say(tr!("терминал не видит файлов внутри архива: сначала скопируйте их", "the terminal cannot see files inside an archive: copy them out first")),
            Some(Place::Terminal) => self.type_paths(&d.items),
            Some(Place::Dir(dest)) if easy_tui_core::trashcan::is_root(&dest) => self.drop_to_trash(d.items),
            Some(Place::Dir(dest)) => {
                let how = if copy { "copy" } else { self.set.config.drop_action.as_str() };
                match how {
                    "move" => self.put(d.items, dest, true),
                    "copy" => self.put(d.items, dest, false),
                    _ => self.modal = Some(Modal::Drop { items: d.items, dest, sel: 0, at: d.at }),
                }
            }
            None => {}
        }
    }

    fn put(&mut self, items: Vec<PathBuf>, dest: PathBuf, cut: bool) {
        self.pm().sel.clear();
        // чужие файлы не затираем: при совпадении имён добавится `_1`
        self.submit(Job::Paste { items, dest, cut, policy: Conflict::Rename, plan: None });
    }

    fn type_paths(&mut self, items: &[PathBuf]) {
        if let Some(r) = &self.runner {
            // перевод строки в имени запустил бы команду
            let v: Vec<String> = items
                .iter()
                .map(|p| p.display().to_string())
                .filter(|s| !s.contains(|c: char| c.is_control()))
                .map(|s| crate::runner::quote(&s) + " ")
                .collect();
            r.paste(&v.concat());
            self.focus = Focus::Runner;
        }
    }

    /// Выбор в меню после отпускания.
    pub fn choose_drop(&mut self, items: Vec<PathBuf>, dest: PathBuf, sel: usize) {
        if sel < 2 {
            self.put(items, dest, sel == 0);
        }
    }

    fn modal_mouse(&mut self, k: MouseEventKind, at: Position) {
        if matches!(self.modal, Some(Modal::Tool(_))) {
            return self.tool_mouse(k, at);
        }
        match &self.modal {
            Some(Modal::Help(_)) => return self.help_mouse(k, at),
            Some(Modal::Frequent(_)) => return self.frequent_mouse(k, at),
            Some(Modal::Diff(_)) => return self.diff_mouse(k),
            Some(Modal::Versions(_)) => return self.versions_mouse(k, at),
            Some(Modal::Grep(_)) => return self.grep_mouse(k, at),
            Some(Modal::Convert(_)) => return self.convert_mouse(k, at),
            Some(Modal::Seek(_)) => return self.seek_mouse(k, at),
            Some(Modal::Replace(_)) => return self.replace_mouse(k, at),
            Some(Modal::Renames(_)) => return self.renames_mouse(k, at),
            Some(Modal::Limit(_)) => return self.limit_mouse(k, at),
            Some(Modal::Holders(_) | Modal::Drive(_)) => return self.drive_mouse(k, at),
            Some(Modal::Task { .. }) => {
                if k == MouseEventKind::Down(MouseButton::Left) {
                    self.press_task(at);
                }
                return;
            }
            _ => {}
        }
        let r = self.areas.menu;
        let hit = r.contains(at).then(|| (at.y - r.y) as usize).filter(|i| *i < DROP_CHOICES.len());
        if let Some(Modal::Archive { sel, path }) = &mut self.modal {
            match (k, hit) {
                (MouseEventKind::Moved, Some(i)) => *sel = i,
                (MouseEventKind::Down(MouseButton::Left), hit) => {
                    let path = path.clone();
                    self.modal = None;
                    if let Some(i) = hit {
                        self.choose_archive(path, i);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(Modal::Drop { sel, .. }) = &mut self.modal else { return };
        match (k, hit) {
            (MouseEventKind::Moved, Some(i)) => *sel = i,
            (MouseEventKind::Down(MouseButton::Left), hit) => {
                if let (Some(i), Some(Modal::Drop { items, dest, .. })) = (hit, self.modal.take()) {
                    self.choose_drop(items, dest, i);
                }
            }
            _ => {}
        }
    }

    /// `Esc`: отменяет перетаскивание или приём файлов.
    pub fn cancel_drag(&mut self) -> bool {
        self.press = None;
        if self.drag.as_ref().is_some_and(|d| d.origin == Origin::Inside) {
            self.drag = None;
            return true;
        }
        #[cfg(unix)]
        if self.serving.is_some() || self.drag.as_ref().is_some_and(|d| d.origin == Origin::Outbound) {
            // если файл уже идёт, поток отдачи прервёт его сам, между кусками
            if self.serving.as_ref().is_none_or(|s| !s.2.load(Ordering::Acquire)) {
                crate::dnd::abort(&mut crate::dnd::tty());
            }
            self.end_outbound();
            self.say(tr!("отдача файлов отменена", "sending files cancelled"));
            return true;
        }
        if self.receiving.take().is_some() {
            self.say(tr!("приём файлов отменён", "receiving files cancelled"));
            return true;
        }
        false
    }

    pub fn on_dropped(&mut self, dest: PathBuf, items: Vec<PathBuf>, staging: Option<PathBuf>) {
        self.receiving = None;
        self.status = None;
        let cut = staging.is_some();
        let t = self.submit(Job::Paste { items, dest, cut, policy: Conflict::Rename, plan: None });
        if let Some(s) = staging {
            self.staging.push((t.id, s));
        }
    }

    #[cfg(not(unix))]
    fn send_outside(&mut self) {}

    /// Курсор уходит из окна: дальше файлы ведёт система.
    #[cfg(unix)]
    fn send_outside(&mut self) {
        self.dnd_ready = false;
        if let Some(d) = &mut self.drag {
            crate::dnd::start(&d.items, &title(&d.items));
            d.origin = Origin::Outbound;
            d.target = None;
        }
    }

    #[cfg(unix)]
    pub fn on_dnd(&mut self, p: crate::term_input::Packet) {
        use crate::dnd;
        let at = || Position::new(p.num('x').max(0) as u16, p.num('y').max(0) as u16);
        match p.kind {
            // пользователь начал тянуть: отдать файлы можно до отпускания кнопки
            'o' => self.dnd_ready = true,
            'm' if p.num('x') < 0 => match self.drag.as_mut() {
                Some(d) if d.origin == Origin::Outbound => d.target = None,
                _ => self.drag = None,
            },
            'm' | 'M' => {
                let own = self.drag.as_ref().is_some_and(|d| d.origin == Origin::Outbound);
                if !own && self.drag.as_ref().is_none_or(|d| d.origin != Origin::Foreign) {
                    self.press = None;
                    self.drag = Some(Drag { origin: Origin::Foreign, items: vec![], at: at(), target: None });
                }
                let files = p.data.is_empty() || dnd::has_files(&p.data);
                if files && self.modal.is_none() && self.receiving.is_none() {
                    self.drag_to(at());
                } else if let Some(d) = &mut self.drag {
                    d.target = None;
                }
                if p.kind == 'M' {
                    self.dropped(own, dnd::uri_index(&p.data));
                } else {
                    let ok = self.drag.as_ref().is_some_and(|d| d.target.is_some());
                    // копию предпочитаем всегда; перенос — если источник ничего другого не разрешил
                    dnd::answer(ok, if p.num('o') == 2 { 2 } else { 1 });
                }
            }
            'r' | 'R' => {
                if let Some(tx) = &self.receiving {
                    let _ = tx.send(p);
                }
            }
            'e' => match p.num('x') {
                4 => {
                    if self.serving.is_some() && p.num('y') == 0 {
                        self.say(tr!("файлы отданы", "files sent"));
                    }
                    self.end_outbound();
                }
                5 => {
                    if let Some(d) = self.drag.as_ref().filter(|d| d.origin == Origin::Outbound) {
                        dnd::serve_list(&d.items);
                    }
                }
                _ => {}
            },
            'E' if p.data != b"OK" => {
                if self.drag.as_ref().is_some_and(|d| d.origin == Origin::Outbound) {
                    self.end_outbound();
                    self.err(trf!("перетаскивание не удалось: {}", "drag and drop failed: {}", crate::preview::clean(&String::from_utf8_lossy(&p.data))));
                }
            }
            'k' => {
                let Some(d) = self.drag.as_ref().filter(|d| d.origin == Origin::Outbound) else { return };
                let q = self.serving.get_or_insert_with(|| {
                    let (tx, rx) = std::sync::mpsc::channel::<i64>();
                    let cancel = easy_tui_core::CancellationToken::new();
                    let busy = Arc::new(AtomicBool::new(true));
                    let (items, c, out, b) = (d.items.clone(), cancel.clone(), self.tx.clone(), busy.clone());
                    // один поток на всё перетаскивание: ответы не должны перемешаться
                    std::thread::spawn(move || {
                        let mut to = dnd::tty();
                        for n in rx {
                            b.store(true, Ordering::Release);
                            if let Err(e) = dnd::serve(&items, n, &mut to, &c) {
                                if !c.is_cancelled() {
                                    let _ = out.send(Msg::Did(Err(trf!("перетаскивание: {e:#}", "drag and drop: {e:#}"))));
                                }
                                return;
                            }
                            b.store(false, Ordering::Release);
                        }
                    });
                    (tx, cancel, busy)
                });
                let _ = q.0.send(p.num('x'));
                self.say(tr!("отдача файлов · Esc — отменить", "sending files · Esc to cancel"));
            }
            _ => {}
        }
    }

    #[cfg(unix)]
    fn end_outbound(&mut self) {
        if self.drag.as_ref().is_some_and(|d| d.origin == Origin::Outbound) {
            self.drag = None;
        }
        if let Some((_, c, _)) = self.serving.take() {
            c.cancel();
        }
    }

    /// Файлы брошены на окно через систему.
    #[cfg(unix)]
    fn dropped(&mut self, own: bool, idx: Option<usize>) {
        use crate::dnd;
        let Some(d) = self.drag.take() else { return dnd::finish(0) };
        if own {
            // свои же файлы вернулись: данные запрашивать незачем
            dnd::finish(0);
            self.drop_own(d, false);
            return;
        }
        let (Some(t), Some(idx)) = (d.target, idx) else { return dnd::finish(0) };
        let (tx, rx) = std::sync::mpsc::channel();
        self.receiving = Some(tx);
        let out = self.tx.clone();
        let cwd = self.cwd();
        let ask = self.set.config.confirm_remote_drop;
        self.receiver = Some(std::thread::spawn(move || {
            let start = std::cell::Cell::new(std::time::Instant::now());
            let progress = |n| {
                use easy_tui_core::entry::human_size;
                let speed = human_size((n as f64 / start.get().elapsed().as_secs_f64().max(0.1)) as u64);
                // Esc обещать нельзя: он дойдёт только после самих файлов
                let s = trf!("приём файлов: {}, {speed}/с · клавиши заработают после приёма", "receiving files: {}, {speed}/s · keys will work again when done", human_size(n));
                let _ = out.send(Msg::Say(s));
            };
            let confirm = |names| {
                let (tx, rx) = std::sync::mpsc::channel();
                let ok = !ask || out.send(Msg::AskReceive(names, tx)).is_ok() && rx.recv().unwrap_or(false);
                start.set(std::time::Instant::now());
                ok
            };
            let (dest, term) = match t.place {
                Place::Dir(p) => (p, false),
                Place::Terminal => (cwd, true),
            };
            let r = dnd::receive(idx, &dest, &rx, dnd::tty(), &confirm, &progress);
            let _ = out.send(match r {
                Ok(r) if term && r.staging.is_none() => Msg::TypePaths(r.items),
                Ok(r) => Msg::Dropped { dest, items: r.items, staging: r.staging },
                Err(e) => Msg::DropFailed(format!("{e:#}")),
            });
        }));
    }

    /// Файлы лежат на другой машине. Спросить нужно сейчас: потом нажатия клавиш застрянут за данными.
    pub fn ask_receive(&mut self, names: Vec<String>, reply: std::sync::mpsc::Sender<bool>) {
        let n = names.len();
        let mut lines: Vec<String> = names.into_iter().take(5).collect();
        if n > 5 {
            lines.push(trf!("… и ещё {}", "… and {} more", n - 5));
        }
        lines.extend(
            [
                "",
                tr!("Содержимое пойдёт через терминал. До конца приёма клавиши", "The contents will come through the terminal. Keys will not"),
                tr!("не работают, прервать можно, только закрыв вкладку.", "work until it is done; only closing the tab stops it."),
                tr!("Большие файлы лучше передавать через scp.", "Use scp for large files."),
            ]
            .map(String::from),
        );
        self.modal = Some(Modal::Confirm { title: trf!("Принять с другой машины: {n}", "Receive from another machine: {n}"), lines, yes: Yes::Receive(reply) });
    }

    pub fn paths_to_terminal(&mut self, items: Vec<PathBuf>) {
        self.receiving = None;
        if self.runner_view != RunnerView::Hidden {
            self.type_paths(&items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_files_may_go() {
        let v = |l: &[&str]| l.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert!(!allowed(&v(&["/a/x", "/a/y"]), Path::new("/a")), "уже там");
        assert!(allowed(&v(&["/a/x", "/b/y"]), Path::new("/a")));
        assert!(!allowed(&v(&["/a/x"]), Path::new("/a/x")));
        assert!(!allowed(&v(&["/a/x"]), Path::new("/a/x/sub")));
        assert!(allowed(&v(&["/a/x"]), Path::new("/a/xy")));
        assert!(allowed(&[], Path::new("/a")), "чужие файлы");
    }

    #[test]
    fn window_edge() {
        let s = Rect::new(0, 0, 100, 40);
        let p = Position::new;
        assert!(leaving(p(97, 10), p(99, 10), s, false));
        assert!(leaving(p(80, 10), p(91, 10), s, true), "быстрое движение");
        assert!(!leaving(p(80, 10), p(91, 10), s, false));
        assert!(leaving(p(5, 2), p(5, 0), s, false));
        assert!(!leaving(p(50, 10), p(55, 12), s, true));
        assert!(!leaving(p(99, 10), p(97, 10), s, true), "движение внутрь");
        assert!(!leaving(p(99, 10), p(99, 11), s, true), "вдоль края");
    }
}
