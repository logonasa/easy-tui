//! Окно хранилищ (`g s`): список подключений, выбор вида и форма.
use easy_tui_core::{tr, trf};
use crate::app::{App, Modal, Msg, Suspend, Yes};
use crate::edit::Edit;
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::places::home;
use easy_tui_core::storage::{self, How, Item, NfsCommand, KINDS};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    List,
    Kinds,
    Form,
}

pub struct Stores {
    pub view: View,
    pub items: Vec<Item>,
    pub sel: usize,
    pub kind: usize,
    /// Имя подключения и поля вида; для списков выбора — номер варианта.
    pub form: Vec<Edit>,
    pub picks: Vec<usize>,
    pub field: usize,
    /// Чем заняты; пока непусто, ввод не принимается.
    pub busy: Option<String>,
    pub note: Option<(String, bool)>,
    pub link: Option<String>,
    /// Повторное `x` отключает, не дожидаясь выгрузки.
    insist: Option<String>,
    gen: u64,
}

pub enum Done {
    Listed(Result<(Vec<Item>, Option<String>), String>),
    /// Подключено: открыть каталог.
    Connected(String, Result<PathBuf, String>),
    /// Для NFS нужна системная команда; `true` — подключение, а не отключение.
    Run(Result<NfsCommand, String>, bool),
    Created(String, Result<(), String>),
    Gone(String, Result<(), String>),
}

impl App {
    pub fn open_stores(&mut self) {
        self.stores_gen += 1;
        self.modal = Some(Modal::Stores(Box::new(Stores {
            view: View::List,
            items: vec![],
            sel: 0,
            kind: 0,
            form: vec![],
            picks: vec![],
            field: 0,
            busy: Some(tr!("читаю список", "loading the list").into()),
            note: None,
            link: None,
            insist: None,
            gen: self.stores_gen,
        })));
        self.list_stores();
    }

    fn list_stores(&self) {
        let (s, gen) = (self.storage.clone(), self.stores_gen);
        self.bg(move |tx| {
            let _ = tx.send(Msg::Store(gen, Done::Listed(s.list())));
        });
    }

    fn connect_store(&mut self, w: &mut Stores, name: String, nfs: bool) {
        w.busy = Some(trf!("подключаю «{name}»", "connecting “{name}”"));
        w.note = None;
        let (s, gen) = (self.storage.clone(), w.gen);
        self.bg(move |tx| {
            let d = if nfs {
                match s.nfs_connect(&name) {
                    Ok(Some(c)) => Done::Run(Ok(c), true),
                    Ok(None) => Done::Connected(name.clone(), Ok(storage::root().join(&name))),
                    Err(e) => Done::Run(Err(e), true),
                }
            } else {
                let r = s.connect(&name);
                Done::Connected(name, r)
            };
            let _ = tx.send(Msg::Store(gen, d));
        });
    }

    fn leave_store(&mut self, name: &str) {
        let dir = storage::root().join(name);
        for i in 0..self.panels.len() {
            if self.panels[i].path.starts_with(&dir) {
                self.load(i, home(), None);
            }
        }
        if self.preview_key.as_ref().is_some_and(|k| k.path.starts_with(&dir)) {
            self.drop_preview();
        }
    }

    fn disconnect_store(&mut self, w: &mut Stores, it: &Item) {
        let force = w.insist.as_deref() == Some(&it.name);
        w.insist = Some(it.name.clone());
        w.busy = Some(trf!("отключаю «{}»", "disconnecting “{}”", it.name));
        w.note = None;
        if it.nfs || force || self.storage.uploads() == 0 {
            self.leave_store(&it.name);
        }
        let (s, gen, name, nfs) = (self.storage.clone(), w.gen, it.name.clone(), it.nfs);
        self.bg(move |tx| {
            // просмотр мог ещё держать файл
            std::thread::sleep(Duration::from_millis(150));
            let d = match s.disconnect(&name, nfs, force) {
                Ok(Some(c)) => Done::Run(Ok(c), false),
                Ok(None) => Done::Gone(name, Ok(())),
                Err(e) => Done::Gone(name, Err(e)),
            };
            let _ = tx.send(Msg::Store(gen, d));
        });
    }

    pub fn forget_store(&mut self, name: String, nfs: bool) {
        self.open_stores();
        let (s, gen) = (self.storage.clone(), self.stores_gen);
        self.bg(move |tx| {
            let r = s.forget(&name, nfs);
            let _ = tx.send(Msg::Store(gen, Done::Gone(name, r)));
        });
    }

    fn start_form(w: &mut Stores) {
        let k = &KINDS[w.kind];
        w.view = View::Form;
        w.form = vec![Edit::default(); k.fields.len() + 1];
        w.picks = vec![0; k.fields.len() + 1];
        w.field = 0;
        w.note = None;
        w.link = None;
    }

