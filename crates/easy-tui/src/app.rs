//! Состояние приложения и реакция на события. Ввод-вывод здесь не выполняется:
//! он уходит в фоновые потоки, а результат возвращается сообщением `Msg`.
use easy_tui_core::{tr, trf};
use crate::commands::Help;
use crate::diff::{self, Diff};
use crate::places::Frequent;
use crate::stores::{self, Stores};
use crate::edit::Edit;
use crate::icons::Icons;
use crate::opener::{self, Launch};
use crate::panel::Panel;
use crate::preview::{self, Env, Preview};
use crate::runner::{default_shell, Runner};
use crate::editor::{Editor, Saved};
use crate::live::{self, Live};
use crate::paste::{Pending, Source};
use crate::sysclip::{self, Files};
use crate::textsel::TextSel;
use crate::theme::Palette;
use crate::tools::{self, Tool};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use easy_tui_core::clash::Clash;
use easy_tui_core::{arcfs, trashcan};
use crate::notify;
use crate::tasks_ui::{Limit, Spots};
use easy_tui_core::archive::{self, Compress, Extract, ExtractTo};
use easy_tui_core::config::{RunMode, Settings};
use easy_tui_core::entry::{self, Entry, Sort, SortBy};
use easy_tui_core::fsops::Conflict;
use easy_tui_core::eject::{Drive, Refusal};
use easy_tui_core::holders::Holder;
use easy_tui_core::resume::{self, Trail};
use crate::drives::{Again, Choice, Holding};
use easy_tui_core::folders::Folder;
use easy_tui_core::keymap::{info, Action, Bind, Code, Key, Step};
use easy_tui_core::places::{self, Place};
use easy_tui_core::session::Session;
use easy_tui_core::storage::{self, Storage};
use easy_tui_core::git;
use easy_tui_core::journal::{self, Journal, Taken};
use easy_tui_core::undo::{self, Step as Undo};
use easy_tui_core::tasks::{Job, Kind, Manager, Options, Status, Task};
use easy_tui_core::{proc, rename, CancellationToken};
use ratatui::layout::{Position, Rect};
use crate::drag::{Drag, Press};
use crate::docs::Spot;
use crate::grep::{Grep, Near};
use crate::search::Found;
use crate::versions::{self, Versions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

#[cfg_attr(not(unix), allow(dead_code))] // приём файлов из других окон есть только в Unix
pub enum Msg {
    Input(Event),
    /// Подписи песни.
    Song(PathBuf, crate::player::Tags),
    SongEnd { gen: u64, played: bool, why: String },
    Dir { panel: u64, gen: u64, path: PathBuf, mtime: Option<SystemTime>, result: Result<Vec<Entry>, String> },
    Sizes { panel: u64, gen: u64, sizes: Vec<(PathBuf, u64)> },
    Changed(Vec<u64>),
    Preview { key: preview::Key, result: Result<Preview, String> },
    Task(Arc<Task>),
    Disks(Vec<Place>),
    ClipSize(u64, u64),
    Suggest(u64, Vec<String>),
    Walked(u64, bool),
    Matched(u64, usize, Vec<String>),
    /// Поиск текста: строки очередного файла и завершение с замечанием.
    Found(u64, Found),
    FoundAll(u64, Option<String>),
    Lines(u64, crate::search::Lines),
    LinesEnd(u64, Option<String>),
    Seek(u64, Option<Vec<easy_tui_core::query::Item>>),
    Renames(u64, Option<(Vec<easy_tui_core::renamer::Item>, easy_tui_core::renamer::Taken)>),
    Near(u64, Near),
    /// Быстрая операция закончилась: текст ошибки или файл, на который встать.
    Did(Result<Option<PathBuf>, String>),
    Launch(PathBuf, Launch),
    Wake,
    Say(String),
    /// Строка состояния: текст и признак ошибки.
    Status(String, bool),
    /// Архив прочитан: в какой панели, пробовали ли пароль и что вышло.
    Mounted { panel: u64, path: PathBuf, tried: bool, result: Result<bool, Option<String>> },
    Folders(u64, Vec<Folder>),
    Diff(u64, Result<diff::Outcome, String>),
    Versions(u64, versions::Load),
    Restored(Result<(PathBuf, String), String>),
    KeysChanged,
    /// Что спросить перед извлечением; чем оно закончилось.
    EjectAsk(Result<(String, Drive), String>),
    Ejected(String, Drive, Result<(), Refusal>),
    Holders(Vec<PathBuf>, Again, Vec<Holder>),
    HolderClosed(Holder, Result<bool, String>),
    DriveAsk(Choice),
    /// Копирования, прерванные в прошлый раз.
    Unfinished(Vec<Trail>),
    /// Приняты файлы из другого окна.
    Dropped { dest: PathBuf, items: Vec<PathBuf>, staging: Option<PathBuf> },
    TypePaths(Vec<PathBuf>),
    DropFailed(String),
    /// Хранилища: номер окна и что произошло.
    Store(u64, stores::Done),
    /// Окно инструмента: номер окна и что произошло.
    Tool(u64, tools::Done),
    Convert(u64, crate::convert::Load),
    /// Что можно отменить после быстрой операции.
    Undoable(Undo),
    Git(u64, PathBuf, Option<git::Status>, Duration),
    /// Метка системного буфера в момент копирования в easy-tui.
    Stamp(u64, String),
    /// Что нашлось на месте вставляемых файлов.
    Clashes(Pending, Result<Vec<Clash>, String>),
    /// Файл прочитан для правки; чем закончилось сохранение.
    Edit(Result<Box<Editor>, String>),
    Saved(PathBuf, Saved),
    /// Журнал вырос: новый размер и число новых строк.
    Grown(PathBuf, u64, usize),
    /// Корзина перечитана перед возвратом файлов, о которых не было известно, откуда они.
    Origins(Vec<PathBuf>),
    /// Сколько объектов в корзине.
    Trash(Option<usize>),
    /// Ответ системного буфера на вставку: что в нём, куда и как вставлять, присланный терминалом текст.
    System(Option<Files>, PathBuf, Conflict, Option<String>),
    AskReceive(Vec<String>, std::sync::mpsc::Sender<bool>),
    #[cfg(unix)]
    Dnd(crate::term_input::Packet),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Files,
    Sidebar,
    Processes,
    Clipboard,
    Runner,
    Player,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunnerView {
    Hidden,
    Split,
    Full,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Standard,
    Pinned,
    Disks,
    Trash,
}

pub struct Clip {
    pub items: Vec<PathBuf>,
    pub cut: bool,
    pub size: Option<u64>,
    /// Что положено в системный буфер: по этому тексту узнаётся вставка файлов в Windows.
    text: String,
    /// Файлы, которые лежали в системном буфере ещё до этого копирования.
    stamp: Option<String>,
    pub gen: u64,
}

pub enum Purpose {
    Create,
    Rename(PathBuf),
    Filter,
    Search(usize),
    /// В какую папку вернуть из корзины.
    RestoreTo(Vec<PathBuf>),
    /// `open` — архив уже открыт, но файлы в нём зашифрованы.
    ArchivePassword { path: PathBuf, open: bool },
}

pub enum Yes {
    Delete(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    /// Убрать из корзины навсегда.
    Purge(Vec<PathBuf>),
    Quit,
    Undo,
    /// Забыть подключение к хранилищу: имя и признак NFS.
    Forget(String, bool),
    /// Извлечь диск с этим именем.
    Eject(String, Drive),
    /// Начать приём файлов. Закрытое окно означает отказ.
    Receive(std::sync::mpsc::Sender<bool>),
}

pub struct Finder {
    pub title: String,
    pub edit: Edit,
    pub base: PathBuf,
    pub items: Arc<Mutex<Vec<String>>>,
    pub shown: Vec<String>,
    pub total: usize,
    pub sel: usize,
    pub walking: bool,
    pub warn: Option<String>,
    cancel: CancellationToken,
    gen: u64,
    matching: bool,
    stale: bool,
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub enum Modal {
    Help(Box<Help>),
    Input { title: String, edit: Edit, purpose: Purpose },
    Confirm { title: String, lines: Vec<String>, yes: Yes },
    Compress { names: Vec<PathBuf>, name: Edit, format: usize, level: u8, password: Edit, field: usize },
    Extract { archives: Vec<PathBuf>, dest: PathBuf, to: ExtractTo, overwrite: bool, password: Edit, field: usize, note: String },
    GoTo { edit: Edit, items: Vec<String>, sel: Option<usize>, gen: u64 },
    Find(Finder),
    Grep(Box<Grep>),
    Replace(Box<crate::replace::Replace>),
    Seek(Box<crate::seek::Seek>),
    Renames(Box<crate::renames::Renames>),
    Text { title: String, text: String, scroll: usize },
    Exec { path: PathBuf, sel: usize },
    Drop { items: Vec<PathBuf>, dest: PathBuf, sel: usize, at: Position },
    Archive { path: PathBuf, sel: usize },
    Frequent(Box<Frequent>),
    Diff(Box<Diff>),
    Versions(Box<Versions>),
    /// Подробности операции.
    Task { id: u64, scroll: usize },
    Limit(Box<Limit>),
    Holders(Box<Holding>),
    /// Какую проверку накопителя начать.
    Drive(Choice),
    Stores(Box<Stores>),
    Tool(Box<Tool>),
    Convert(Box<crate::convert::Convert>),
}

/// Работа, для которой TUI должен на время отдать терминал.
pub enum Suspend {
    Command(Vec<String>, PathBuf),
    /// Своя команда: быстрый вывод не должен мелькнуть и исчезнуть.
    Shell(Vec<String>, PathBuf),
    Fzf(PathBuf, PathBuf),
    BulkRename(Vec<PathBuf>, Vec<String>),
}

/// Отдача файлов на другую машину: очередь запросов, отмена и признак, что данные сейчас идут.
#[cfg(unix)]
pub type Serving = (std::sync::mpsc::Sender<i64>, CancellationToken, Arc<std::sync::atomic::AtomicBool>);

#[derive(Default, Clone)]
pub struct Areas {
    pub screen: Rect,
    pub menu: Rect,
    /// Первая видимая строка меню.
    pub menu_top: usize,
    pub sidebar: Rect,
    pub side_offset: usize,
    pub panels: Vec<(usize, Rect)>,
    pub preview: Rect,
    /// Файловые панели вместе с превью.
    pub top: Rect,
    pub processes: Rect,
    pub tasks: Spots,
    pub clipboard: Rect,
    pub runner: Rect,
    pub player: crate::player::Spots,
}

pub struct App {
    pub player: Option<crate::player::Player>,
    /// Активно ли окно терминала; `None` — терминал не сообщает.
    focused: Option<bool>,
    last_input: Instant,
    /// С какого времени файлы выгружаются в облака.
    uploading: Option<Instant>,
    pub set: Settings,
    pub env: Arc<Env>,
    pub pal: Palette,
    pub icons: Icons,
    pub tx: UnboundedSender<Msg>,
    pub rt: Handle,
    pub panels: Vec<Panel>,
    pub active: usize,
    next_id: u64,
    pub focus: Focus,
    pub standard: Vec<Place>,
    pub disks: Vec<Place>,
    pub side: usize,
    pub tasks: Manager,
    pub task_sel: usize,
    pub processes_big: bool,
    pub clip: Option<Clip>,
    pub clip_sel: usize,
    pub clip_open: bool,
    pub modal: Option<Modal>,
    pub chord: Vec<Key>,
    pub status: Option<(String, bool, Instant)>,
    pub runner: Option<Runner>,
    pub runner_view: RunnerView,
    /// Терминал, уступивший место своей команде.
    pub parked: Option<Runner>,
    /// Развернуть окно, если команда займёт экран целиком; уже развёрнуто.
    pub expand: bool,
    pub expanded: bool,
    pub areas: Areas,
    pub preview: Option<Arc<Preview>>,
    pub preview_key: Option<preview::Key>,
    pub preview_since: Instant,
    pub preview_scroll: usize,
    /// Превью на весь экран.
    pub preview_big: bool,
    pub preview_sel: TextSel,
    /// Мышью тянут границу превью.
    pub resizing: bool,
    /// Показать конец, когда превью будет готово.
    to_end: bool,
    /// Пока готовится новое превью журнала, на экране остаётся прежнее.
    pub preview_kept: bool,
    /// Какую строку содержимого вернуть наверх, когда превью пересчитается под новую ширину.
    keep_line: Option<u32>,
    /// Найденная строка: файл, номер, прокручено ли к ней превью.
    pub reveal: Option<(PathBuf, Spot, bool)>,
    pub last_grep: String,
    pub last_query: easy_tui_core::query::Query,
    pub docs: Arc<crate::docs::Cache>,
    pub page: (PathBuf, usize),
    preview_cancel: CancellationToken,
    pub cache: Vec<(preview::Key, Arc<Preview>)>,
    dir_sizes: HashMap<PathBuf, (Option<SystemTime>, u64)>,
    pub history: Vec<PathBuf>,
    undo: Journal,
    /// Идущие отмены: номер операции и число прежних неудач.
    undoing: Vec<(u64, u8)>,
    pub git: Option<PathBuf>,
    pub gen: u64,
    polling: bool,
    pub suspend: Option<Suspend>,
    pub storage: Arc<Storage>,
    pub stores_gen: u64,
    /// Обновить список дисков при ближайшем опросе.
    pub want_disks: bool,
    /// После системной команды: каталог NFS и подключали ли его; снова открыть окно хранилищ.
    pub after_nfs: Option<(PathBuf, bool)>,
    pub after_suspend_stores: bool,
    /// Данные прямо в терминал (OSC 52).
    pub raw_out: Vec<u8>,
    pub drag: Option<Drag>,
    pub press: Option<Press>,
    pub press_at: Position,
    /// Терминал готов принять наши файлы для передачи другой программе.
    pub dnd_ready: bool,
    #[cfg(unix)]
    pub receiving: Option<std::sync::mpsc::Sender<crate::term_input::Packet>>,
    #[cfg(not(unix))]
    pub receiving: Option<()>,
    /// Поток приёма: при выходе он должен успеть убрать за собой.
    pub receiver: Option<std::thread::JoinHandle<()>>,
    #[cfg(unix)]
    pub serving: Option<Serving>,
    /// Временные каталоги приёма: удаляются, когда их файлы перенесены.
    pub staging: Vec<(u64, PathBuf)>,
    pub quit: bool,
    pub anim: usize,
    pub editor: Option<Box<Editor>>,
    /// Текст, скопированный в редакторе.
    pub yank: String,
    pub live: Live,
    /// Вставка сверяет имена.
    pub checking: Option<CancellationToken>,
    pub trash_count: Option<usize>,
    /// Архив сейчас читается.
    pub mounting: Option<CancellationToken>,
    /// Папка активной панели и сколько секунд в ней стоят.
    pub stay: (PathBuf, u8),
    /// Запоминать ли панели; что уже записано.
    pub keep_session: bool,
    pub saved_session: Session,
    pub keys_time: Option<SystemTime>,
}

pub fn to_key(k: &KeyEvent) -> Option<Key> {
    let m = k.modifiers;
    let mut key = Key::new(match k.code {
        KeyCode::Char(c) => Code::Char(c),
        KeyCode::F(n) => Code::F(n),
        KeyCode::Up => Code::Up,
        KeyCode::Down => Code::Down,
        KeyCode::Left => Code::Left,
        KeyCode::Right => Code::Right,
        KeyCode::Enter => Code::Enter,
        KeyCode::Esc => Code::Esc,
        KeyCode::Tab | KeyCode::BackTab => Code::Tab,
        KeyCode::Backspace => Code::Backspace,
        KeyCode::Delete => Code::Delete,
        KeyCode::Insert => Code::Insert,
        KeyCode::Home => Code::Home,
        KeyCode::End => Code::End,
        KeyCode::PageUp => Code::PageUp,
        KeyCode::PageDown => Code::PageDown,
        _ => return None,
    });
    key.ctrl = m.contains(KeyModifiers::CONTROL);
    key.alt = m.contains(KeyModifiers::ALT);
    key.shift = m.contains(KeyModifiers::SHIFT) || k.code == KeyCode::BackTab;
    Some(key)
}

fn mtime(p: &Path) -> Option<SystemTime> {
    if trashcan::is_root(p) {
        return trashcan::changed();
    }
    let arc = arcfs::outer(p);
    let p = arc.as_deref().unwrap_or(p);
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

pub fn expand(s: &str, base: &Path) -> PathBuf {
    let home = dirs_home();
    let p = match s.strip_prefix('~') {
        Some("") => home,
        Some(r) if r.starts_with(['/', '\\']) => home.join(r.trim_start_matches(['/', '\\'])),
        _ => base.join(s),
    };
    // `a/../b` приводим лексически: путь показывается в заголовке панели
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn dirs_home() -> PathBuf {
    places::home()
}

impl App {
    pub fn new(set: Settings, env: Env, tx: UnboundedSender<Msg>, rt: Handle, start: PathBuf, last: Session) -> App {
        let t = tx.clone();
        let opts = Options {
            workers: set.config.workers,
            verify_content: set.config.verify_content,
            seven_zip: archive::find_7z(&set.config.tools.seven_zip),
            copies: resume::default_dir(),
        };
        let tasks = Manager::new(opts, move |k| {
            let _ = t.send(Msg::Task(k));
        });
        let storage = Arc::new(Storage::new(&set.dir, &set.config.tools.rclone));
        let git = if set.config.git_status { proc::which("git") } else { None };
        let mut a = App {
            player: None,
            pal: env.pal.clone(),
            icons: env.icons,
            env: Arc::new(env),
            set,
            tx,
            rt,
            panels: vec![],
            active: 0,
            next_id: 1,
            focus: Focus::Files,
            standard: places::standard(),
            disks: vec![],
            side: 0,
            tasks,
            task_sel: 0,
            processes_big: false,
            clip: None,
            clip_sel: 0,
            clip_open: true,
            modal: None,
            chord: vec![],
            status: None,
            runner: None,
            runner_view: RunnerView::Hidden,
            parked: None,
            expand: false,
            expanded: false,
            areas: Areas::default(),
            preview: None,
            preview_key: None,
            preview_since: Instant::now(),
            preview_scroll: 0,
            preview_big: false,
            preview_sel: TextSel::default(),
            resizing: false,
            to_end: false,
            preview_kept: false,
            keep_line: None,
            reveal: None,
            last_grep: String::new(),
            last_query: Default::default(),
            docs: Default::default(),
            page: (PathBuf::new(), 0),
            preview_cancel: CancellationToken::new(),
            cache: vec![],
            dir_sizes: HashMap::new(),
            history: vec![],
            undo: Journal::load(journal::default_file()),
            undoing: vec![],
            git,
            gen: 0,
            polling: false,
            suspend: None,
            storage,
            stores_gen: 0,
            want_disks: true,
            after_nfs: None,
            after_suspend_stores: false,
            raw_out: vec![],
            drag: None,
            press: None,
            press_at: Position::default(),
            dnd_ready: false,
            receiving: None,
            receiver: None,
            #[cfg(unix)]
            serving: None,
            staging: vec![],
            quit: false,
            anim: 0,
            editor: None,
            yank: String::new(),
            live: Live::default(),
            checking: None,
            trash_count: None,
            mounting: None,
            stay: Default::default(),
            keep_session: false,
            saved_session: Session::default(),
            keys_time: None,
            focused: None,
            last_input: Instant::now(),
            uploading: None,
        };
        a.keys_time = crate::commands::keys_time(&a.set.dir);
        for t in &last.tabs {
            a.add_panel(t.path.clone());
            let p = a.panels.last_mut().expect("just added");
            p.sort = Sort { by: t.sort, invert: t.invert, ..p.sort };
            p.show_hidden = t.hidden;
            a.load(a.panels.len() - 1, t.path.clone(), t.file.clone());
        }
        a.active = last.active;
        if a.panels.is_empty() {
            a.active = 0;
            a.add_panel(start);
        }
        if let Some(e) = a.set.keymap_error.take() {
            a.keys_problem(&e);
        }
        a.poll(true);
        a
    }

    pub fn bg(&self, f: impl FnOnce(UnboundedSender<Msg>) + Send + 'static) {
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || f(tx));
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), false, Instant::now()));
    }
    pub fn err(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), true, Instant::now()));
    }

    pub fn panel(&self) -> &Panel {
        &self.panels[self.active]
    }
    pub fn pm(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }
    pub fn cwd(&self) -> PathBuf {
        self.panel().path.clone()
    }

    // ---- панели и каталоги ----

    fn add_panel(&mut self, path: PathBuf) {
        let c = &self.set.config;
        let (sort, hidden) = match self.panels.get(self.active) {
            Some(p) => (p.sort, p.show_hidden),
            None => (Sort { by: c.sort, invert: false, dirs_first: c.dirs_first }, c.show_hidden),
        };
        let p = Panel::new(self.next_id, path.clone(), sort, hidden);
        self.next_id += 1;
        self.panels.push(p);
        self.load(self.panels.len() - 1, path, None);
    }

    pub fn load(&mut self, i: usize, path: PathBuf, focus: Option<PathBuf>) {
        let p = &mut self.panels[i];
        p.cancel.cancel();
        p.cancel = CancellationToken::new();
        p.gen += 1;
        p.loading = true;
        p.focus = focus;
        let (id, gen, cancel, sort) = (p.id, p.gen, p.cancel.clone(), p.sort);
        self.bg(move |tx| {
            // время — до чтения: изменение во время чтения вызовет ещё одно обновление
            let t = mtime(&path);
            let result = entry::read_dir(&path, &cancel).map_err(|e| e.to_string()).map(|mut v| {
                entry::sort(&mut v, sort);
                v
            });
            if !cancel.is_cancelled() {
                let _ = tx.send(Msg::Dir { panel: id, gen, path, mtime: t, result });
            }
        });
    }

    pub fn cd(&mut self, path: PathBuf, focus: Option<PathBuf>) {
        self.load(self.active, path, focus);
    }

    pub fn reload_all(&mut self) {
        for i in 0..self.panels.len() {
            let (p, f) = (self.panels[i].path.clone(), self.panels[i].focus.clone());
            if !self.panels[i].loading {
                self.load(i, p, f);
            }
        }
    }

    fn on_dir(&mut self, id: u64, gen: u64, path: PathBuf, t: Option<SystemTime>, r: Result<Vec<Entry>, String>) {
        let Some(i) = self.panels.iter().position(|p| p.id == id && p.gen == gen) else { return };
        let mut v = match r {
            Ok(v) => v,
            Err(e) => {
                self.panels[i].loading = false;
                self.panels[i].focus = None;
                self.err(format!("{}: {e}", path.display()));
                if path == self.panels[i].path {
                    // каталог удалили снаружи — поднимаемся к ближайшему живому
                    if let Some(up) = path.ancestors().skip(1).find(|p| p.is_dir()) {
                        self.load(i, up.into(), None);
                    }
                }
                return;
            }
        };
        self.trash_order(i, &path, &mut v);
        // в архиве размеры папок известны сразу
        let inside = arcfs::holds(&path);
        for e in v.iter_mut().filter(|e| e.is_dir && !inside) {
            e.size = self.dir_sizes.get(&e.path).filter(|(m, _)| *m == e.mtime).map(|x| x.1);
        }
        let p = &mut self.panels[i];
        if p.sort.by == SortBy::Size {
            entry::sort(&mut v, p.sort);
        }
        p.set_entries(path.clone(), v);
        p.dir_mtime = t;
        if !inside && !trashcan::holds(&path) && self.history.last() != Some(&path) {
            self.history.retain(|h| *h != path);
            self.history.push(path);
        }
        self.want_sizes(i);
        self.panels[i].git_next = Instant::now();
        self.want_git(i);
    }

    /// Спрашивает git о папке. Содержимое файлов меняется незаметно для папки, поэтому вопрос повторяется.
    fn want_git(&mut self, i: usize) {
        let Some(bin) = self.git.clone() else { return };
        let p = &mut self.panels[i];
        if let Some((path, c)) = &p.git_busy {
            if *path == p.path {
                return;
            }
            c.cancel();
        }
        if storage::is_remote(&p.path) || p.git_next > Instant::now() || arcfs::holds(&p.path) || trashcan::holds(&p.path) {
            return;
        }
        let (id, path, cancel) = (p.id, p.path.clone(), CancellationToken::new());
        p.git_busy = Some((path.clone(), cancel.clone()));
        self.bg(move |tx| {
            let t = Instant::now();
            let s = git::status(&bin, &path, &cancel);
            let _ = tx.send(Msg::Git(id, path, s, t.elapsed()));
        });
    }

    // ---- отмена ----

    pub fn remember(&mut self, steps: Vec<Undo>, tries: u8) {
        self.undo.push(steps, tries);
    }

    /// Размеры каталогов считаются только для сортировки по размеру.
    fn want_sizes(&mut self, i: usize) {
        let p = &self.panels[i];
        // обходить дерево по сети слишком долго
        if p.sort.by != SortBy::Size || storage::is_remote(&p.path) || arcfs::holds(&p.path) {
            return;
        }
        let todo: Vec<PathBuf> =
            p.entries.iter().filter(|e| e.is_dir && !e.is_link && e.size.is_none()).map(|e| e.path.clone()).collect();
        if todo.is_empty() {
            return;
        }
        let (id, gen, cancel) = (p.id, p.gen, p.cancel.clone());
        self.bg(move |tx| {
            let (mut batch, mut last) = (vec![], Instant::now());
            for d in todo {
                let Some(n) = entry::dir_size(&d, &cancel) else { return };
                batch.push((d, n));
                if last.elapsed() > Duration::from_millis(200) {
                    let _ = tx.send(Msg::Sizes { panel: id, gen, sizes: std::mem::take(&mut batch) });
                    last = Instant::now();
                }
            }
            let _ = tx.send(Msg::Sizes { panel: id, gen, sizes: batch });
        });
    }

    /// Раз в секунду: не изменились ли открытые каталоги; диски — реже.
    pub fn poll(&mut self, disks: bool) {
        self.count_visit();
        self.drop_archives();
        if disks {
            self.save_session(false);
            self.count_trash();
        }
        if std::mem::replace(&mut self.polling, true) {
            return; // прошлый опрос ещё идёт, например завис сетевой диск
        }
        for i in 0..self.panels.len() {
            self.want_git(i);
        }
        let v: Vec<_> = self.panels.iter().map(|p| (p.id, p.path.clone(), p.dir_mtime)).collect();
        let st = self.storage.clone();
        let (dir, keys) = (self.set.dir.clone(), self.keys_time);
        if disks {
            // отдельно: медленное хранилище не должно задерживать остальное
            let st = st.clone();
            self.bg(move |tx| {
                if st.measure() {
                    let _ = tx.send(Msg::Disks(places::disks().into_iter().chain(st.places()).collect()));
                }
            });
        }
        self.bg(move |tx| {
            if crate::commands::keys_time(&dir) != keys {
                let _ = tx.send(Msg::KeysChanged);
            }
            if disks {
                let mut v = places::disks();
                v.extend(st.places());
                let _ = tx.send(Msg::Disks(v));
            }
            let ch = v.into_iter().filter(|(_, p, t)| t.is_some() && mtime(p) != *t).map(|x| x.0).collect();
            let _ = tx.send(Msg::Changed(ch));
        });
    }

    /// В системный буфер обмена.
    pub fn copy_text(&mut self, s: &str, done: &str) {
        match crate::textsel::to_clipboard(s) {
            None => self.say(done),
            Some(seq) => {
                self.raw_out = seq;
                self.say(trf!("{done}, если терминал разрешает доступ к буферу обмена (OSC 52)", "{done}, if your terminal allows clipboard access (OSC 52)"));
            }
        }
    }

    // ---- превью ----

    /// Отпустить файл, который сейчас показан.
    pub fn drop_preview(&mut self) {
        self.preview_cancel.cancel();
        self.preview = None;
        self.preview_key = None;
    }

    pub fn refresh_preview(&mut self) {
        let size = (self.areas.preview.width.saturating_sub(2), self.areas.preview.height.saturating_sub(2));
        let e = match self.focus {
            _ if size.0 == 0 || size.1 == 0 => None,
            Focus::Sidebar => self.side_items().get(self.side).map(|(_, p)| (p.path.clone(), None)),
            _ => self.panel().current().map(|e| (e.path.clone(), e.mtime)),
        };
        let bytes = self.panel().current().and_then(|e| e.size).unwrap_or(0);
        let Some((path, t)) = e else {
            self.preview = None;
            self.preview_key = None;
            return;
        };
        if self.page.0 != path {
            // поиск мог привести на определённую страницу
            let page = self.reveal.as_ref().filter(|r| r.0 == path && !r.2).map_or(0, |r| if let Spot::Page(n) = r.1 { n - 1 } else { 0 });
            self.page = (path.clone(), page);
        }
        // к найденной строке ведёт обычное превью: в конце журнала её может не быть
        let found = self.reveal.as_ref().is_some_and(|r| r.0 == path);
        let live = (self.focus != Focus::Sidebar && !found && live::can_follow(&path)).then(|| self.watch_log(&path, bytes));
        let t = t.filter(|_| live.is_none());
        let key = preview::Key { path, mtime: t, size, page: self.page.1, live };
        if self.preview_key.as_ref() == Some(&key) {
            return;
        }
        let same = self.preview_key.as_ref().is_some_and(|k| k.path == key.path && k.page == key.page && k.live.is_some() == key.live.is_some());
        self.preview_kept = same && key.live.is_some();
        if key.live.is_some() && (!same || self.follows()) {
            self.keep_line = None;
            self.to_end = true;
        } else if !same {
            self.preview_scroll = 0;
            self.keep_line = None;
            self.to_end = false;
        } else if self.keep_line.is_none() {
            self.keep_line = self.preview.as_ref().and_then(|p| p.rows.get(self.preview_scroll)).map(|r| r.line);
        }
        self.preview_cancel.cancel();
        self.preview_cancel = CancellationToken::new();
        self.preview_since = Instant::now();
        self.preview_key = Some(key.clone());
        if let Some(i) = self.cache.iter().position(|c| c.0 == key) {
            let c = self.cache.remove(i);
            self.show_preview(c.1.clone());
            self.poll_log();
            self.cache.push(c);
            return;
        }
        let (env, cancel, tx) = (self.env.clone(), self.preview_cancel.clone(), self.tx.clone());
        let rt = self.rt.clone();
        self.rt.spawn(async move {
            // при быстрой прокрутке промежуточные файлы не читаем
            tokio::time::sleep(Duration::from_millis(35)).await;
            if cancel.is_cancelled() {
                return;
            }
            rt.spawn_blocking(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| preview::build(&key, &env, &cancel)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("{}", tr!("файл не удалось разобрать", "could not parse the file"))));
                if !cancel.is_cancelled() {
                    let _ = tx.send(Msg::Preview { key, result: r.map_err(|e| format!("{e:#}")) });
                }
            });
        });
    }

    fn on_preview(&mut self, key: preview::Key, r: Result<Preview, String>) {
        if self.preview_key.as_ref() != Some(&key) {
            return;
        }
        let p = Arc::new(r.unwrap_or_else(|e| Preview::message(&e)));
        self.show_preview(p.clone());
        if key.live.is_some() {
            // прежние состояния растущего журнала больше не нужны
            self.cache.retain(|c| c.0.path != key.path);
        }
        self.cache.push((key, p));
        let cap = self.set.config.preview_cache_mb << 20;
        while self.cache.len() > 1 && self.cache.iter().map(|c| c.1.cost).sum::<usize>() > cap {
            self.cache.remove(0);
        }
    }

    fn show_preview(&mut self, p: Arc<Preview>) {
        self.preview_sel = TextSel::default();
        if let Some(n) = self.keep_line.take() {
            self.preview_scroll = p.span(n).start.min(p.lines.len().saturating_sub(self.preview_rows()));
        }
        if std::mem::take(&mut self.to_end) {
            self.preview_scroll = p.lines.len().saturating_sub(self.preview_rows());
        }
        self.preview = Some(p);
    }

    /// Сколько строк превью помещается в окно.
    pub fn preview_rows(&self) -> usize {
        self.areas.preview.height.saturating_sub(2) as usize
    }

    /// Прокрутка на `by` строк; у края PDF перелистывается страница.
    pub fn scroll_preview(&mut self, by: isize) {
        let Some(p) = self.preview.clone() else { return };
        let max = p.lines.len().saturating_sub(self.preview_rows());
        let to = self.preview_scroll.saturating_add_signed(by).min(max);
        if to == max {
            self.poll_log();
        }
        if to != self.preview_scroll {
            self.preview_scroll = to;
        } else if let Some(n) = p.pages {
            self.page.1 = self.page.1.saturating_add_signed(by.signum()).min(n.saturating_sub(1));
        }
    }

    fn half_page(&self) -> isize {
        (self.areas.preview.height as isize / 2).max(1)
    }

    /// Ширина превью в столбцах. Запоминается доля, чтобы пережить изменение размера окна.
    pub fn resize_preview(&mut self, width: u16) {
        let total = self.areas.top.width as u32;
        if total > 0 {
            let w = crate::ui::preview_width(self.areas.top.width, Some((width.min(total as u16) as u32 * 1000).div_ceil(total) as u16));
            self.set.layout.preview = Some((w as u32 * 1000).div_ceil(total) as u16);
        }
    }

    pub fn save_layout(&mut self) {
        if let Err(e) = easy_tui_core::config::save_layout(&self.set.dir, &self.set.layout) {
            self.err(trf!("размер окна не сохранён: {e:#}", "the window size was not saved: {e:#}"));
        }
    }

    /// Клавиши превью на весь экран. Список файлов не виден, поэтому операции с ними сюда не проходят.
    fn act_in_preview(&mut self, a: Action) -> bool {
        let page = (self.preview_rows() as isize - 1).max(1);
        let clear = self.set.config.clear_selection_on_move;
        match a {
            Action::Up => self.scroll_preview(-1),
            Action::Down => self.scroll_preview(1),
            Action::PageUp => self.scroll_preview(-page),
            Action::PageDown => self.scroll_preview(page),
            Action::Top => self.preview_scroll = 0,
            Action::Bottom => {
                let n = self.preview.as_ref().map_or(0, |p| p.lines.len());
                self.preview_scroll = n.saturating_sub(self.preview_rows());
            }
            Action::Parent | Action::PrevPanel => self.pm().by(-1, clear),
            Action::EnterDir | Action::NextPanel => self.pm().by(1, clear),
            Action::Cancel | Action::Quit | Action::ZoomPreview => self.preview_big = false,
            Action::Open => {
                self.preview_big = false;
                return false;
            }
            Action::PlayPause | Action::NextSong | Action::PrevSong | Action::PreviewUp | Action::PreviewDown | Action::Help | Action::Refresh | Action::Edit => return false,
            _ => self.say(tr!("сначала закрой превью: Esc", "close the preview first: Esc")),
        }
        true
    }

    // ---- сообщения ----

    pub fn on_msg(&mut self, m: Msg) {
        match m {
            Msg::Input(e) => self.on_event(e),
            Msg::Dir { panel, gen, path, mtime, result } => self.on_dir(panel, gen, path, mtime, result),
            Msg::Sizes { panel, gen, sizes } => {
                let Some(p) = self.panels.iter_mut().find(|p| p.id == panel && p.gen == gen) else { return };
                let map: HashMap<PathBuf, u64> = sizes.into_iter().collect();
                for e in &mut p.entries {
                    if let Some(n) = map.get(&e.path) {
                        e.size = Some(*n);
                        self.dir_sizes.insert(e.path.clone(), (e.mtime, *n));
                    }
                }
                if p.sort.by == SortBy::Size {
                    p.resort();
                }
            }
            Msg::Changed(ids) => {
                self.polling = false;
                for i in 0..self.panels.len() {
                    if ids.contains(&self.panels[i].id) && !self.panels[i].loading {
                        self.load(i, self.panels[i].path.clone(), None);
                    }
                }
            }
            Msg::Preview { key, result } => self.on_preview(key, result),
            Msg::Task(t) => self.on_task(t),
            Msg::Disks(d) => {
                // о новой беде говорим один раз, дальше она видна в строке хранилища
                let known: Vec<&PathBuf> = self.disks.iter().filter(|x| x.problem.is_some()).map(|x| &x.path).collect();
                let new = d.iter().find(|x| x.problem.is_some() && !known.contains(&&x.path)).and_then(|x| x.problem.clone());
                if let Some(s) = new {
                    self.err(s);
                }
                self.disks = d;
                self.side = self.side.min(self.side_items().len().saturating_sub(1));
            }
            Msg::Store(gen, d) => self.on_store(gen, d),
            Msg::Tool(gen, d) => self.on_tool(gen, d),
            Msg::Convert(gen, l) => self.on_convert(gen, l),
            Msg::Undoable(s) => self.remember(vec![s], 0),
            Msg::Stamp(gen, s) => {
                if let Some(c) = self.clip.as_mut().filter(|c| c.gen == gen) {
                    c.stamp = Some(s);
                }
            }
            Msg::Clashes(p, r) => self.on_clashes(p, r),
            Msg::Edit(r) => self.on_editor(r),
            Msg::Saved(p, r) => self.on_saved(p, r),
            Msg::Grown(p, size, n) => self.on_grown(p, size, n),
            Msg::Origins(v) => self.on_origins(v),
            Msg::Trash(n) => self.on_trash(n),
            Msg::System(f, dest, policy, text) => self.on_system(f, dest, policy, text),
            Msg::Git(id, path, s, took) => {
                if let Some(p) = self.panels.iter_mut().find(|p| p.id == id && p.git_busy.as_ref().is_some_and(|b| b.0 == path)) {
                    p.git_busy = None;
                    if p.path == path {
                        p.git = s;
                        // в огромном репозитории спрашиваем реже
                        p.git_next = Instant::now() + (took * 20).max(Duration::from_secs(5));
                    }
                }
            }
            Msg::ClipSize(gen, n) => {
                if let Some(c) = self.clip.as_mut().filter(|c| c.gen == gen) {
                    c.size = Some(n);
                }
            }
            Msg::Suggest(g, v) => {
                if let Some(Modal::GoTo { items, sel, gen, .. }) = &mut self.modal {
                    if *gen == g {
                        *items = v;
                        *sel = None;
                    }
                }
            }
            Msg::Walked(g, done) => {
                if let Some(Modal::Find(f)) = &mut self.modal {
                    if f.gen == g {
                        f.walking = !done;
                        f.stale = true;
                    }
                }
                self.rematch();
            }
            Msg::Found(g, f) => self.on_found(g, Some(f), None),
            Msg::FoundAll(g, note) => self.on_found(g, None, note),
            Msg::Near(g, n) => self.on_near(g, n),
            Msg::Lines(g, f) => self.on_lines(g, Some(f), None),
            Msg::LinesEnd(g, note) => self.on_lines(g, None, note),
            Msg::Seek(g, v) => self.on_seek(g, v),
            Msg::Renames(g, r) => self.on_renames(g, r),
            Msg::Matched(g, total, v) => {
                if let Some(Modal::Find(f)) = &mut self.modal {
                    if f.gen == g {
                        f.matching = false;
                        f.total = total;
                        f.shown = v;
                        f.sel = f.sel.min(f.shown.len().saturating_sub(1));
                    }
                }
                self.rematch();
            }
            Msg::Did(r) => match r {
                Ok(f) => {
                    let p = self.cwd();
                    self.cd(p, f);
                }
                Err(e) => {
                    self.err(e);
                    self.reload_all();
                }
            },
            Msg::Launch(p, l) => self.launch(p, l),
            Msg::Song(p, t) => self.on_song(p, t),
            Msg::SongEnd { gen, played, why } => self.on_song_end(gen, played, &why),
            Msg::Status(s, true) => self.err(s),
            Msg::Status(s, false) => self.say(s),
            Msg::Mounted { panel, path, tried, result } => self.on_mounted(panel, path, tried, result),
            Msg::Folders(gen, v) => self.on_folders(gen, v),
            Msg::Diff(gen, r) => self.on_diff(gen, r),
            Msg::Versions(gen, l) => self.on_versions(gen, l),
            Msg::Restored(r) => self.on_restored(r),
            Msg::KeysChanged => self.reload_keys(),
            Msg::EjectAsk(r) => self.ask_eject(r),
            Msg::Ejected(name, d, r) => self.on_ejected(name, d, r),
            Msg::Holders(paths, again, rows) => self.on_holders(paths, again, rows),
            Msg::HolderClosed(h, r) => self.on_holder_closed(h, r),
            Msg::DriveAsk(c) => {
                if self.modal.is_none() {
                    self.modal = Some(Modal::Drive(c));
                }
            }
            Msg::Unfinished(v) => {
                let n = v.len();
                v.into_iter().for_each(|t| self.tasks.adopt(t));
                self.say(trf!("прерванных копирований: {n}. Продолжить — P, затем Space", "interrupted copies: {n}. To resume press P, then Space"));
            }
            Msg::Say(s) => {
                if self.receiving.is_some() {
                    self.say(s);
                }
            }
            Msg::Dropped { dest, items, staging } => self.on_dropped(dest, items, staging),
            Msg::TypePaths(v) => self.paths_to_terminal(v),
            Msg::AskReceive(names, reply) => self.ask_receive(names, reply),
            #[cfg(unix)]
            Msg::DropFailed(e) if e == crate::dnd::CANCELLED => {
                self.receiving = None;
                self.say(tr!("приём файлов отменён", "receiving files cancelled"));
            }
            Msg::DropFailed(e) => {
                // после Esc причина известна
                if self.receiving.take().is_some() {
                    self.err(e);
                }
                self.reload_all();
            }
            #[cfg(unix)]
            Msg::Dnd(p) => self.on_dnd(p),
            Msg::Wake => self.runner_woke(),
        }
    }

    fn on_task(&mut self, t: Arc<Task>) {
        if !t.active() {
            self.notify_task(&t);
            self.tool_task(&t);
            let tries = self.undoing.iter().position(|u| u.0 == t.id).map(|i| self.undoing.remove(i).1 + 1);
            // принятое из другого окна лежало во временном каталоге, возвращать его некуда
            if !self.staging.iter().any(|s| s.0 == t.id) {
                self.remember(t.take_undo(), tries.unwrap_or(0));
            }
            if t.kind == Kind::Undo && t.status() == Status::Done {
                self.say(tr!("отменено", "undone"));
            }
            if t.kind == Kind::Restore && t.status() == Status::Done {
                self.say(tr!("возвращено из корзины", "restored from the trash"));
            }
            let kept = t.progress.kept.load(Ordering::Relaxed);
            if kept > 0 && t.status() == Status::Done {
                self.say(trf!("готово, пропущено: {kept}", "done, skipped: {kept}"));
            }
            self.count_trash();
            if let Some(i) = self.staging.iter().position(|s| s.0 == t.id) {
                let dir = self.staging.remove(i).1;
                self.bg(move |_| {
                    let _ = std::fs::remove_dir_all(dir);
                });
            }
        }
        match t.status() {
            Status::Failed(e) => {
                if let Some((arc, dest, to, overwrite)) = t.archive.clone().filter(|_| archive::needs_password(&e)) {
                    if self.modal.is_none() {
                        self.modal = Some(Modal::Extract {
                            archives: vec![arc],
                            dest,
                            to,
                            overwrite,
                            password: Edit::default(),
                            field: 2,
                            note: tr!("нужен верный пароль", "the correct password is required").into(),
                        });
                        self.reload_all();
                        return;
                    }
                }
                let first = e.lines().next().unwrap_or("").to_string();
                self.err(format!("{}: {first}", t.title));
                self.held_after(&t);
            }
            Status::Interrupted(e) => self.err(trf!("{}: {e}. Продолжить — P, затем Space", "{}: {e}. To resume press P, then Space", t.title)),
            Status::Running | Status::Queued => return,
            _ => {}
        }
        self.panels.iter_mut().for_each(|p| p.git_next = Instant::now());
        self.reload_all();
    }

    // ---- ввод ----

    /// Человек сейчас не смотрит в окно. Терминал, который об этом не сообщает, судим по вводу.
    fn away(&self) -> bool {
        self.focused.map_or(self.last_input.elapsed() > Duration::from_secs(30), |f| !f)
    }

    fn notify_task(&mut self, t: &Task) {
        let after = self.set.config.notify_after;
        if after == 0 || t.elapsed() < Duration::from_secs(after) || !self.away() {
            return;
        }
        let up = matches!(t.kind, Kind::Copy | Kind::Move) && t.results().first().is_some_and(|p| self.storage.is_cloud(p));
        if let Some(n) = notify::about(t, up) {
            self.raw_out.extend(notify::send(n).unwrap_or_default());
        }
    }

    /// Раз в секунду: закончилась ли выгрузка в облака.
    pub fn watch_uploads(&mut self) {
        let after = self.set.config.notify_after;
        let (going, bad) = self.storage.progress();
        if going > 0 {
            self.uploading.get_or_insert_with(Instant::now);
        } else if let Some(t) = self.uploading.take() {
            if after > 0 && t.elapsed() >= Duration::from_secs(after) && self.storage.busy() && self.away() {
                let (title, body) = if bad > 0 {
                    (tr!("easy-tui: выгружено не всё", "easy-tui: some files were not uploaded"), trf!("не выгрузилось файлов: {bad}. Подробности: g s", "files not uploaded: {bad}. Details: g s"))
                } else {
                    let time = crate::tasks_ui::lasts(t.elapsed());
                    (tr!("easy-tui: выгружено в облако", "easy-tui: uploaded to the cloud"), trf!("все файлы на месте, за {time}", "all files are in place, in {time}"))
                };
                let title = title.into();
                self.raw_out.extend(notify::send(notify::Notice { title, body }).unwrap_or_default());
            }
        }
    }

    fn on_event(&mut self, e: Event) {
        if matches!(e, Event::Key(_) | Event::Mouse(_) | Event::Paste(_)) {
            self.last_input = Instant::now();
        }
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if let Some(k) = to_key(&k) {
                    self.on_key(k);
                }
            }
            Event::Mouse(m) => self.on_mouse(m),
            Event::FocusGained => self.focused = Some(true),
            Event::FocusLost => self.focused = Some(false),
            Event::Paste(s) => self.on_paste(&s),
            _ => {}
        }
    }

    fn on_paste(&mut self, s: &str) {
        if matches!(self.modal, Some(Modal::Tool(_))) {
            self.tool_paste(s);
        } else if let Some(e) = self.editor.as_mut().filter(|_| self.modal.is_none()) {
            e.paste(s);
        } else if self.modal.is_some() {
            if let Some(e) = self.modal.as_mut().and_then(modal_edit) {
                e.insert(s);
                self.modal_changed();
            }
        } else if self.focus == Focus::Runner {
            if let Some(r) = &self.runner {
                r.paste(s);
            }
        } else if self.focus == Focus::Files {
            self.chord.clear();
            // без доступа к системному буферу (SSH) узнаём только свою вставку
            if sysclip::available() || self.clip.as_ref().is_some_and(|c| same_text(&c.text, s)) {
                self.paste(Conflict::Overwrite, Some(s.to_string()));
            } else {
                self.say(tr!("в буфере обмена текст, а не файлы", "the clipboard holds text, not files"));
            }
        }
    }

    fn on_key(&mut self, raw: Key) {
        let k = raw.normalized();
        if k.code == Code::Esc && self.modal.is_none() && self.cancel_drag() {
            return;
        }
        if self.modal.is_some() {
            self.modal_key(raw, k);
            return;
        }
        if self.editor.is_some() {
            self.status = None;
            return self.editor_key(raw, k);
        }
        if self.focus == Focus::Runner {
            match self.set.keymap.step(&[k]) {
                Step::Run(Bind::Action(Action::LeaveRunner)) => {
                    self.focus = Focus::Files;
                    // развёрнутая команда закрывала бы файлы, к которым вернулись
                    if std::mem::take(&mut self.expanded) {
                        self.runner_view = RunnerView::Split;
                    }
                }
                _ => {
                    if let Some(r) = &self.runner {
                        r.key(raw);
                    }
                }
            }
            return;
        }
        if !self.chord.is_empty() && k.code == Code::Esc {
            self.chord.clear();
            return;
        }
        self.chord.push(k);
        match self.set.keymap.step(&self.chord) {
            Step::Run(b) => {
                self.chord.clear();
                self.status = None;
                self.run(b);
            }
            Step::Pending => {}
            Step::Miss => self.chord.clear(),
        }
    }

    // ---- боковая панель ----

    pub fn side_items(&self) -> Vec<(Section, Place)> {
        let pin = |p: &PathBuf| Place {
            name: p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
            path: p.clone(),
            kind: String::new(),
            space: Default::default(),
            problem: None,
        };
        let s = self.standard.iter().cloned().map(|p| (Section::Standard, p));
        let pins = self.set.pins.pins.iter().map(|p| (Section::Pinned, pin(p)));
        let d = self.disks.iter().cloned().map(|p| (Section::Disks, p));
        s.chain(pins).chain(d).chain([(Section::Trash, self.trash_place())]).collect()
    }

    /// Строки боковой панели: `None` — заголовок секции, последний — черта над корзиной. Диск занимает две строки, если все помещаются.
    pub fn side_rows(&self) -> Vec<Option<usize>> {
        let (s, p, d) = (self.standard.len(), self.set.pins.pins.len(), self.disks.len());
        let mut v: Vec<Option<usize>> = (0..s).map(Some).collect();
        v.push(None);
        v.extend((s..s + p).map(Some));
        v.push(None);
        let lines = if v.len() + d * 2 + 4 <= self.areas.sidebar.height as usize { 2 } else { 1 };
        v.extend((s + p..s + p + d).flat_map(|i| std::iter::repeat_n(Some(i), lines)));
        v.extend([None, Some(s + p + d)]);
        v
    }

    fn save_pins(&mut self) {
        if let Err(e) = easy_tui_core::config::save_pins(&self.set.dir, &self.set.pins) {
            self.err(trf!("закреплённые не сохранены: {e:#}", "pinned folders were not saved: {e:#}"));
        }
    }

    /// Действия, у которых в служебных окнах свой смысл. `true` — обработано.
    fn act_in_window(&mut self, a: Action) -> bool {
        let list = |sel: &mut usize, n: usize| -> bool {
            let last = n.saturating_sub(1);
            *sel = match a {
                Action::Up => sel.saturating_sub(1),
                Action::Down => (*sel + 1).min(last),
                Action::Top => 0,
                Action::Bottom => last,
                _ => return false,
            };
            true
        };
        match self.focus {
            Focus::Files | Focus::Runner => return false,
            Focus::Player => return self.player_action(a),
            Focus::Sidebar => {
                let items = self.side_items();
                if list(&mut self.side, items.len()) {
                    return true;
                }
                let cur = items.get(self.side).cloned();
                let first_pin = self.standard.len();
                match a {
                    Action::Open | Action::EnterDir => {
                        if let Some((_, p)) = cur {
                            self.focus = Focus::Files;
                            self.cd(p.path, None);
                        }
                    }
                    Action::Trash | Action::Pin | Action::Delete => {
                        if let Some((Section::Pinned, p)) = cur {
                            self.set.pins.toggle(&p.path);
                            self.save_pins();
                            self.side = self.side.min(self.side_items().len().saturating_sub(1));
                        } else {
                            self.say(tr!("открепить можно только элементы Pinned", "only Pinned items can be unpinned"));
                        }
                    }
                    Action::PreviewDown | Action::PreviewUp => {
                        if let Some((Section::Pinned, _)) = cur {
                            self.side = first_pin + self.set.pins.shift(self.side - first_pin, a == Action::PreviewDown);
                            self.save_pins();
                        }
                    }
                    Action::Cancel | Action::FocusSidebar => self.focus = Focus::Files,
                    _ => return false,
                }
            }
            Focus::Processes => {
                if list(&mut self.task_sel, self.tasks.tasks.len()) {
                    return true;
                }
                return self.task_action(a);
            }
            Focus::Clipboard => {
                let n = self.clip.as_ref().map_or(0, |c| c.items.len());
                if list(&mut self.clip_sel, n) {
                    return true;
                }
                match a {
                    Action::Trash => {
                        if let Some(c) = self.clip.as_mut().filter(|_| self.clip_sel < n) {
                            c.items.remove(self.clip_sel);
                            let (v, cut) = (std::mem::take(&mut c.items), c.cut);
                            self.set_clip(v, cut);
                        }
                    }
                    Action::Delete => self.clip = None,
                    Action::FocusClipboard => {
                        self.clip_open = false;
                        self.focus = Focus::Files;
                    }
                    Action::Cancel => self.focus = Focus::Files,
                    _ => return false,
                }
                self.clip_sel = self.clip_sel.min(self.clip.as_ref().map_or(0, |c| c.items.len()).saturating_sub(1));
            }
        }
        // в служебных окнах клавиши файловых операций не должны задеть файлы за ними
        true
    }

    /// Кладёт файлы в буфер и говорит об этом.
    pub fn take_to_clip(&mut self, v: Vec<PathBuf>, cut: bool) {
        let n = v.len();
        self.set_clip(v, cut);
        // Ctrl+V в Windows нажимает терминал: он пришлёт этот текст обратно
        if cfg!(windows) {
            let s = self.clip.as_ref().map(|c| c.text.clone()).unwrap_or_default();
            self.raw_out = crate::textsel::to_clipboard(&s).unwrap_or_default();
        } else if sysclip::available() {
            let gen = self.gen;
            self.bg(move |tx| {
                if let Some(f) = sysclip::read() {
                    let _ = tx.send(Msg::Stamp(gen, f.stamp));
                }
            });
        }
        self.pm().sel.clear();
        self.say(format!("{}: {n}", if cut { tr!("вырезано", "cut") } else { tr!("скопировано", "copied") }));
    }

    fn set_clip(&mut self, items: Vec<PathBuf>, cut: bool) {
        if items.is_empty() {
            self.clip = None;
            return;
        }
        self.gen += 1;
        let gen = self.gen;
        let v = items.clone();
        self.bg(move |tx| {
            let c = CancellationToken::new();
            let size = |p: &PathBuf| match std::fs::symlink_metadata(p) {
                Ok(m) if m.is_dir() => entry::dir_size(p, &c).unwrap_or(0),
                Ok(m) => m.len(),
                Err(_) => arcfs::stat(p).map_or(0, |s| s.size),
            };
            let _ = tx.send(Msg::ClipSize(gen, v.iter().map(size).sum()));
        });
        let text = clip_text(&items);
        self.clip = Some(Clip { items, cut, size: None, text, stamp: None, gen });
    }

    // ---- действия ----

    pub fn act(&mut self, a: Action) {
        if self.focus == Focus::Files && self.preview_sel.range.is_some() {
            // выделенный текст важнее файла под курсором: копируют и снимают выделение сначала с него
            if a == Action::Copy {
                let s = self.preview_sel.text.clone();
                self.preview_sel.range = None;
                return self.copy_selected(&s);
            }
            if a == Action::Cancel {
                self.preview_sel.range = None;
                return;
            }
        }
        if self.preview_big && self.act_in_preview(a) {
            return;
        }
        if self.act_in_window(a) {
            return;
        }
        // операции с файлами относятся к панели; фокус на окне справа их не запускает
        let files_only = matches!(
            info(a).category,
            "Файловые операции" | "Выделение" | "Архивы" | "Инструменты" | "Поиск и сортировка" | "Навигация"
        ) && a != Action::Cancel;
        if files_only && self.focus != Focus::Files {
            return;
        }
        if self.act_in_trash(a) || self.refuse_in_archive(a) {
            return;
        }
        let clear = self.set.config.clear_selection_on_move;
        let page = self.areas.panels.iter().find(|p| p.0 == self.active).map_or(10, |p| p.1.height.saturating_sub(3).max(1)) as isize;
        match a {
            Action::Up => self.pm().by(-1, clear),
            Action::Down => self.pm().by(1, clear),
            Action::PageUp => self.pm().by(-page, clear),
            Action::PageDown => self.pm().by(page, clear),
            Action::Top => self.pm().go(0, clear),
            Action::Bottom => self.pm().go(usize::MAX, clear),
            Action::Parent => {
                let p = self.cwd();
                if let Some(up) = p.parent() {
                    self.cd(up.into(), Some(p.clone()));
                }
            }
            Action::EnterDir | Action::Open => {
                let Some(e) = self.panel().current().cloned() else { return };
                let arc = !e.broken && archive::is_archive(&e.name);
                if e.is_dir {
                    self.cd(e.path, None);
                } else if a == Action::EnterDir && arc && !self.set.config.enter_opens_files {
                    self.open_archive(e.path, None);
                } else if a == Action::Open || self.set.config.enter_opens_files {
                    if arc && self.ask_archive(&e) {
                        return;
                    }
                    if arcfs::is_inside(&e.path) {
                        return self.open_from_archive(e);
                    }
                    if self.play(&e.path) {
                        return;
                    }
                    let (cfg, open) = (self.set.config.clone(), self.set.open.clone());
                    self.bg(move |tx| {
                        let l = opener::plan(&e, &cfg, &open);
                        let _ = tx.send(Msg::Launch(e.path, l));
                    });
                }
            }
            Action::NewPanel => {
                let p = self.cwd();
                self.add_panel(p);
                if self.set.config.focus_new_panel {
                    self.active = self.panels.len() - 1;
                    self.focus = Focus::Files;
                }
            }
            Action::NextPanel | Action::PrevPanel => {
                let n = self.panels.len();
                self.active = if a == Action::NextPanel { (self.active + 1) % n } else { (self.active + n - 1) % n };
                self.focus = Focus::Files;
            }
            Action::ClosePanel => {
                if self.panels.len() > 1 {
                    let p = self.panels.remove(self.active);
                    p.cancel.cancel();
                    self.active = self.active.min(self.panels.len() - 1);
                } else {
                    self.say(tr!("это последняя панель; выход — q", "this is the last panel; press q to quit"));
                }
            }
            Action::FocusSidebar => self.focus = Focus::Sidebar,
            Action::FocusClipboard => {
                self.clip_open = true;
                self.focus = Focus::Clipboard;
            }
            Action::FocusProcesses => self.focus = Focus::Processes,
            Action::Player | Action::PlayPause | Action::NextSong | Action::PrevSong => self.music_action(a),
            Action::SpeedLimit => self.open_limit(None),
            Action::ToggleRunner => self.toggle_runner(),
            Action::ZoomRunner => {
                self.runner_view = match self.runner_view {
                    RunnerView::Full => RunnerView::Split,
                    _ => RunnerView::Full,
                };
                self.focus_runner();
            }
            Action::LeaveRunner => {}
            Action::ZoomPreview => {
                self.focus = Focus::Files;
                self.preview_big = true;
            }
            Action::PreviewWider | Action::PreviewNarrower => {
                let (now, total) = (self.areas.preview.width, self.areas.top.width);
                if now == 0 {
                    self.say(tr!("окно узкое, превью скрыто; z — на весь экран", "the window is narrow, so the preview is hidden; z shows it full screen"));
                } else {
                    let step = (total / 20).max(2);
                    self.resize_preview(if a == Action::PreviewWider { now + step } else { now.saturating_sub(step) });
                    self.save_layout();
                }
            }
            Action::PreviewDown => self.scroll_preview(self.half_page()),
            Action::PreviewUp => self.scroll_preview(-self.half_page()),
            Action::Cut | Action::Copy => {
                let v = self.panel().targets();
                if !v.is_empty() {
                    self.take_to_clip(v, a == Action::Cut);
                }
            }
            Action::PasteOver | Action::PasteNew => {
                let policy = if a == Action::PasteOver { Conflict::Overwrite } else { Conflict::Rename };
                self.paste(policy, None);
            }
            Action::Create => self.input(tr!("Создать: файл или каталог/", "New: file or folder/"), Edit::default(), Purpose::Create),
            Action::Rename => {
                let v = self.panel().targets();
                match v.as_slice() {
                    [] => {}
                    [p] => {
                        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        if p.file_name().and_then(|n| n.to_str()).is_none() {
                            self.err(tr!("имя не в UTF-8: переименуйте файл в терминале", "the name is not UTF-8: rename the file in a terminal"));
                            return;
                        }
                        let (stem, _) = easy_tui_core::naming::split_name(&name, p.is_dir());
                        let n = stem.chars().count();
                        self.input(tr!("Переименовать", "Rename"), Edit::selected(&name, n), Purpose::Rename(p.clone()));
                    }
                    _ => match opener::editor(&self.set.open) {
                        Some(e) => self.suspend = Some(Suspend::BulkRename(v, e)),
                        None => self.err(tr!("для пакетного переименования нужен редактор ($EDITOR)", "bulk rename needs an editor ($EDITOR)")),
                    },
                }
            }
            Action::Trash | Action::Delete => {
                let v = self.panel().targets();
                if v.is_empty() {
                    return;
                }
                self.throw_away(v, a, false);
            }
            Action::Edit => self.open_editor(),
            Action::EmptyTrash => {} // обработано в act_in_trash
            Action::Undo => match self.undo.last_useful() {
                None => self.say(tr!("отменять нечего", "nothing to undo")),
                Some(e) => {
                    let lines = e.steps.iter().rev().flat_map(|s| s.lines()).collect();
                    let mut title = undo::title(&e.steps).to_string();
                    if e.old {
                        // действие из прошлого запуска легко забыть, поэтому с датой
                        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(e.time.max(0) as u64);
                        title += &format!(" · {}", preview::fmt_time(Some(t)));
                    }
                    self.modal = Some(Modal::Confirm { title, lines, yes: Yes::Undo });
                }
            },
            Action::DiskUsage => self.open_usage(self.cwd(), None),
            Action::Checksums => self.open_sums(),
            Action::SyncPanels => self.open_sync(),
            Action::Duplicates => self.open_dupes(),
            Action::Permissions => self.open_perms(),
            Action::Diff => self.open_diff(),
            Action::Versions => self.open_versions(),
            Action::Snapshot => self.open_snapshot(),
            Action::Tidy => self.open_tidy(false),
            Action::Convert => self.open_convert(),
            Action::Replace => self.open_replace(""),
            Action::Where => self.open_seek(),
            Action::RenameMany => self.open_renames(),
            Action::CopyPath => {
                let v: Vec<String> = self.panel().targets().iter().map(|p| p.display().to_string()).collect();
                self.copy_text(&v.join("\n"), tr!("путь скопирован", "path copied"));
            }
            Action::SelectAll => {
                let hidden = self.set.config.select_all_hidden;
                let p = self.pm();
                let v: Vec<PathBuf> =
                    p.view.iter().map(|i| &p.entries[*i]).filter(|e| hidden || !e.hidden).map(|e| e.path.clone()).collect();
                p.sel.select_all(v);
            }
            Action::ExtendUp => self.pm().extend(-1),
            Action::ExtendDown => self.pm().extend(1),
            Action::SkipUp => self.pm().skip(-1),
            Action::SkipDown => self.pm().skip(1),
            Action::Toggle => {
                let p = self.pm();
                if let Some(path) = p.current().map(|e| e.path.clone()) {
                    p.sel.toggle(&path);
                    p.skip(1);
                }
            }
            Action::Cancel => {
                self.focus = Focus::Files;
                let p = self.pm();
                if !p.filter.is_empty() || !p.search.is_empty() {
                    p.filter.clear();
                    p.search.clear();
                    p.rebuild();
                } else {
                    p.sel.clear();
                }
            }
            Action::Fzf => {
                let base = self.cwd();
                match proc::first(&self.set.config.tools.fzf, &["fzf"]) {
                    Some(bin) => self.suspend = Some(Suspend::Fzf(bin, base)),
                    None => self.finder(base),
                }
            }
            Action::ContentSearch => self.open_grep(),
            Action::Filter => {
                let e = Edit::new(&self.panel().filter);
                self.input("filter", e, Purpose::Filter);
            }
            Action::Search => {
                let c = self.panel().cursor;
                self.pm().search.clear();
                self.input("search", Edit::default(), Purpose::Search(c));
            }
            Action::SearchNext | Action::SearchPrev => {
                if !self.pm().find(a == Action::SearchPrev, false) {
                    self.say(tr!("совпадений нет; поиск — /", "no matches; press / to search"));
                }
            }
            Action::SortMtime => self.sort(SortBy::Mtime),
            Action::SortCtime => self.sort(SortBy::Ctime),
            Action::SortSize => self.sort(SortBy::Size),
            Action::SortName => self.sort(SortBy::Name),
            Action::Compress => {
                let names = self.panel().targets();
                let Some(first) = names.first() else { return };
                let base = if names.len() == 1 { first.as_path() } else { self.panel().path.as_path() };
                let base = base.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let stem = if names.len() == 1 { archive::stem(&base).to_string() } else { base };
                let stem = if stem.is_empty() { "archive".into() } else { stem };
                self.modal =
                    Some(Modal::Compress { names, name: Edit::new(&stem), format: 0, level: 5, password: Edit::default(), field: 0 });
            }
            Action::Extract => {
                if let Some(a) = arcfs::outer(&self.cwd()) {
                    return self.extract_window(vec![a]);
                }
                let v = self.panel().targets();
                let ok = |p: &PathBuf| archive::is_archive(&p.file_name().unwrap_or_default().to_string_lossy());
                if v.is_empty() || !v.iter().all(ok) {
                    self.err(tr!("выберите архивы для распаковки", "select archives to extract"));
                    return;
                }
                self.extract_window(v);
            }
            Action::GoHome => self.cd(dirs_home(), None),
            Action::GoDownloads => {
                let p = dirs::download_dir().unwrap_or_else(|| dirs_home().join("Downloads"));
                if p.is_dir() {
                    self.cd(p, None);
                } else {
                    self.err(trf!("каталога {} нет", "folder {} does not exist", p.display()));
                }
            }
            Action::GoFrequent => self.open_frequent(),
            Action::GoTrash => self.cd(trashcan::root().into(), None),
            Action::GoStorage => self.open_stores(),
            Action::GoConfig => {
                let c = &self.set.config.config_dir;
                let p = if !c.is_empty() { expand(c, &dirs_home()) } else { easy_tui_core::config::go_config_dir() };
                self.cd(p, None);
            }
            Action::GoTo => {
                self.modal = Some(Modal::GoTo { edit: Edit::default(), items: vec![], sel: None, gen: 0 });
                self.modal_changed();
            }
            Action::FollowLink => match self.panel().current().filter(|e| e.is_link).map(|e| std::fs::canonicalize(&e.path)) {
                Some(Ok(t)) => match t.parent() {
                    Some(d) => self.cd(d.into(), Some(t.clone())),
                    None => self.cd(t, None),
                },
                Some(Err(_)) => self.err(tr!("ссылка битая", "broken link")),
                None => self.say(tr!("под курсором не симлинк", "not a symlink")),
            },
            Action::Pin => {
                let p = self.cwd();
                let on = self.set.pins.toggle(&p);
                self.save_pins();
                self.side = self.side.min(self.side_items().len().saturating_sub(1));
                self.say(if on { tr!("закреплено", "pinned") } else { tr!("откреплено", "unpinned") });
            }
            Action::ToggleHidden => {
                let p = self.pm();
                p.show_hidden = !p.show_hidden;
                if !p.show_hidden {
                    // скрытое не должно остаться выделенным незаметно
                    let hidden: std::collections::HashSet<PathBuf> =
                        p.entries.iter().filter(|e| e.hidden).map(|e| e.path.clone()).collect();
                    p.sel.retain(|x| !hidden.contains(x));
                }
                p.rebuild();
            }
            Action::Refresh => {
                self.dir_sizes.clear();
                self.cache.clear();
                self.preview_key = None;
                self.reload_all();
                self.poll(true);
            }
            Action::EditKeys => self.edit_keys(),
            Action::Eject => self.open_eject(),
            Action::WhoHolds => self.who_holds(),
            Action::DriveTest => self.open_drive_test(),
            Action::Help => self.open_help(),
            Action::Quit => {
                let n = self.tasks.active();
                let up = self.storage.uploads();
                if n == 0 && up > 0 {
                    let lines = vec![tr!("Они сохранены на этом компьютере и дойдут,", "They are saved on this computer and will be uploaded").into(), tr!("когда вы снова подключите хранилище.", "when you connect this storage again.").into()];
                    let title = trf!("Выйти, не дождавшись выгрузки файлов: {up}", "Quit with files still uploading: {up}");
                    self.modal = Some(Modal::Confirm { title, lines, yes: Yes::Quit });
                } else if n == 0 {
                    self.quit = true;
                } else {
                    let on = || self.tasks.tasks.iter().filter(|t| t.active());
                    let mut lines: Vec<String> = on().map(|t| t.title.clone()).collect();
                    if on().any(|t| t.in_bytes() && matches!(t.kind, Kind::Copy | Kind::Move)) {
                        lines.push(String::new());
                        lines.push(tr!("Копирование можно будет продолжить после запуска.", "You can resume copying next time.").into());
                    }
                    self.modal = Some(Modal::Confirm { title: trf!("Прервать операции ({n}) и выйти", "Cancel operations ({n}) and quit"), lines, yes: Yes::Quit });
                }
            }
        }
    }

    /// Вставка: свой буфер или системный, смотря куда копировали позже. `text` — что прислал терминал.
    fn paste(&mut self, policy: Conflict, text: Option<String>) {
        let dest = self.cwd();
        if self.act_in_trash(Action::PasteNew) || self.refuse_in_archive(Action::PasteNew) {
            return;
        }
        if !sysclip::available() {
            return self.paste_own(dest, policy);
        }
        self.bg(move |tx| {
            let f = sysclip::read().map(|mut f| {
                f.items.retain(|p| p.symlink_metadata().is_ok());
                f
            });
            let _ = tx.send(Msg::System(f.filter(|f| !f.items.is_empty()), dest, policy, text));
        });
    }

    fn paste_own(&mut self, dest: PathBuf, policy: Conflict) {
        let Some(c) = &self.clip else {
            self.say(tr!("буфер пуст", "the clipboard is empty"));
            return;
        };
        let p = Pending { items: c.items.clone(), dest, cut: c.cut, source: Source::Own(c.gen), rows: vec![] };
        self.start_paste(p, policy);
    }

    fn on_system(&mut self, f: Option<Files>, dest: PathBuf, policy: Conflict, text: Option<String>) {
        let own = self.clip.as_ref().is_some_and(|c| text.as_ref().is_none_or(|t| same_text(&c.text, t)));
        // те же файлы лежали в системном буфере ещё до копирования в easy-tui
        let stale = |f: &Files| self.clip.as_ref().is_some_and(|c| c.stamp.as_ref() == Some(&f.stamp));
        match f.filter(|f| !stale(f) && text.as_ref().is_none_or(|t| sysclip::mentions(t, f))) {
            Some(f) => {
                let n = f.items.len();
                self.start_paste(Pending { items: f.items, dest, cut: f.cut, source: Source::System, rows: vec![] }, policy);
                self.say(trf!("вставка из системного буфера, объектов: {n}", "pasting from the system clipboard, items: {n}"));
            }
            None if own || text.is_none() => self.paste_own(dest, policy),
            // вне полей ввода текст игнорируем: иначе он сработал бы как набор команд
            None => self.say(tr!("в буфере обмена текст, а не файлы", "the clipboard holds text, not files")),
        }
    }

    pub fn submit(&mut self, j: Job) -> Arc<Task> {
        let t = self.tasks.submit(j);
        if self.focus != Focus::Processes {
            self.task_sel = self.tasks.tasks.len() - 1;
        }
        t
    }

    fn input(&mut self, title: &str, edit: Edit, purpose: Purpose) {
        self.modal = Some(Modal::Input { title: title.into(), edit, purpose });
    }

    fn sort(&mut self, by: SortBy) {
        let inv = self.set.config.sort_repeat_inverts;
        let i = self.active;
        let p = self.pm();
        p.sort.invert = inv && p.sort.by == by && !p.sort.invert;
        p.sort.by = by;
        p.resort();
        self.want_sizes(i);
    }

    // ---- встроенный терминал ----

    fn runner_size(&self) -> (u16, u16) {
        let r = self.areas.runner;
        if r.width > 2 { (r.height - 2, r.width - 2) } else { (24, 80) }
    }

    pub fn start_runner(&mut self, argv: Vec<String>, cwd: PathBuf, shell: bool) -> bool {
        let tx = self.tx.clone();
        let wake = move || {
            let _ = tx.send(Msg::Wake);
        };
        match Runner::spawn(&argv, &cwd, self.runner_size(), shell, wake) {
            Ok(r) => {
                self.runner = Some(r);
                true
            }
            Err(e) => {
                self.runner_view = RunnerView::Hidden;
                self.err(trf!("терминал: {e:#}", "terminal: {e:#}"));
                false
            }
        }
    }

    fn focus_runner(&mut self) {
        let cwd = self.real_cwd();
        if self.runner.as_ref().is_none_or(|r| !r.is_alive()) {
            self.runner = self.parked.take().filter(Runner::is_alive);
        }
        if self.runner.is_none() {
            let sh = default_shell(&self.set.config.shell);
            if !self.start_runner(sh, cwd, true) {
                return;
            }
        } else if self.set.config.terminal_sync_cwd {
            if let Some(r) = &mut self.runner {
                r.sync_cwd(&cwd);
            }
        }
        self.focus = Focus::Runner;
    }

    fn toggle_runner(&mut self) {
        let dead = self.runner.as_ref().is_some_and(|r| !r.is_alive());
        if dead && self.runner_view != RunnerView::Hidden {
            self.close_runner();
        } else if dead {
            self.runner_view = RunnerView::Split; // команда закончилась, пока её окно было спрятано
        } else if self.runner_view == RunnerView::Hidden {
            self.runner_view = RunnerView::Split;
            self.focus_runner();
        } else {
            self.runner_view = RunnerView::Hidden; // процесс продолжает работать
        }
    }

    pub fn launch(&mut self, path: PathBuf, l: Launch) {
        let cwd = path.parent().map_or_else(|| self.cwd(), Path::to_path_buf);
        match l {
            Launch::Fail(e) => self.err(e),
            Launch::AskExec => self.modal = Some(Modal::Exec { path, sel: 0 }),
            Launch::Run(RunMode::Detach, v) => match opener::detach(&v, &cwd) {
                Ok(()) => self.say(trf!("открыто: {}", "opened: {}", v[0])),
                Err(e) => self.err(format!("{}: {e}", v[0])),
            },
            Launch::Run(RunMode::Suspend, v) => self.suspend = Some(Suspend::Command(v, cwd)),
            Launch::Run(RunMode::Terminal, v) => {
                if self.runner.as_ref().is_some_and(|r| r.is_alive()) {
                    // занятый терминал не отбираем: команда уходит в его оболочку, если она свободна
                    let line = v.iter().map(|a| crate::runner::quote(a)).collect::<Vec<_>>().join(" ");
                    if !self.runner.as_ref().is_some_and(|r| r.run_line(&line)) {
                        self.err(tr!("встроенный терминал занят другой программой", "the built-in terminal is busy with another program"));
                        return;
                    }
                } else if !self.start_runner(v, cwd, false) {
                    return;
                }
                if self.runner_view == RunnerView::Hidden {
                    self.runner_view = RunnerView::Split;
                }
                self.focus = Focus::Runner;
            }
        }
    }

    // ---- поиск по дереву ----

    /// `query` — искать файлы с таким содержимым; иначе все пути под `base`.
    fn finder(&mut self, base: PathBuf) {
        self.gen += 1;
        let gen = self.gen;
        let items = Arc::new(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        let (title, warn) = (tr!("Поиск", "Search").into(), Some(tr!("fzf не найден — работает встроенный поиск", "fzf not found, using the built-in search").to_string()));
        self.modal = Some(Modal::Find(Finder {
            title,
            edit: Edit::default(),
            base: base.clone(),
            items: items.clone(),
            shown: vec![],
            total: 0,
            sel: 0,
            walking: true,
            warn,
            cancel: cancel.clone(),
            gen,
            matching: false,
            stale: false,
        }));
        self.bg(move |tx| {
            let mut last = Instant::now();
            walk(&base, &cancel, |p| {
                let mut v = items.lock().unwrap();
                v.push(p);
                let full = v.len() >= 500_000;
                drop(v);
                if last.elapsed() > Duration::from_millis(150) {
                    last = Instant::now();
                    let _ = tx.send(Msg::Walked(gen, false));
                }
                !full
            });
            let _ = tx.send(Msg::Walked(gen, true));
        });
    }

    fn rematch(&mut self) {
        let Some(Modal::Find(f)) = &mut self.modal else { return };
        if f.matching || !f.stale {
            return;
        }
        f.matching = true;
        f.stale = false;
        let (items, q, gen) = (f.items.clone(), f.edit.get(), f.gen);
        self.bg(move |tx| {
            use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
            use nucleo_matcher::{Config, Matcher, Utf32Str};
            let v = items.lock().unwrap();
            let mut m = Matcher::new(Config::DEFAULT.match_paths());
            let pat = Pattern::parse(&q, CaseMatching::Smart, Normalization::Smart);
            let mut buf = Vec::new();
            let mut hits: Vec<(u32, &String)> =
                v.iter().filter_map(|s| pat.score(Utf32Str::new(s, &mut buf), &mut m).map(|n| (n, s))).collect();
            let total = hits.len();
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
            let top = hits.into_iter().take(200).map(|h| h.1.clone()).collect();
            let _ = tx.send(Msg::Matched(gen, total, top));
        });
    }

    /// Переход к найденному: каталог — войти, файл — встать на него.
    pub fn jump(&mut self, p: PathBuf) {
        self.focus = Focus::Files;
        if p.is_dir() || arcfs::stat(&p).is_some_and(|s| s.is_dir) {
            self.cd(p, None);
        } else if let Some(d) = p.parent() {
            if self.panel().current().is_none_or(|e| e.path != p) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                self.pm().show_hidden = true;
            }
            self.cd(d.into(), Some(p.clone()));
        }
    }

    // ---- диалоги ----

    /// Текст в диалоге изменился: обновить живой фильтр, поиск или подсказки.
    fn modal_changed(&mut self) {
        match &mut self.modal {
            Some(Modal::Input { edit, purpose: Purpose::Filter, .. }) => {
                let s = edit.get();
                let p = &mut self.panels[self.active];
                p.filter = s;
                p.rebuild();
            }
            Some(Modal::Input { edit, purpose: Purpose::Search(from), .. }) => {
                let p = &mut self.panels[self.active];
                p.search = edit.get();
                p.cursor = *from;
                p.find(false, true);
            }
            Some(Modal::Grep(_)) => self.start_grep(Duration::from_millis(150)),
            Some(Modal::Renames(w)) => w.update(),
            Some(Modal::Seek(_) | Modal::Replace(_)) => {
                let mut m = self.modal.take();
                match &mut m {
                    Some(Modal::Seek(w)) => self.seek(w, Duration::ZERO),
                    Some(Modal::Replace(w)) if w.field == 0 => self.look_for(w, Duration::ZERO),
                    _ => {}
                }
                self.modal = m;
            }
            Some(Modal::Find(f)) => {
                f.stale = true;
                f.sel = 0;
                self.rematch();
            }
            Some(Modal::Help(_)) => self.help_changed(),
            Some(Modal::Frequent(_)) => self.frequent_changed(),
            Some(Modal::GoTo { edit, gen, .. }) => {
                self.gen += 1;
                *gen = self.gen;
                let (s, g, base) = (edit.get(), self.gen, self.panels[self.active].path.clone());
                let hist: Vec<PathBuf> = self.history.iter().rev().take(200).cloned().collect();
                self.bg(move |tx| {
                    let _ = tx.send(Msg::Suggest(g, suggest(&s, &base, &hist)));
                });
            }
            _ => {}
        }
    }

    fn modal_key(&mut self, raw: Key, k: Key) {
        let Some(mut m) = self.modal.take() else { return };
        if let Modal::Stores(w) = &mut m {
            if self.stores_key(w, raw, k) {
                self.modal = Some(m);
            }
            return;
        }
        if let Modal::Tool(t) = &mut m {
            if self.tool_key(t, raw, k) {
                self.modal = Some(m);
            }
            return;
        }
        // команда из F1 может открыть своё окно: оно важнее закрывающегося
        let mut query = None;
        let rest = match &mut m {
            Modal::Help(h) if k.code != Code::Esc => Some(self.help_key(h, raw, k)),
            Modal::Frequent(w) if k.code != Code::Esc => Some(self.frequent_key(w, raw, k)),
            Modal::Diff(d) => Some(self.diff_key(d, k)),
            Modal::Versions(v) => Some(self.versions_key(v, k)),
            Modal::Grep(g) => {
                query = Some(g.edit.get());
                Some(self.grep_key(g, raw, k))
            }
            Modal::Task { id, scroll } => Some(self.details_key(id, scroll, k)),
            Modal::Limit(l) => Some(self.limit_key(l, raw, k)),
            Modal::Holders(h) => Some(self.holders_key(h, k)),
            Modal::Drive(c) => Some(self.drive_key(c, k)),
            Modal::Convert(c) => Some(self.convert_key(c, k)),
            Modal::Seek(w) => Some(self.seek_key(w, raw, k)),
            Modal::Replace(w) => Some(self.replace_key(w, raw, k)),
            Modal::Renames(w) => Some(self.renames_key(w, raw, k)),
            _ => None,
        };
        if let Some(keep) = rest {
            if keep {
                self.modal = Some(m);
                match query {
                    Some(q) => self.grep_moved(&q),
                    None => self.versions_moved(),
                }
            }
            return;
        }
        if k.code == Code::Esc {
            match m {
                Modal::Input { purpose: Purpose::Filter, .. } => {
                    self.pm().filter.clear();
                    self.pm().rebuild();
                }
                Modal::Input { purpose: Purpose::Search(from), .. } => {
                    self.pm().search.clear();
                    self.pm().cursor = from;
                }
                _ => {}
            }
            return;
        }
        let enter = k.code == Code::Enter;
        let mut changed = false;
        match &mut m {
            Modal::Stores(_) | Modal::Tool(_) | Modal::Help(_) | Modal::Frequent(_) | Modal::Diff(_) | Modal::Versions(_) | Modal::Grep(_) | Modal::Task { .. } | Modal::Limit(_) | Modal::Holders(_) | Modal::Drive(_) | Modal::Convert(_) | Modal::Seek(_) | Modal::Replace(_) | Modal::Renames(_) => {} // обработано выше
            Modal::Archive { path, sel } => {
                let pick = match k.code {
                    Code::Up | Code::Char('k') => {
                        *sel = (*sel + 2) % 3;
                        None
                    }
                    Code::Down | Code::Char('j') | Code::Tab => {
                        *sel = (*sel + 1) % 3;
                        None
                    }
                    Code::Char(c @ '1'..='3') => Some(c as usize - '1' as usize),
                    Code::Enter => Some(*sel),
                    _ => None,
                };
                if let Some(i) = pick {
                    self.choose_archive(path.clone(), i);
                    return;
                }
            }
            Modal::Text { scroll, .. } => match k.code {
                Code::Up | Code::Char('k') => *scroll = scroll.saturating_sub(1),
                Code::Down | Code::Char('j') => *scroll += 1,
                Code::Enter | Code::Char('q') => return,
                _ => {}
            },
            Modal::Confirm { .. } => {
                if enter || k.code == Code::Char('y') {
                    if let Modal::Confirm { yes, .. } = m {
                        self.confirmed(yes);
                    }
                    return;
                }
                if k.code == Code::Char('n') || k.code == Code::Char('q') {
                    return;
                }
            }
            Modal::Exec { path, sel } => match k.code {
                Code::Up | Code::Char('k') => *sel = (*sel + 2) % 3,
                Code::Down | Code::Char('j') | Code::Tab => *sel = (*sel + 1) % 3,
                Code::Enter => {
                    let p = path.display().to_string();
                    let l = match sel {
                        0 => Launch::Run(RunMode::Terminal, vec![p]),
                        1 => Launch::Run(RunMode::Suspend, vec![p]),
                        _ => match opener::editor(&self.set.open) {
                            Some(mut v) => {
                                v.push(p);
                                Launch::Run(RunMode::Suspend, v)
                            }
                            None => Launch::Fail(tr!("редактор не найден", "no editor found").into()),
                        },
                    };
                    self.launch(path.clone(), l);
                    return;
                }
                _ => {}
            },
            Modal::Drop { sel, .. } => {
                match k.code {
                    Code::Up | Code::Char('k') => *sel = (*sel + 2) % 3,
                    Code::Down | Code::Char('j') | Code::Tab => *sel = (*sel + 1) % 3,
                    _ => {}
                }
                let pick = match k.code {
                    Code::Enter => Some(*sel),
                    Code::Char('m') => Some(0),
                    Code::Char('c') => Some(1),
                    _ => None,
                };
                if let Some(i) = pick {
                    if let Modal::Drop { items, dest, .. } = m {
                        self.choose_drop(items, dest, i);
                    }
                    return;
                }
            }
            Modal::Input { edit, purpose, .. } => {
                if enter {
                    let s = edit.get();
                    if let Modal::Input { purpose, .. } = m {
                        self.entered(s, purpose);
                    }
                    return;
                }
                // список под живым фильтром можно листать, не закрывая поле
                if matches!(purpose, Purpose::Filter) && matches!(k.code, Code::Up | Code::Down) {
                    self.pm().by(if k.code == Code::Up { -1 } else { 1 }, false);
                } else {
                    changed = edit.key(raw);
                }
            }
            Modal::Compress { names, name, format, level, password, field } => {
                let n = archive::FORMATS.len();
                match k.code {
                    Code::Tab | Code::Down if !(k.code == Code::Tab && k.shift) => *field = (*field + 1) % 4,
                    Code::Tab | Code::Up => *field = (*field + 3) % 4,
                    Code::Left if *field == 1 => *format = (*format + n - 1) % n,
                    Code::Right if *field == 1 => *format = (*format + 1) % n,
                    Code::Left if *field == 2 => *level = level.saturating_sub(1),
                    Code::Right if *field == 2 => *level = (*level + 1).min(9),
                    Code::Enter => {
                        let f = archive::FORMATS[*format];
                        let out = format!("{}.{f}", name.get());
                        if !rename::valid_name(&out) || name.text.is_empty() {
                            self.err(tr!("недопустимое имя архива", "invalid archive name"));
                        } else {
                            let pw = password.get();
                            let job = Job::Compress(Compress {
                                dir: names[0].parent().unwrap_or(Path::new("/")).into(),
                                names: names.iter().filter_map(|p| p.file_name()).map(|n| n.to_os_string()).collect(),
                                out_name: out,
                                format: f.into(),
                                level: *level,
                                password: (!pw.is_empty()).then_some(pw),
                            });
                            self.pm().sel.clear();
                            self.submit(job);
                            return;
                        }
                    }
                    _ if *field == 0 => changed = name.key(raw),
                    _ if *field == 3 => changed = password.key(raw),
                    _ => {}
                }
            }
            Modal::Extract { archives, dest, to, overwrite, password, field, .. } => match k.code {
                Code::Tab | Code::Down if !(k.code == Code::Tab && k.shift) => *field = (*field + 1) % 3,
                Code::Tab | Code::Up => *field = (*field + 2) % 3,
                Code::Left | Code::Right | Code::Char(' ') if *field == 0 => {
                    *to = if *to == ExtractTo::Here { ExtractTo::Subdir } else { ExtractTo::Here };
                }
                Code::Left | Code::Right | Code::Char(' ') if *field == 1 => *overwrite = !*overwrite,
                Code::Enter => {
                    let pw = password.get();
                    for a in std::mem::take(archives) {
                        let password = (!pw.is_empty()).then(|| pw.clone());
                        self.submit(Job::Extract(Extract { archive: a, dest: dest.clone(), to: *to, overwrite: *overwrite, password }));
                    }
                    self.pm().sel.clear();
                    return;
                }
                _ if *field == 2 => changed = password.key(raw),
                _ => {}
            },
            Modal::GoTo { edit, items, sel, .. } => match k.code {
                Code::Down => *sel = Some(sel.map_or(0, |s| (s + 1).min(items.len().saturating_sub(1)))),
                Code::Up => *sel = sel.and_then(|s| s.checked_sub(1)),
                Code::Tab => {
                    if let Some(s) = items.get(sel.unwrap_or(0)) {
                        *edit = Edit::new(&format!("{}/", s.trim_end_matches('/')));
                        changed = true;
                    }
                }
                Code::Enter => {
                    let s = sel.and_then(|i| items.get(i).cloned()).unwrap_or_else(|| edit.get());
                    if !s.is_empty() {
                        let p = expand(&s, &self.panel().path);
                        self.jump(p);
                    }
                    return;
                }
                _ => changed = edit.key(raw),
            },
            Modal::Find(f) => match k.code {
                Code::Down => f.sel = (f.sel + 1).min(f.shown.len().saturating_sub(1)),
                Code::Up => f.sel = f.sel.saturating_sub(1),
                Code::PageDown => f.sel = (f.sel + 10).min(f.shown.len().saturating_sub(1)),
                Code::PageUp => f.sel = f.sel.saturating_sub(10),
                Code::Enter => {
                    if let Some(s) = f.shown.get(f.sel) {
                        let p = f.base.join(s);
                        self.jump(p);
                    }
                    return;
                }
                _ => changed = f.edit.key(raw),
            },
        }
        self.modal = Some(m);
        if changed {
            self.modal_changed();
        }
    }

    fn confirmed(&mut self, y: Yes) {
        match y {
            Yes::Eject(name, d) => self.do_eject(name, d),
            Yes::Delete(v) => {
                self.pm().sel.clear();
                self.submit(Job::Delete(v));
            }
            Yes::Trash(v) => {
                self.pm().sel.clear();
                self.submit(Job::Trash(v));
            }
            Yes::Purge(v) => {
                self.pm().sel.clear();
                self.submit(Job::Purge(v));
            }
            Yes::Quit => self.quit = true,
            Yes::Undo => match self.undo.take() {
                Taken::Entry(e) => {
                    let t = self.submit(Job::Undo(e.steps));
                    self.undoing.push((t.id, e.tries));
                }
                Taken::Gone => self.say(tr!("это уже отменено в другом окне easy-tui", "already undone in another easy-tui window")),
                Taken::Empty => {}
            },
            Yes::Forget(name, nfs) => self.forget_store(name, nfs),
            Yes::Receive(tx) => {
                let _ = tx.send(true);
            }
        }
    }

    fn entered(&mut self, s: String, purpose: Purpose) {
        match purpose {
            Purpose::Filter => {}
            Purpose::RestoreTo(v) => self.restore_to(v, &s),
            Purpose::ArchivePassword { path, open } => self.archive_password(path, open, s),
            Purpose::Search(_) => {
                if !s.is_empty() && !self.pm().find(false, true) {
                    self.say(tr!("совпадений нет", "no matches"));
                }
            }
            Purpose::Create => {
                let dir = self.cwd();
                self.bg(move |tx| {
                    let _ = tx.send(Msg::Did(create(&dir, &s).map(Some).map_err(|e| format!("{e:#}"))));
                });
            }
            Purpose::Rename(from) => {
                if !rename::valid_name(&s) {
                    self.err(trf!("недопустимое имя «{s}»", "invalid name “{s}”"));
                    return;
                }
                self.pm().sel.clear();
                self.bg(move |tx| {
                    let to = from.with_file_name(&s);
                    let r = rename::rename_one(&from, &to).map_err(|e| format!("{e:#}"));
                    if r.is_ok() && from != to {
                        let _ = tx.send(Msg::Undoable(Undo::Renamed(vec![(to.clone(), from)])));
                    }
                    let r = r.map(|_| Some(to));
                    let _ = tx.send(Msg::Did(r));
                });
            }
        }
    }

    pub fn after_suspend(&mut self, r: Result<Option<PathBuf>, String>) {
        match r {
            Ok(Some(p)) => self.jump(p),
            Ok(None) => self.reload_all(),
            Err(e) => {
                self.err(e);
                self.reload_all();
            }
        }
        self.preview_key = None;
        self.reload_keys();
    }

    /// Нужна ли частая перерисовка.
    pub fn animating(&self) -> bool {
        self.tasks.tasks.iter().any(|t| t.active() && !t.paused())
            || self.editor.as_ref().is_some_and(|e| e.painting)
            || self.preview_since.elapsed() < Duration::from_millis(400)
            || matches!(&self.modal, Some(Modal::Find(f)) if f.walking)
            || matches!(&self.modal, Some(Modal::Grep(g)) if g.busy)
            || matches!(&self.modal, Some(Modal::Seek(w)) if w.busy)
            || matches!(&self.modal, Some(Modal::Replace(w)) if w.busy)
            || matches!(&self.modal, Some(Modal::Renames(w)) if w.busy)
            || matches!(&self.modal, Some(Modal::Tool(t)) if t.busy)
            || matches!(&self.modal, Some(Modal::Convert(c)) if c.busy)
            || matches!(&self.modal, Some(Modal::Diff(d)) if d.busy)
            || matches!(&self.modal, Some(Modal::Versions(v)) if v.busy)
    }

    pub fn shutdown(&mut self) {
        self.stop_music();
        self.save_session(true);
        if let Some(c) = &self.mounting {
            c.cancel();
        }
        self.preview_cancel.cancel();
        for p in &self.panels {
            p.cancel.cancel();
        }
        self.modal = None;
        self.receiving = None;
        if let Some(t) = self.receiver.take() {
            let until = Instant::now() + Duration::from_secs(3);
            while !t.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.tasks.shutdown(Duration::from_secs(5));
        // прерванные операции успели сделать часть: её можно будет вернуть после запуска
        for t in self.tasks.tasks.clone() {
            if !t.active() && !self.staging.iter().any(|s| s.0 == t.id) {
                self.remember(t.take_undo(), 0);
            }
        }
        for (_, d) in self.staging.drain(..) {
            let _ = std::fs::remove_dir_all(d);
        }
        self.runner = None;
        self.parked = None;
        arcfs::clear();
        self.storage.shutdown();
    }

    pub fn take_dirty(&self) {
        if let Some(r) = &self.runner {
            r.dirty.store(false, Ordering::Release);
        }
    }

    pub fn is_cut(&self, p: &Path) -> bool {
        self.clip.as_ref().is_some_and(|c| c.cut && c.items.iter().any(|x| x == p))
    }

    /// Превью в точности для текущего файла уже готово.
    pub fn preview_ready(&self) -> bool {
        self.preview_key.as_ref().is_some_and(|k| self.cache.iter().any(|c| c.0 == *k))
    }

    /// Какая картинка будет на экране в следующем кадре.
    pub fn visible_image(&self) -> Option<u64> {
        let covered = self.modal.is_some() || self.editor.is_some() || self.runner_view == RunnerView::Full;
        self.preview.as_ref().filter(|_| !covered).and_then(|p| p.image.as_ref()).map(|i| i.id)
    }

    pub fn image_needs_clear(&self) -> bool {
        use ratatui_image::picker::ProtocolType::{Iterm2, Sixel};
        self.env.picker.as_ref().is_some_and(|p| matches!(p.protocol_type(), Sixel | Iterm2))
    }
}

