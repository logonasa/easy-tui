//! Корзина в панели: вернуть, удалить навсегда, очистить.
use crate::app::{App, Modal, Msg, Purpose, Yes};
use crate::edit::Edit;
use easy_tui_core::entry::{Entry, Sort, SortBy};
use easy_tui_core::keymap::Action;
use easy_tui_core::places::{self, Place};
use easy_tui_core::tasks::Job;
use easy_tui_core::{storage, tr, trashcan, trf};
use std::path::{Path, PathBuf};

pub fn name_of(p: &Path) -> String {
    let own = || p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
    trashcan::item(p).filter(|i| i.real == p).map_or_else(own, |i| i.name.to_string_lossy().into_owned())
}

/// Путь для заголовков и строки состояния.
pub fn shown(p: &Path) -> String {
    trashcan::shown(p).unwrap_or_else(|| p.display().to_string())
}

/// Что не имеет смысла внутри папки, лежащей в корзине, и что — в самой корзине.
fn allowed(a: Action, root: bool) -> bool {
    use Action::*;
    let inside = matches!(
        a,
        Cut | PasteOver | PasteNew | Create | Rename | Trash | Delete | Compress | Extract | Edit | Fzf | ContentSearch | Replace | Where | RenameMany | DiskUsage | Checksums | SyncPanels | Duplicates | Permissions | WhoHolds | DriveTest | Versions | Snapshot | Tidy | Convert | Pin
    );
    !inside && !(root && matches!(a, Copy | CopyPath | Diff | FollowLink))
}

impl App {
    /// `true` — в корзине у действия свой смысл или его здесь нет.
    pub fn act_in_trash(&mut self, a: Action) -> bool {
        let here = self.cwd();
        if !trashcan::holds(&here) {
            if a == Action::EmptyTrash {
                self.say(tr!("очистить корзину можно из неё самой: g t", "open the trash first to empty it: g t"));
                return true;
            }
            return false;
        }
        let root = trashcan::is_root(&here);
        match a {
            Action::Open if root => self.restore(),
            Action::Delete if root => {
                let v = self.panel().targets();
                self.ask_purge(v, false);
            }
            Action::EmptyTrash => {
                if root {
                    let v = self.panel().entries.iter().map(|e| e.path.clone()).collect();
                    self.ask_purge(v, true);
                } else {
                    self.cd(trashcan::root().into(), None);
                }
            }
            Action::Parent if root => {
                let back = self.history.last().cloned().unwrap_or_else(places::home);
                self.cd(back, None);
            }
            Action::Parent if trashcan::item(&here).is_some_and(|i| i.real == here) => self.cd(trashcan::root().into(), Some(here)),
            _ if allowed(a, root) => return false,
            _ if root => self.say(tr!("в корзине: Enter — вернуть, D — удалить навсегда, C — очистить", "in the trash: Enter to restore, D to delete, C to empty")),
            _ => self.say(tr!("это папка в корзине: её можно смотреть и копировать из неё; вернуть целиком — ← и Enter", "this folder is in the trash: you can view it and copy from it; press ← and Enter to restore it")),
        }
        true
    }

    fn restore(&mut self) {
        let v = self.panel().targets();
        if v.is_empty() {
            return;
        }
        let (known, lost): (Vec<PathBuf>, Vec<PathBuf>) = v.into_iter().partition(|p| trashcan::item(p).is_some_and(|i| i.from.is_some()));
        self.pm().sel.clear();
        if !known.is_empty() {
            self.submit(Job::Restore(known, None));
        }
        if !lost.is_empty() {
            // Finder записывает прежнее место с задержкой: возможно, теперь оно уже известно
            self.bg(move |tx| {
                let _ = trashcan::read_dir();
                let _ = tx.send(Msg::Origins(lost));
            });
        }
    }

