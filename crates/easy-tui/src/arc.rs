//! Работа с архивами в панели: выбор по `Enter`, вход внутрь, пароль, открытие файла из архива.
use crate::app::{App, Modal, Msg, Purpose};
use crate::edit::Edit;
use crate::opener;
use easy_tui_core::archive::{self, ExtractTo};
use easy_tui_core::entry::Entry;
use easy_tui_core::keymap::Action;
use easy_tui_core::{arcfs, tr, trf, CancellationToken};
use std::path::{Path, PathBuf};

pub const CHOICES: [&str; 3] = ["Открыть как папку, без распаковки", "Распаковать…", "Открыть в другой программе"];

/// Что можно делать внутри архива: смотреть, выделять и копировать наружу.
fn allowed(a: Action) -> bool {
    use Action::*;
    !matches!(
        a,
        Cut | PasteOver | PasteNew | Create | Rename | Trash | Delete | Compress | Fzf | ContentSearch | Replace | Where | RenameMany | DiskUsage | Checksums | SyncPanels | Duplicates | Permissions | WhoHolds | DriveTest | Versions | Snapshot | Tidy | Convert | Pin
    )
}

impl App {
    /// `true` — действие внутри архива невозможно, причина показана.
    pub fn refuse_in_archive(&mut self, a: Action) -> bool {
        if allowed(a) || !arcfs::holds(&self.panel().path) {
            return false;
        }
        self.say(tr!("в архиве можно смотреть и копировать (Ctrl+C); распаковать его целиком — E", "in an archive you can view and copy (Ctrl+C); press E to extract all of it"));
        true
    }

    /// `Enter` на архиве. `false` — для таких файлов у пользователя своё правило в `open.toml`.
    pub fn ask_archive(&mut self, e: &Entry) -> bool {
        let mime = mime_guess::from_path(&e.path).first_raw().unwrap_or("");
        if self.set.open.rules.iter().any(|r| r.matches(&e.ext(), mime)) {
            return false;
        }
        if arcfs::is_inside(&e.path) {
            self.open_archive(e.path.clone(), None);
        } else {
            self.modal = Some(Modal::Archive { path: e.path.clone(), sel: 0 });
        }
        true
    }

    pub fn choose_archive(&mut self, path: PathBuf, i: usize) {
        match i {
            0 => self.open_archive(path, None),
            1 => self.extract_window(vec![path]),
            _ => self.launch(path.clone(), opener::system(&path.display().to_string())),
        }
    }

    pub fn extract_window(&mut self, archives: Vec<PathBuf>) {
        let dest = archives.first().and_then(|p| p.parent()).map_or_else(|| self.real_cwd(), Path::to_path_buf);
        self.modal = Some(Modal::Extract { archives, dest, to: ExtractTo::Subdir, overwrite: false, password: Edit::default(), field: 0, note: String::new() });
    }

    pub fn open_archive(&mut self, path: PathBuf, password: Option<String>) {
        if let Some(c) = self.mounting.take() {
            c.cancel();
        }
        let cancel = CancellationToken::new();
        self.mounting = Some(cancel.clone());
        let bin = archive::find_7z(&self.set.config.tools.seven_zip);
        let panel = self.panel().id;
        self.say(tr!("открываю архив…", "opening the archive…"));
        self.bg(move |tx| {
            let r = arcfs::mount(&path, bin, password.clone(), &cancel);
            if !cancel.is_cancelled() {
                let r = match r {
                    Ok(locked) => Ok(locked),
                    Err(e) if e.is::<arcfs::NeedPassword>() => Err(None),
                    Err(e) => Err(Some(format!("{e:#}"))),
                };
                let _ = tx.send(Msg::Mounted { panel, path, tried: password.is_some(), result: r });
            }
        });
    }

    /// `Ok(true)` — файлы внутри зашифрованы; `Err(None)` — нужен другой пароль.
    pub fn on_mounted(&mut self, panel: u64, path: PathBuf, tried: bool, r: Result<bool, Option<String>>) {
        self.mounting = None;
        // пока архив читался, ушли в другую папку
        let Some(i) = self.panels.iter().position(|p| p.id == panel && Some(p.path.as_path()) == path.parent()) else { return };
        self.status = None;
        let ask = |title: String, open: bool| Modal::Input { title, edit: Edit::default(), purpose: Purpose::ArchivePassword { path: path.clone(), open } };
        match r {
            Ok(locked) => {
                self.load(i, path.clone(), None);
                if locked && self.modal.is_none() {
                    self.modal = Some(ask(tr!("Файлы зашифрованы. Пароль (Esc — только список)", "The files are encrypted. Password (Esc for the list only)").into(), true));
                }
            }
            Err(Some(e)) => self.err(e),
            Err(None) => {
                let t = if tried { tr!("Пароль не подошёл, ещё раз", "Wrong password, try again") } else { tr!("Пароль к архиву", "Archive password") };
                if self.modal.is_none() {
                    self.modal = Some(ask(t.into(), false));
                }
            }
        }
    }

    /// Пароль введён. Уже открытый архив читается заново, уже с ним.
    pub fn archive_password(&mut self, path: PathBuf, open: bool, password: String) {
        if password.is_empty() {
            return;
        }
        if open {
            // панель стоит внутри архива: возвращаем её к файлу, откуда архив откроется снова
            let i = self.active;
            if self.panels[i].path == path || self.panels[i].loading {
                if let Some(d) = path.parent() {
                    self.panels[i].path = d.into();
                }
            }
        }
        self.cache.retain(|c| !c.0.path.starts_with(&path));
        self.preview_key = None;
        self.open_archive(path, Some(password));
    }

    /// Файл внутри архива открывается копией.
    pub fn open_from_archive(&mut self, e: Entry) {
        let (cfg, open) = (self.set.config.clone(), self.set.open.clone());
        self.say(tr!("достаю файл из архива…", "getting the file from the archive…"));
        self.bg(move |tx| {
            let r = arcfs::fetch_to_open(&e.path, &CancellationToken::new()).and_then(|p| Ok(Entry::read(p)?));
            let note = match r {
                Ok(real) => {
                    let l = opener::plan(&real, &cfg, &open);
                    let _ = tx.send(Msg::Launch(real.path, l));
                    (trf!("открыта копия «{}»: правки в архив не попадут", "opened a copy of “{}”: edits will not reach the archive", e.name), false)
                }
                Err(e) => (format!("{e:#}"), true),
            };
            let _ = tx.send(Msg::Status(note.0, note.1));
        });
    }

    /// Закрывает архивы, из которых все вышли.
    pub fn drop_archives(&mut self) {
        let busy = self.modal.is_some() || self.mounting.is_some() || self.tasks.active() > 0 || self.panels.iter().any(|p| p.loading);
        if busy {
            return;
        }
        let clip = self.clip.iter().flat_map(|c| &c.items);
        let used: Vec<&PathBuf> = self.panels.iter().map(|p| &p.path).chain(clip).collect();
        if let Some(gone) = arcfs::retain(|at| used.iter().any(|u| u.starts_with(at) && u.as_path() != at || self.panels.iter().any(|p| p.path == at))) {
            self.bg(move |_| drop(gone));
        }
    }
}