/// Пути одной строкой: о вставке нескольких строк и длинного текста терминал переспрашивает.
fn clip_text(v: &[PathBuf]) -> String {
    let quote = |p: &PathBuf| format!("\"{}\"", p.display());
    let all = v.iter().map(quote).collect::<Vec<_>>().join(" ");
    if all.len() < 4000 { all } else { v.first().map(quote).unwrap_or_default() }
}

/// Терминал и буфер могут добавить метку Юникода или убрать пробелы по краям.
fn same_text(a: &str, b: &str) -> bool {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control() && *c != '\u{feff}').collect::<String>().trim().to_string();
    !clean(a).is_empty() && clean(a) == clean(b)
}

fn modal_edit(m: &mut Modal) -> Option<&mut Edit> {
    match m {
        Modal::Help(h) => Some(&mut h.filter),
        Modal::Frequent(w) => Some(&mut w.edit),
        Modal::Input { edit, .. } | Modal::GoTo { edit, .. } => Some(edit),
        Modal::Compress { name, password, field, .. } => match field {
            0 => Some(name),
            3 => Some(password),
            _ => None,
        },
        Modal::Extract { password, field: 2, .. } => Some(password),
        Modal::Find(f) => Some(&mut f.edit),
        Modal::Grep(g) => Some(&mut g.edit),
        Modal::Seek(w) if w.field == 0 => Some(&mut w.name),
        Modal::Replace(w) => match w.field {
            0 => Some(&mut w.find),
            1 => Some(&mut w.with),
            _ => None,
        },
        Modal::Renames(w) => w.edits.get_mut(w.field),
        Modal::Stores(w) if w.busy.is_none() => w.form.get_mut(w.field),
        _ => None,
    }
}