    pub fn on_origins(&mut self, v: Vec<PathBuf>) {
        let (known, lost): (Vec<PathBuf>, Vec<PathBuf>) = v.into_iter().partition(|p| trashcan::item(p).is_some_and(|i| i.from.is_some()));
        if !known.is_empty() {
            self.submit(Job::Restore(known, None));
        }
        if lost.is_empty() || self.modal.is_some() || self.editor.is_some() {
            return;
        }
        let dir = self.history.last().cloned().unwrap_or_else(places::home);
        let title = match lost.as_slice() {
            [p] => trf!("Откуда файл, неизвестно. Куда вернуть «{}»?", "Original place unknown. Restore “{}” to:", crate::markdown::fit(&crate::preview::clean(&name_of(p)), 16).trim_end()),
            v => trf!("Откуда файлы, неизвестно. Куда вернуть {}?", "Original place unknown. Restore {} items to:", v.len()),
        };
        let edit = Edit::new(&dir.display().to_string());
        self.modal = Some(Modal::Input { title, edit, purpose: Purpose::RestoreTo(lost) });
    }

    pub fn restore_to(&mut self, items: Vec<PathBuf>, dir: &str) {
        if !dir.trim().is_empty() {
            let to = crate::app::expand(dir.trim(), &places::home());
            self.submit(Job::Restore(items, Some(to)));
        }
    }

    fn ask_purge(&mut self, v: Vec<PathBuf>, all: bool) {
        if v.is_empty() {
            return self.say(tr!("корзина пуста", "the trash is empty"));
        }
        let title = if all { trf!("Очистить корзину навсегда, объектов: {}", "Empty the trash for good, items: {}", v.len()) } else { trf!("Удалить навсегда, объектов: {}", "Delete permanently, items: {}", v.len()) };
        let lines = v.iter().map(|p| crate::preview::clean(&name_of(p))).collect();
        self.modal = Some(Modal::Confirm { title, lines, yes: Yes::Purge(v) });
    }

    /// Файлы, брошенные мышью на корзину.
    pub fn drop_to_trash(&mut self, items: Vec<PathBuf>) {
        if items.iter().any(|p| storage::is_remote(p) || easy_tui_core::arcfs::is_inside(p)) {
            return self.err(tr!("в хранилищах и архивах корзины нет", "there is no trash for storage and archives"));
        }
        self.pm().sel.clear();
        self.submit(Job::Trash(items));
    }

    pub fn trash_place(&self) -> Place {
        let n = self.trash_count.filter(|n| *n > 0);
        Place {
            name: tr!("Корзина", "Trash").into(),
            path: trashcan::root().into(),
            kind: n.map_or(String::new(), |n| n.to_string()),
            space: Default::default(),
            problem: None,
        }
    }

    pub fn count_trash(&self) {
        self.bg(|tx| {
            let _ = tx.send(Msg::Trash(trashcan::count()));
        });
    }

    pub fn on_trash(&mut self, n: Option<usize>) {
        // без доступа к корзине о переменах не узнать, поэтому открытая просто перечитывается
        let blind = cfg!(target_os = "macos") && n.is_none();
        if std::mem::replace(&mut self.trash_count, n) == n && !blind {
            return;
        }
        for i in 0..self.panels.len() {
            if trashcan::is_root(&self.panels[i].path) && !self.panels[i].loading {
                self.load(i, trashcan::root().into(), None);
            }
        }
    }

    /// В корзине удобнее видеть последнее удалённое; прежний порядок возвращается на выходе.
    pub fn trash_order(&mut self, i: usize, path: &Path, v: &mut [Entry]) {
        let p = &mut self.panels[i];
        if trashcan::is_root(path) {
            if p.sort_before.is_none() {
                p.sort_before = Some(p.sort);
                p.sort = Sort { by: SortBy::Mtime, invert: false, dirs_first: false };
            }
        } else if trashcan::holds(path) {
            return;
        } else if let Some(s) = p.sort_before.take() {
            p.sort = s;
        } else {
            return;
        }
        easy_tui_core::entry::sort(v, p.sort);
    }
}