    fn submit_form(&mut self, w: &mut Stores) {
        let name = w.form[0].get().trim().to_string();
        let mut v = BTreeMap::new();
        for (i, f) in KINDS[w.kind].fields.iter().enumerate() {
            let s = if f.choice.is_empty() { w.form[i + 1].get() } else { f.choice[w.picks[i + 1]].0.into() };
            v.insert(f.key.to_string(), s);
        }
        let k = &KINDS[w.kind];
        let browser = k.oauth() && v.get("token").is_some_and(|t| t.trim().is_empty());
        w.busy = Some(if browser { tr!("жду входа в браузере", "waiting for you to sign in in the browser") } else { tr!("проверяю подключение", "checking the connection") }.into());
        w.note = None;
        let (s, gen) = (self.storage.clone(), w.gen);
        self.bg(move |tx| {
            let r = s.create(&name, k, &v);
            let _ = tx.send(Msg::Store(gen, Done::Created(name, r)));
        });
    }

    /// `false` — окно закрыть.
    pub fn stores_key(&mut self, w: &mut Stores, raw: Key, k: Key) -> bool {
        if k.code == Code::Esc {
            if w.busy.take().is_some() && w.view == View::Form {
                // ответ прерванной попытки уже не нужен
                self.stores_gen += 1;
                w.gen = self.stores_gen;
                w.link = None;
                w.note = Some((tr!("прервано", "cancelled").into(), false));
                let s = self.storage.clone();
                self.bg(move |_| s.cancel());
                return true;
            }
            w.note = None;
            match w.view {
                View::List => return false,
                View::Kinds => w.view = View::List,
                View::Form => w.view = View::Kinds,
            }
            return true;
        }
        if w.busy.is_some() {
            return true;
        }
        match w.view {
            View::List => return self.stores_list_key(w, k),
            View::Kinds => match k.code {
                Code::Up | Code::Char('k') => w.kind = w.kind.saturating_sub(1),
                Code::Down | Code::Char('j') => w.kind = (w.kind + 1).min(KINDS.len() - 1),
                Code::Enter | Code::Right | Code::Char('l') => match KINDS[w.kind].how {
                    How::Wizard => match self.storage.rclone() {
                        Ok(b) => {
                            self.suspend = Some(Suspend::Command(vec![b.display().to_string(), "config".into()], home()));
                            self.after_suspend_stores = true;
                            return false;
                        }
                        Err(e) => w.note = Some((e, true)),
                    },
                    _ => Self::start_form(w),
                },
                Code::Left | Code::Char('h') => w.view = View::List,
                _ => {}
            },
            View::Form => {
                let n = w.form.len();
                let choice = w.field.checked_sub(1).map_or(0, |i| KINDS[w.kind].fields[i].choice.len());
                match k.code {
                    Code::Tab | Code::Down if !(k.code == Code::Tab && k.shift) => w.field = (w.field + 1) % n,
                    Code::Tab | Code::Up => w.field = (w.field + n - 1) % n,
                    Code::Enter => self.submit_form(w),
                    Code::Left if choice > 0 => w.picks[w.field] = (w.picks[w.field] + choice - 1) % choice,
                    Code::Right if choice > 0 => w.picks[w.field] = (w.picks[w.field] + 1) % choice,
                    _ if choice == 0 => {
                        w.form[w.field].key(raw);
                    }
                    _ => {}
                }
            }
        }
        true
    }

    fn stores_list_key(&mut self, w: &mut Stores, k: Key) -> bool {
        // последняя строка — «Новое подключение»
        let last = w.items.len();
        let cur = w.items.get(w.sel).cloned();
        if k.code != Code::Char('x') {
            w.insist = None;
        }
        match k.code {
            Code::Up | Code::Char('k') => w.sel = w.sel.saturating_sub(1),
            Code::Down | Code::Char('j') => w.sel = (w.sel + 1).min(last),
            Code::Home => w.sel = 0,
            Code::End => w.sel = last,
            Code::Char('n' | 'a') => w.view = View::Kinds,
            Code::Enter | Code::Right | Code::Char('l') => match cur {
                Some(i) => self.connect_store(w, i.name, i.nfs),
                None => w.view = View::Kinds,
            },
            Code::Char('x') => match cur {
                Some(i) if i.mounted => self.disconnect_store(w, &i),
                Some(_) => w.note = Some((tr!("уже отключено", "already disconnected").into(), false)),
                None => {}
            },
            Code::Char('d') | Code::Delete => match cur {
                Some(i) if i.mounted => w.note = Some((tr!("сначала отключите: x", "disconnect it first: x").into(), true)),
                Some(i) => {
                    let lines = vec![format!("{} ({})", i.name, i.kind), tr!("Файлы в самом хранилище останутся.", "Files in the storage itself will stay.").into()];
                    self.modal =
                        Some(Modal::Confirm { title: tr!("Забыть подключение", "Forget connection").into(), lines, yes: Yes::Forget(i.name, i.nfs) });
                    return false;
                }
                None => {}
            },
            _ => {}
        }
        true
    }