/// Создаёт файл или, если имя кончается на `/`, каталог. Промежуточные каталоги — тоже.
pub fn create(dir: &Path, s: &str) -> anyhow::Result<PathBuf> {
    use std::path::Component;
    let is_dir = s.ends_with('/') || (cfg!(windows) && s.ends_with('\\'));
    let rel = Path::new(s);
    if rel.components().next().is_none() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        anyhow::bail!("{}", trf!("недопустимое имя «{s}»", "invalid name “{s}”"));
    }
    if let Some(why) = storage::refuses_files(dir).filter(|_| !is_dir && rel.components().count() == 1) {
        anyhow::bail!("{why}");
    }
    let p = dir.join(rel);
    if p.symlink_metadata().is_ok() {
        anyhow::bail!("{}", trf!("«{s}» уже существует", "“{s}” already exists"));
    }
    if is_dir {
        std::fs::create_dir_all(&p)?;
    } else {
        std::fs::create_dir_all(p.parent().unwrap_or(dir))?;
        std::fs::OpenOptions::new().write(true).create_new(true).open(&p)?;
    }
    // встать нужно на то, что видно в текущей панели
    Ok(dir.join(rel.components().next().expect("not empty")))
}

/// Обход дерева в ширину; `f` возвращает `false`, чтобы остановиться.
pub fn walk(base: &Path, cancel: &CancellationToken, mut f: impl FnMut(String) -> bool) {
    let mut q = std::collections::VecDeque::from([base.to_path_buf()]);
    while let Some(d) = q.pop_front() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if cancel.is_cancelled() {
                return;
            }
            let p = e.path();
            if let Ok(r) = p.strip_prefix(base) {
                if !f(r.to_string_lossy().into_owned()) {
                    return;
                }
            }
            // каталоги систем контроля версий только засоряют поиск
            if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name() != ".git" {
                q.push_back(p);
            }
        }
    }
}

