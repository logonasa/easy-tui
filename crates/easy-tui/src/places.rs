//! Частые папки (`g f`) и панели, с которых программа начнёт в следующий раз.
use crate::app::{App, Focus, Modal, Msg, Yes};
use crate::edit::Edit;
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::eject::{self, Drive};
use easy_tui_core::folders::{self, Folder};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::session::{self, Session, Tab};
use easy_tui_core::{arcfs, storage, tr, trashcan, trf, undo};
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
        if self.stay.1 == 2 && !arcfs::holds(&p) && !trashcan::holds(&p) {
            self.bg(move |_| {
                if let Some(f) = folders::default_file() {
                    folders::visit(&f, &p);
                }
            });
        }
    }

    // ---- извлечение дисков ----

    /// Диск, выбранный в боковой панели, или тот, где открыта текущая папка.
    pub fn open_eject(&mut self) {
        let here = self.real_cwd();
        let picked = if self.focus == Focus::Sidebar {
            self.side_items().get(self.side).map(|(_, p)| p.path.clone()).filter(|p| self.disks.iter().any(|d| d.path == *p))
        } else {
            self.disks.iter().filter(|d| here.starts_with(&d.path)).max_by_key(|d| d.path.components().count()).map(|d| d.path.clone())
        };
        let Some(p) = picked else {
            return self.err(tr!("выберите диск в боковой панели (S)", "select a drive in the sidebar (S)"));
        };
        if storage::is_remote(&p) {
            return self.err(tr!("это хранилище: отключить его можно в окне g s клавишей x", "this is a storage connection: press x in the g s window to disconnect it"));
        }
        if self.tasks.active() > 0 {
            return self.err(tr!("сначала дождитесь операций с файлами в окне Processes", "wait for the operations in the Processes window first"));
        }
        let name = self.disk_name(&p);
        self.bg(move |tx| {
            let _ = tx.send(Msg::EjectAsk(eject::find(&p).map(|d| (name, d))));
        });
    }

    fn disk_name(&self, p: &std::path::Path) -> String {
        self.disks.iter().find(|d| d.path == p).map_or_else(|| p.display().to_string(), |d| d.name.clone())
    }

    pub fn ask_eject(&mut self, r: Result<(String, Drive), String>) {
        let (name, d) = match r {
            Ok(x) if self.modal.is_none() => x,
            Ok(_) => return,
            Err(e) => return self.err(e),
        };
        let mut lines = vec![];
        if !d.model.is_empty() {
            lines.push(trf!("Устройство: {}", "Device: {}", d.model));
        }
        // разделы одной флешки выглядят как разные диски
        let rest: Vec<String> = d.mounts.iter().map(|m| self.disk_name(m)).filter(|n| *n != name).collect();
        if !rest.is_empty() {
            lines.push(trf!("На нём же, отключится вместе: {}", "On the same device, ejected too: {}", rest.join(", ")));
        }
        let title = trf!("Точно хотите извлечь «{name}»?", "Eject “{name}”?");
        self.modal = Some(Modal::Confirm { title, lines, yes: Yes::Eject(name, d) });
    }

    pub fn do_eject(&mut self, name: String, d: Drive) {
        if self.tasks.active() > 0 {
            return self.err(tr!("сначала дождитесь операций с файлами в окне Processes", "wait for the operations in the Processes window first"));
        }
        let on = |p: &std::path::Path| d.mounts.iter().any(|m| p.starts_with(m));
        // всё своё с диска убираем, иначе он занят нами же
        let home = easy_tui_core::places::home();
        for i in 0..self.panels.len() {
            if on(&self.panels[i].path) {
                self.load(i, home.clone(), None);
            }
        }
        if std::env::current_dir().is_ok_and(|c| on(&c)) {
            let _ = std::env::set_current_dir(&home);
        }
        self.drop_preview();
        self.say(trf!("извлекаю «{name}»…", "ejecting “{name}”…"));
        self.bg(move |tx| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let r = eject::eject(&d);
            let _ = tx.send(Msg::Ejected(name, r));
        });
    }

    pub fn on_ejected(&mut self, name: String, r: Result<(), String>) {
        self.want_disks = true;
        match r {
            Ok(()) => self.say(trf!("«{name}» отключён, можно вынимать", "“{name}” is safe to remove")),
            Err(e) => self.err(format!("{name}: {e}")),
        }
    }

    fn session(&self) -> Session {
        let tab = |p: &crate::panel::Panel| {
            let (path, file) = match arcfs::outer(&p.path) {
                // архив в следующий раз не открываем, а встаём на него
                Some(a) => (a.parent().unwrap_or(&a).to_path_buf(), Some(a)),
                None if trashcan::holds(&p.path) => (easy_tui_core::places::home(), None),
                None => (p.path.clone(), p.focus.clone().or_else(|| p.current().map(|e| e.path.clone()))),
            };
            Tab { path, file, sort: p.sort_before.unwrap_or(p.sort).by, invert: p.sort_before.unwrap_or(p.sort).invert, hidden: p.show_hidden }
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