    pub fn on_store(&mut self, gen: u64, d: Done) {
        let mut open = match &mut self.modal {
            Some(Modal::Stores(w)) if w.gen == gen => Some(w),
            _ => None,
        };
        // список приходит и без действия: он не отменяет текущее ожидание, кроме первого чтения
        if let Some(w) = &mut open {
            let listing = matches!(d, Done::Listed(_));
            if !listing || w.busy.as_deref() == Some(tr!("читаю список", "loading the list")) {
                w.busy = None;
            }
            w.link = None;
        }
        match d {
            Done::Listed(r) => {
                let Some(w) = open else { return };
                match r {
                    Ok((v, note)) => {
                        w.items = v;
                        w.sel = w.sel.min(w.items.len());
                        if let Some(n) = note {
                            w.note = Some((n, true));
                        }
                    }
                    Err(e) => w.note = Some((e, true)),
                }
            }
            Done::Connected(name, Ok(dir)) => {
                if open.is_some() {
                    self.modal = None;
                    self.cd(dir, None);
                }
                self.say(trf!("подключено: {name}", "connected: {name}"));
                self.want_disks = true;
            }
            Done::Connected(name, Err(e)) => match open {
                Some(w) => w.note = Some((e, true)),
                None => self.err(format!("{name}: {e}")),
            },
            Done::Run(Err(e), _) => match open {
                Some(w) => w.note = Some((e, true)),
                None => self.err(e),
            },
            Done::Run(Ok(c), up) => {
                if open.is_none() {
                    return; // окно закрыли, спрашивать пароль уже не к месту
                }
                self.modal = None;
                self.after_nfs = Some((c.dir.clone(), up));
                self.suspend = Some(Suspend::Command(c.argv, home()));
            }
            Done::Created(name, Ok(())) => {
                let Some(w) = open else {
                    self.say(trf!("сохранено подключение «{name}»", "connection “{name}” saved"));
                    return;
                };
                let nfs = matches!(KINDS[w.kind].how, How::Nfs);
                let Some(Modal::Stores(mut w)) = self.modal.take() else { return };
                w.view = View::List;
                w.form.clear();
                self.connect_store(&mut w, name, nfs);
                self.modal = Some(Modal::Stores(w));
                self.list_stores();
            }
            Done::Created(name, Err(e)) => match open {
                Some(w) => w.note = Some((e, true)),
                None => self.err(format!("{name}: {e}")),
            },
            Done::Gone(name, r) => {
                match (open, r) {
                    (Some(w), Ok(())) => {
                        w.insist = None;
                        w.note = Some((trf!("готово: {name}", "done: {name}"), false));
                    }
                    (Some(w), Err(e)) => w.note = Some((e, true)),
                    (None, Ok(())) => self.say(trf!("отключено: {name}", "disconnected: {name}")),
                    (None, Err(e)) => self.err(format!("{name}: {e}")),
                }
                self.want_disks = true;
                self.list_stores();
            }
        }
    }

    /// Системная команда для NFS завершилась, экран снова наш.
    pub fn after_stores_command(&mut self) {
        if std::mem::take(&mut self.after_suspend_stores) {
            self.open_stores();
        }
        let Some((dir, up)) = self.after_nfs.take() else { return };
        self.want_disks = true;
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let gen = self.stores_gen;
        self.open_stores();
        let _ = gen;
        let gen = self.stores_gen;
        self.bg(move |tx| {
            let on = storage::is_mounted(&dir);
            let d = match (up, on) {
                (true, true) => Done::Connected(name, Ok(dir)),
                (true, false) => Done::Connected(name, Err(tr!("не подключилось", "could not connect").into())),
                (false, false) => Done::Gone(name, Ok(())),
                (false, true) => Done::Gone(name, Err(tr!("не отключилось: каталог занят?", "could not disconnect: is the folder in use?").into())),
            };
            let _ = tx.send(Msg::Store(gen, d));
        });
    }

    /// Раз в секунду: выгрузка файлов и ссылка для входа.
    pub fn poll_stores(&mut self) {
        if self.storage.busy() {
            let s = self.storage.clone();
            self.bg(move |_| s.poll());
            self.want_disks = true;
        }
        if let Some(Modal::Stores(w)) = &mut self.modal {
            if w.busy.is_some() && w.view == View::Form {
                w.link = self.storage.link();
            }
        }
    }
}