/// Подсказки `g space`: подкаталоги набранного пути, затем подходящая история.
fn suggest(s: &str, base: &Path, hist: &[PathBuf]) -> Vec<String> {
    let cut = s.rfind('/').map_or(0, |i| i + 1);
    let (head, tail) = s.split_at(cut);
    let dir = if head.is_empty() { base.to_path_buf() } else { expand(head, base) };
    let low = tail.to_lowercase();
    let mut v: Vec<String> = Vec::new();
    if s != "~" {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.to_lowercase().starts_with(&low) && (low.starts_with('.') || !n.starts_with('.')) && e.path().is_dir() {
                v.push(format!("{head}{n}"));
            }
        }
    }
    v.sort_by(|a, b| entry::natural_cmp(a, b));
    v.truncate(100);
    let ls = s.to_lowercase();
    v.extend(hist.iter().map(|p| p.display().to_string()).filter(|p| p.to_lowercase().contains(&ls)).take(20));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_checks_names() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(create(d.path(), "a/b/").unwrap(), d.path().join("a"));
        assert!(d.path().join("a/b").is_dir());
        create(d.path(), "f.txt").unwrap();
        for bad in ["", "/etc/x", "../x", "f.txt", "a/"] {
            assert!(create(d.path(), bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn own_files_are_recognized_in_pasted_text() {
        let v: Vec<PathBuf> = vec!["/a/мой файл".into(), "/b".into()];
        let t = clip_text(&v);
        assert!(same_text(&t, &format!("\u{feff}{t}\r\n")) && !same_text(&t, "/b") && !same_text("", ""));
        assert!(clip_text(&vec![PathBuf::from("/длинный путь"); 1000]).len() < 100);
    }

    #[test]
    fn paths_and_suggestions() {
        assert_eq!(expand("../x/./y", Path::new("/a/b")), Path::new("/a/x/y"));
        assert_eq!(expand("/z", Path::new("/a")), Path::new("/z"));
        let d = tempfile::tempdir().unwrap();
        for n in ["src", "srv", ".hid", "x"] {
            std::fs::create_dir(d.path().join(n)).unwrap();
        }
        assert_eq!(suggest("s", d.path(), &[]), ["src", "srv"]);
        assert_eq!(suggest(".", d.path(), &[]), [".hid"]);
        assert_eq!(suggest("zz", d.path(), &["/var/zz".into()]), ["/var/zz"]);
    }
}
