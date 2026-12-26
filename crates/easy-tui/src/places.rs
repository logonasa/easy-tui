//! Частые папки (`g f`) и панели, с которых программа начнёт в следующий раз.
use crate::app::{App, Focus, Modal, Msg};
use crate::edit::Edit;
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::folders::{self, Folder};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::session::{self, Session, Tab};
use easy_tui_core::{arcfs, storage, undo};
use ratatui::layout::{Position, Rect};
use std::path::PathBuf;

pub struct Frequent {
    pub edit: Edit,
    all: Vec<Folder>,
    pub shown: Vec<PathBuf>,
    pub sel: usize,
    pub top: usize,
    pub busy: bool,
    pub body: Rect,
    gen: u64,
    here: PathBuf,
}

impl Frequent {
    fn find(&mut self) {
        self.shown = folders::search(&self.all, &self.edit.get(), undo::now());
        // в открытую папку переходить незачем
        self.shown.retain(|p| *p != self.here);
        self.sel = 0;
    }
    fn by(&mut self, d: isize) {
        self.sel = self.sel.saturating_add_signed(d).min(self.shown.len().saturating_sub(1));
    }
}

/// Папка отключённого хранилища или вынутой флешки.
fn there(p: &std::path::Path) -> bool {
    if storage::is_remote(p) {
        let root = storage::root();
        let name = p.strip_prefix(&root).ok().and_then(|r| r.components().next());
        return name.is_some_and(|n| storage::is_mounted(&root.join(n))) && p.is_dir();
    }
    p.is_dir()
}

/// Панели прошлого запуска, которые ещё можно открыть.
pub fn last_panels() -> Session {
    let Some(f) = session::default_file() else { return Session::default() };
    let mut s = Session::load(&f);
    let active = s.tabs.get(s.active).cloned();
    // остальное проверяется в фоне: сетевой диск может зависнуть
    s.tabs.retain(|t| !storage::is_remote(&t.path) || there(&t.path));
    s.active = active.and_then(|a| s.tabs.iter().position(|t| *t == a)).unwrap_or(0);
    s
}

impl App {
    pub fn open_frequent(&mut self) {
        self.gen += 1;
        let (gen, here) = (self.gen, self.cwd());
        self.modal = Some(Modal::Frequent(Box::new(Frequent {
            edit: Edit::default(),
            all: vec![],
            shown: vec![],
            sel: 0,
            top: 0,
            busy: true,
            body: Rect::default(),
            gen,
            here,
        })));
        self.bg(move |tx| {
            let mut v = folders::default_file().map(|f| folders::read(&f)).unwrap_or_default();
            v.retain(|f| there(&f.path));
            let _ = tx.send(Msg::Folders(gen, v));
        });
    }

    pub fn on_folders(&mut self, gen: u64, v: Vec<Folder>) {
        if let Some(Modal::Frequent(w)) = &mut self.modal {
            if w.gen == gen {
                (w.all, w.busy) = (v, false);
                w.find();
            }
        }
    }

    pub fn frequent_changed(&mut self) {
        if let Some(Modal::Frequent(w)) = &mut self.modal {
            w.find();
        }
    }

    /// `false` — окно закрыть.
    pub fn frequent_key(&mut self, w: &mut Frequent, raw: Key, k: Key) -> bool {
        match k.code {
            Code::Up => w.by(-1),
            Code::Down | Code::Tab => w.by(1),
            Code::PageUp => w.by(-10),
            Code::PageDown => w.by(10),
            Code::Enter => {
                if let Some(p) = w.shown.get(w.sel).cloned() {
                    self.focus = Focus::Files;
                    self.cd(p, None);
                    return false;
                }
            }
            Code::Delete => {
                if let Some(p) = w.shown.get(w.sel).cloned() {
                    w.shown.remove(w.sel);
                    w.all.retain(|f| f.path != p);
                    w.by(0);
                    self.bg(move |_| {
                        if let Some(f) = folders::default_file() {
                            folders::forget(&f, &p);
                        }
                    });
                }
            }
            _ => {
                let was = w.edit.get();
                w.edit.key(raw);
                if w.edit.get() != was {
                    w.find();
                }
            }
        }
        true
    }

    pub fn frequent_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Frequent(w)) = &mut self.modal else { return };
        match k {
            MouseEventKind::ScrollUp => w.by(-3),
            MouseEventKind::ScrollDown => w.by(3),
            MouseEventKind::Down(MouseButton::Left) if w.body.contains(at) => {
                if let Some(p) = w.shown.get(w.top + (at.y - w.body.y) as usize).cloned() {
                    self.modal = None;
                    self.focus = Focus::Files;
                    self.cd(p, None);
                }
            }
            _ => {}
        }
    }

    /// Раз в секунду. Папка засчитывается, если в ней задержались, а не прошли насквозь.
    pub fn count_visit(&mut self) {
        let p = self.cwd();
        if self.stay.0 != p {
            self.stay = (p, 0);
            return;
        }
        self.stay.1 = self.stay.1.saturating_add(1);
        if self.stay.1 == 2 && !arcfs::holds(&p) {
            self.bg(move |_| {
                if let Some(f) = folders::default_file() {
                    folders::visit(&f, &p);
                }
            });
        }
    }

    fn session(&self) -> Session {
        let tab = |p: &crate::panel::Panel| {
            let (path, file) = match arcfs::outer(&p.path) {
                // архив в следующий раз не открываем, а встаём на него
                Some(a) => (a.parent().unwrap_or(&a).to_path_buf(), Some(a)),
                None => (p.path.clone(), p.focus.clone().or_else(|| p.current().map(|e| e.path.clone()))),
            };
            Tab { path, file, sort: p.sort.by, invert: p.sort.invert, hidden: p.show_hidden }
        };
        Session { tabs: self.panels.iter().map(tab).collect(), active: self.active }
    }

    /// `now` — выходим, ждать фоновой записи некому.
    pub fn save_session(&mut self, now: bool) {
        let s = self.session();
        if !self.keep_session || s == self.saved_session {
            return;
        }
        self.saved_session = s.clone();
        let save = move || {
            if let Some(f) = session::default_file() {
                let _ = s.save(&f);
            }
        };
        if now {
            save();
        } else {
            self.bg(move |_| save());
        }
    }
}
