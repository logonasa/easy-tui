//! Клавиши, аккорды, свои команды и `keymap.toml`.
use crate::config::RunMode;
use crate::lang;
use crate::{tr, trf};
use anyhow::{bail, Result};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Code {
    Char(char),
    F(u8),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
    Tab,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub code: Code,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Буква на той же физической клавише в раскладке ЙЦУКЕН.
pub(crate) fn from_cyrillic(c: char) -> Option<char> {
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    let low = c.to_lowercase().next()?;
    let e = EN.chars().nth(RU.chars().position(|r| r == low)?)?;
    Some(if low != c { e.to_ascii_uppercase() } else { e })
}

impl Key {
    pub fn new(code: Code) -> Key {
        Key { code, ctrl: false, alt: false, shift: false }
    }

    /// Приводит разные способы записи одной клавиши к одному виду, чтобы обычный терминал
    /// и протокол Kitty давали одинаковый результат.
    pub fn normalized(mut self) -> Key {
        if let Code::Char(c) = self.code {
            let mut c = from_cyrillic(c).unwrap_or(c);
            if self.ctrl {
                // без Kitty-протокола Ctrl+] приходит байтом 0x1D и читается как Ctrl+5
                if c == '5' {
                    c = ']';
                }
                if c.is_ascii_uppercase() {
                    self.shift = true;
                    c = c.to_ascii_lowercase();
                }
            } else {
                if self.shift {
                    c = c.to_uppercase().next().unwrap_or(c);
                }
                self.shift = false; // регистр уже в самом символе
            }
            self.code = Code::Char(c);
        }
        self
    }

    pub fn parse(s: &str) -> Result<Key, String> {
        let mut k = Key::new(Code::Esc);
        let mut rest = s;
        loop {
            let low = rest.to_lowercase();
            let (flag, n) = if low.starts_with("ctrl+") && low.len() > 5 {
                (&mut k.ctrl, 5)
            } else if low.starts_with("alt+") && low.len() > 4 {
                (&mut k.alt, 4)
            } else if low.starts_with("shift+") && low.len() > 6 {
                (&mut k.shift, 6)
            } else {
                break;
            };
            *flag = true;
            rest = &rest[n..];
        }
        let mut it = rest.chars();
        k.code = match (it.next(), it.next()) {
            (Some(c), None) => Code::Char(c),
            _ => match rest.to_lowercase().as_str() {
                "up" => Code::Up,
                "down" => Code::Down,
                "left" => Code::Left,
                "right" => Code::Right,
                "enter" => Code::Enter,
                "esc" => Code::Esc,
                "tab" => Code::Tab,
                "space" => Code::Char(' '),
                "backspace" => Code::Backspace,
                "delete" => Code::Delete,
                "insert" => Code::Insert,
                "home" => Code::Home,
                "end" => Code::End,
                "pageup" => Code::PageUp,
                "pagedown" => Code::PageDown,
                f if f.starts_with('f') && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => {
                    Code::F(f[1..].parse().unwrap())
                }
                _ => return Err(trf!("неизвестная клавиша «{s}»", "unknown key “{s}”")),
            },
        };
        Ok(k.normalized())
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        match self.code {
            Code::Char(' ') => f.write_str("Space"),
            Code::Char(c) => write!(f, "{c}"),
            Code::F(n) => write!(f, "F{n}"),
            Code::Up => f.write_str("↑"),
            Code::Down => f.write_str("↓"),
            Code::Left => f.write_str("←"),
            Code::Right => f.write_str("→"),
            c => write!(f, "{c:?}"),
        }
    }
}

macro_rules! actions {
    ($($cat:literal { $($id:ident $name:literal [$($key:literal),*] $desc:literal;)* })*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Action { $($($id,)*)* }
        pub struct Info {
            pub action: Action,
            pub name: &'static str,
            pub category: &'static str,
            pub desc: &'static str,
            pub keys: &'static [&'static str],
        }
        pub const ACTIONS: &[Info] = &[$($(Info {
            action: Action::$id, name: $name, category: $cat, desc: $desc, keys: &[$($key),*],
        },)*)*];
    };
}

actions! {
    "Навигация" {
        Up "up" ["up", "k"] "Вверх";
        Down "down" ["down", "j"] "Вниз";
        Parent "parent" ["left", "h", "backspace"] "Родительский каталог";
        EnterDir "enter_dir" ["right", "l"] "Войти в каталог";
        Top "top" ["g g", "home"] "В начало списка";
        Bottom "bottom" ["G", "end"] "В конец списка";
        PageUp "page_up" ["pageup", "ctrl+u"] "На страницу вверх";
        PageDown "page_down" ["pagedown", "ctrl+d"] "На страницу вниз";
        Open "open" ["enter"] "Открыть файл или каталог";
    }
    "Окна" {
        NewPanel "new_panel" ["t"] "Новая файловая панель";
        NextPanel "next_panel" ["tab"] "Следующая панель";
        PrevPanel "prev_panel" ["shift+tab"] "Предыдущая панель";
        ClosePanel "close_panel" ["w"] "Закрыть панель";
        FocusSidebar "focus_sidebar" ["S"] "Боковая панель: каталоги, Pinned, Disks";
        FocusClipboard "focus_clipboard" ["c"] "Окно Clipboard: фокус, затем скрыть";
        FocusProcesses "focus_processes" ["P"] "Окно Processes";
        SpeedLimit "speed_limit" ["L"] "Лимит скорости копирования";
        ToggleRunner "toggle_runner" ["`"] "Встроенный терминал";
        ZoomRunner "zoom_runner" ["Z"] "Терминал на весь экран и обратно";
        LeaveRunner "leave_runner" ["ctrl+]", "f12"] "Вернуться из терминала в easy-tui";
        ZoomPreview "zoom_preview" ["z"] "Превью на весь экран и обратно";
        PreviewWider "preview_wider" ["+", "="] "Окно превью шире";
        PreviewNarrower "preview_narrower" ["-"] "Окно превью уже";
        PreviewDown "preview_down" ["J"] "Прокрутить превью или PDF вперёд";
        PreviewUp "preview_up" ["K"] "Прокрутить превью или PDF назад";
    }
    "Музыка" {
        Player "player" ["M"] "Плеер: перемотка, громкость, повтор";
        PlayPause "play_pause" ["v"] "Музыка: пауза и продолжение";
        NextSong "next_song" [">"] "Следующая песня";
        PrevSong "prev_song" ["<"] "Предыдущая песня";
    }
    "Файловые операции" {
        Cut "cut" ["ctrl+x"] "Вырезать";
        Copy "copy" ["ctrl+c"] "Копировать";
        PasteOver "paste_overwrite" ["ctrl+v"] "Вставить; о совпавших именах спросить";
        PasteNew "paste_rename" ["p"] "Вставить без замены (суффикс _1)";
        Create "create" ["a"] "Создать файл или каталог (имя/)";
        Rename "rename" ["r"] "Переименовать; несколько — в редакторе";
        RenameMany "rename_many" ["R"] "Переименовать по правилам";
        Trash "trash" ["d"] "В корзину";
        Delete "delete" ["D"] "Удалить навсегда";
        Undo "undo" ["u"] "Отменить последнее действие";
        Edit "edit" ["e"] "Править текст в превью";
        EmptyTrash "empty_trash" ["C"] "Очистить корзину";
        CopyPath "copy_path" ["y"] "Скопировать путь в системный буфер";
    }
    "Выделение" {
        SelectAll "select_all" ["ctrl+a"] "Выделить всё";
        ExtendUp "extend_up" ["shift+up"] "Расширить выделение вверх";
        ExtendDown "extend_down" ["shift+down"] "Расширить выделение вниз";
        SkipUp "skip_up" ["ctrl+up"] "Вверх, не трогая выделение";
        SkipDown "skip_down" ["ctrl+down"] "Вниз, не трогая выделение";
        Toggle "toggle_select" ["space"] "Отметить один файл";
        Cancel "cancel" ["esc"] "Снять выделение, закрыть окно";
    }
    "Поиск и сортировка" {
        Fzf "find" ["f"] "Поиск по дереву через fzf";
        Filter "filter" ["F"] "Живой фильтр списка";
        Search "search" ["/"] "Поиск в текущей папке";
        SearchNext "search_next" ["n"] "Следующее совпадение";
        SearchPrev "search_prev" ["N"] "Предыдущее совпадение";
        ContentSearch "content_search" ["g r"] "Найти текст внутри файлов";
        Replace "replace_text" ["g R"] "Заменить текст в файлах";
        Where "find_by" ["g w"] "Найти файлы по виду, размеру и дате";
        SortMtime "sort_mtime" ["s s"] "Сортировка: время изменения";
        SortCtime "sort_ctime" ["s c"] "Сортировка: время создания";
        SortSize "sort_size" ["s z"] "Сортировка: размер";
        SortName "sort_name" ["s n"] "Сортировка: имя";
    }
    "Архивы" {
        Compress "compress" ["A"] "Сжать через 7-Zip";
        Extract "extract" ["E"] "Распаковать через 7-Zip";
    }
    "Инструменты" {
        DiskUsage "disk_usage" ["i u"] "Что занимает место";
        Checksums "checksums" ["i c"] "Контрольные суммы SHA-256";
        SyncPanels "sync_panels" ["i s"] "Скопировать новое в другую панель";
        Duplicates "duplicates" ["i d"] "Найти одинаковые файлы";
        Permissions "permissions" ["i p"] "Права и владелец";
        Diff "diff" ["i f"] "Сравнить два файла или файл с git";
        Versions "file_versions" ["i h"] "Прошлые версии файла";
        Snapshot "folder_snapshot" ["i n"] "Снимок папки: что изменилось";
        Tidy "tidy_folder" ["i o"] "Навести порядок: разложить файлы по папкам";
        Convert "convert" ["i v"] "Преобразовать видео, фото или звук";
    }
    "Переходы" {
        GoHome "go_home" ["g h"] "Домашний каталог";
        GoDownloads "go_downloads" ["g d"] "Каталог загрузок";
        GoFrequent "go_frequent" ["g f"] "Частые папки";
        GoTrash "go_trash" ["g t"] "Корзина";
        GoStorage "go_storage" ["g s"] "Хранилища: S3, SMB, NFS, SFTP, облака";
        GoConfig "go_config" ["g c"] "Каталог конфигурации";
        GoTo "go_to" ["g space"] "Перейти по пути";
        FollowLink "follow_link" ["g l"] "К цели симлинка";
    }
    "Служебные" {
        Pin "pin" ["m"] "Закрепить или открепить каталог";
        ToggleHidden "toggle_hidden" ["."] "Скрытые файлы";
        WhoHolds "who_holds" ["i w"] "Кто держит файл или диск";
        DriveTest "drive_test" ["i t"] "Проверить флешку: скорость и объём";
        Eject "eject" ["f2"] "Безопасно извлечь флешку или диск";
        Refresh "refresh" ["f5"] "Перечитать каталог";
        EditKeys "edit_keys" ["g k"] "Настроить клавиши и свои команды";
        Help "help" ["f1"] "Все команды и клавиши";
        Quit "quit" ["q"] "Выйти";
    }
}

pub fn info(a: Action) -> &'static Info {
    ACTIONS.iter().find(|i| i.action == a).expect("every action is described")
}

/// Другие слова, по которым команду ищут в `F1`.
fn aliases(a: Action) -> &'static str {
    use Action::*;
    match a {
        Open => "запустить войти enter run",
        Top | Bottom => "первый последний first last",
        NewPanel => "вкладка окно разделить tab split window",
        ClosePanel => "вкладка окно tab window",
        FocusSidebar => "диски закладки избранное disks bookmarks favorites",
        FocusClipboard => "буфер обмена",
        FocusProcesses => "операции задачи прогресс очередь tasks jobs queue progress",
        SpeedLimit => "пауза ограничить медленнее быстрее pause slow bandwidth throttle speed",
        ToggleRunner => "консоль оболочка командная строка shell console bash powershell",
        ZoomPreview => "просмотр увеличить развернуть view maximize",
        PreviewWider | PreviewNarrower => "просмотр размер ширина resize width",
        PreviewUp | PreviewDown => "просмотр страница page",
        Cut => "переместить перенести move",
        Copy => "duplicate",
        PasteOver => "заменить перезаписать пропустить overwrite replace skip",
        Edit => "редактор редактировать изменить блокнот nano vim editor modify change",
        EmptyTrash => "удалить всё purge bin clear",
        GoTrash => "удалённые вернуть восстановить trash bin recycle deleted restore",
        PasteNew => "duplicate",
        Create => "новый папка добавить каталог mkdir touch add",
        Rename => "имя массово mv bulk name",
        Trash | Delete => "стереть убрать rm remove erase",
        Undo => "вернуть восстановить откатить назад ctrl+z restore revert",
        CopyPath => "адрес расположение location clipboard",
        SelectAll => "отметить mark",
        Toggle => "выделить пометить select mark",
        Player => "музыка звук песня громкость тише громче перемотать остановить стоп music sound song volume seek stop",
        PlayPause => "остановить играть звук плеер pause play stop",
        NextSong | PrevSong => "музыка трек плеер music track",
        Fzf => "искать найти файл имя search name",
        Filter => "отобрать grep",
        Search => "искать найти find",
        Replace => "замена поменять изменить регулярные sed find and replace regex change",
        Where => "фильтр условия большие файлы недавние видео фото фильм тип large recent type filter video photos",
        RenameMany => "массово пакетно шаблон нумерация номер mv bulk batch pattern number",
        ContentSearch => "искать grep содержимое слово content text",
        SortMtime => "дата новые порядок date newest order",
        SortCtime => "дата порядок date order",
        SortSize => "большие порядок biggest order",
        SortName => "алфавит порядок alphabet order",
        Compress => "архивировать упаковать заархивировать zip 7z tar pack archive",
        Extract => "разархивировать извлечь zip 7z tar rar unzip unpack archive",
        DiskUsage => "размер папок большие свободно du ncdu size space",
        Checksums => "хеш хэш контроль целостность hash verify",
        SyncPanels => "синхронизация синхронизировать резервная копия бэкап rsync backup sync",
        Duplicates => "дубликаты дубли копии повторы copies",
        Permissions => "доступ разрешения группа chmod chown rights group access",
        Versions => "история откатить вернуть старая копия сохранения history restore revert backup",
        Snapshot => "появилось пропало новое следить запомнить compare changed added removed track",
        Tidy => "сортировать загрузки разобрать уборка организовать sort downloads organize clean rules",
        Convert => "сжать конвертер уменьшить mp4 mp3 jpg heic аудио ffmpeg compress shrink resize video photo audio",
        Diff => "разница отличия различия изменения сверить compare changes",
        GoHome => "домой",
        GoDownloads => "скачанное",
        GoFrequent => "недавние история быстрый переход прыжок zoxide recent history jump",
        GoStorage => "облако сеть сервер подключить диск minio webdav ftp cloud network connect mount",
        GoConfig => "настройки settings preferences",
        GoTo => "адрес открыть папку cd address",
        FollowLink => "ссылка link",
        Pin => "закладка избранное bookmark favorite",
        ToggleHidden => "точка невидимые dotfiles invisible",
        WhoHolds => "занят открыт процесс программа не удаляется lsof locked busy used by",
        DriveTest => "тест накопитель диск подделка скорость h2testw f3 benchmark fake usb",
        Eject => "вынуть отключить размонтировать usb накопитель носитель unmount remove safely",
        Refresh => "обновить reload update",
        EditKeys => "бинды сочетания горячие настройки bind hotkeys shortcuts settings custom",
        Help => "справка помощь горячие help hotkeys",
        Quit => "закрыть exit close",
        _ => "",
    }
}

/// Своя команда из раздела `[commands]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub run: String,
    pub title: String,
    pub mode: RunMode,
}

impl Command {
    /// Под каким именем показывать.
    pub fn label(&self) -> &str {
        if self.title.is_empty() { &self.run } else { &self.title }
    }

    fn parse(v: toml::Value) -> Result<Command, String> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Full {
            run: String,
            #[serde(default)]
            title: String,
            mode: Option<RunMode>,
        }
        let f = match v {
            toml::Value::String(run) => Full { run, title: String::new(), mode: None },
            v @ toml::Value::Table(_) => v.try_into::<Full>().map_err(|e| e.message().to_string())?,
            _ => return Err(tr!("команду нужно взять в кавычки", "the command must be in quotes").into()),
        };
        if f.run.trim().is_empty() {
            return Err(trf!("пустая команда", "empty command"));
        }
        Ok(Command { run: f.run, title: f.title, mode: f.mode.unwrap_or(RunMode::Terminal) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bind {
    Action(Action),
    /// Номер в `Keymap::commands`.
    Command(usize),
}

pub struct Keymap {
    map: HashMap<Vec<Key>, Bind>,
    pub commands: Vec<Command>,
    /// Сочетания по умолчанию, уступившие место тем, что задал пользователь.
    pub yielded: Vec<String>,
}

pub enum Step {
    Run(Bind),
    /// Нажат префикс — ждём продолжение.
    Pending,
    Miss,
}

/// Строка списка команд в `F1`.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub bind: Bind,
    pub keys: String,
    pub title: String,
    pub category: &'static str,
}

/// Насколько слово запроса подходит: меньше — лучше.
fn fits(w: &str, hay: &str, score: u32) -> Option<u32> {
    let parts = || hay.split(|c: char| !c.is_alphanumeric() && c != '+');
    if parts().any(|h| h.starts_with(w)) {
        return Some(score);
    }
    if w.chars().count() > 2 && hay.contains(w) {
        return Some(score + 1);
    }
    // «архивы» находят и «архив», но «одинаковые» важнее, чем «один»
    parts().any(|h| h.chars().count() >= 4 && w.starts_with(h)).then_some(score + 2)
}

fn show(seq: &[Key]) -> String {
    seq.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" ")
}

fn sequence(s: &str) -> Result<Vec<Key>, String> {
    let v = s.split_whitespace().map(Key::parse).collect::<Result<Vec<Key>, String>>()?;
    if v.is_empty() {
        return Err(trf!("пустое сочетание", "empty key combination"));
    }
    Ok(v)
}

impl Default for Keymap {
    fn default() -> Self {
        Self::parse("").expect("the default keymap is valid")
    }
}

impl Keymap {
    /// Пользовательский файл переопределяет отдельные действия; остальные — по умолчанию.
    /// Собирает все ошибки сразу, а не только первую.
    pub fn parse(text: &str) -> Result<Keymap> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default, deny_unknown_fields)]
        struct File {
            keys: BTreeMap<String, Vec<String>>,
            commands: BTreeMap<String, toml::Value>,
        }
        let f: File = toml::from_str(text)?;
        let mut errs = Vec::new();
        for name in f.keys.keys() {
            if !ACTIONS.iter().any(|i| i.name == name) {
                errs.push(trf!("неизвестное действие «{name}»", "unknown action “{name}”"));
            }
        }
        let mut own: Vec<(Vec<Key>, Bind)> = Vec::new();
        let mut default: Vec<(Vec<Key>, Bind)> = Vec::new();
        for i in ACTIONS {
            let b = Bind::Action(i.action);
            match f.keys.get(i.name) {
                None => default.extend(i.keys.iter().map(|s| (sequence(s).expect("the default keys are valid"), b))),
                Some(v) => {
                    for s in v {
                        match sequence(s) {
                            Ok(q) => own.push((q, b)),
                            Err(e) => errs.push(format!("{}: {e}", i.name)),
                        }
                    }
                }
            }
        }
        let mut commands = Vec::new();
        for (s, v) in f.commands {
            match (sequence(&s), Command::parse(v)) {
                (Ok(q), Ok(c)) => {
                    own.push((q, Bind::Command(commands.len())));
                    commands.push(c);
                }
                (Err(e), _) | (_, Err(e)) => errs.push(format!("[commands] «{s}»: {e}")),
            }
        }
        let name = |b: &Bind| match b {
            Bind::Action(a) => info(*a).name.to_string(),
            Bind::Command(i) => format!("«{}»", commands[*i].run),
        };
        let mut map: HashMap<Vec<Key>, Bind> = HashMap::new();
        for (q, b) in own {
            if let Some(old) = map.insert(q.clone(), b).filter(|old| *old != b) {
                errs.push(trf!("«{}» назначена и на {}, и на {}", "“{}” is bound to both {} and {}", show(&q), name(&old), name(&b)));
            }
        }
        for (q, a) in &map {
            for n in 1..q.len() {
                if let Some(b) = map.get(&q[..n]) {
                    errs.push(trf!(
                        "«{}» ({}) недостижима: «{}» уже занята действием {}", "“{}” ({}) is unreachable: “{}” is already bound to {}",
                        show(q), name(a), show(&q[..n]), name(b)
                    ));
                }
            }
        }
        if !errs.is_empty() {
            errs.sort();
            bail!("{}", errs.join("\n"));
        }
        // новая версия может принести клавишу, которую пользователь уже занял: его выбор важнее
        let mut yielded = Vec::new();
        let taken: Vec<Vec<Key>> = map.keys().cloned().collect();
        for (q, b) in default {
            match taken.iter().find(|t| t.starts_with(&q) || q.starts_with(t)) {
                Some(t) => yielded.push(format!("{} ({}) → {}", show(&q), name(&b), name(&map[t]))),
                None => {
                    map.insert(q, b);
                }
            }
        }
        Ok(Keymap { map, commands, yielded })
    }

    pub fn step(&self, seq: &[Key]) -> Step {
        if let Some(b) = self.map.get(seq) {
            return Step::Run(*b);
        }
        if self.map.keys().any(|k| k.starts_with(seq)) {
            Step::Pending
        } else {
            Step::Miss
        }
    }

    pub fn label(&self, b: Bind) -> &str {
        match b {
            Bind::Action(a) => lang::label(info(a).desc),
            Bind::Command(i) => self.commands[i].label(),
        }
    }

    /// Продолжения префикса для подсказки which-key.
    pub fn continuations(&self, prefix: &[Key]) -> Vec<(String, &str)> {
        let mut v: Vec<_> = self
            .map
            .iter()
            .filter(|(k, _)| k.len() > prefix.len() && k.starts_with(prefix))
            .map(|(k, b)| (show(&k[prefix.len()..]), self.label(*b)))
            .collect();
        v.sort();
        v
    }

    fn keys_of(&self, b: Bind) -> Vec<String> {
        let mut v: Vec<_> = self.map.iter().filter(|(_, x)| **x == b).map(|(k, _)| show(k)).collect();
        v.sort_by_key(|s| (s.chars().count(), s.clone()));
        v
    }

    pub fn keys_for(&self, a: Action) -> Vec<String> {
        self.keys_of(Bind::Action(a))
    }

    /// Команды для `F1`. Без запроса — по разделам, с запросом — самые подходящие сверху.
    pub fn rows(&self, query: &str) -> Vec<Row> {
        let own = (0..self.commands.len()).map(Bind::Command);
        let all = own.chain(ACTIONS.iter().map(|i| Bind::Action(i.action)));
        let low = query.to_lowercase();
        let words: Vec<&str> = low.split_whitespace().collect();
        let mut v: Vec<(u32, Row)> = Vec::new();
        for b in all {
            let keys = self.keys_of(b);
            let category = match b {
                Bind::Action(a) => info(a).category,
                Bind::Command(_) => "Свои команды",
            };
            // английские слова находятся и в русском интерфейсе, и наоборот
            let (title, more, other) = match b {
                Bind::Action(a) => {
                    let i = info(a);
                    (self.label(b).to_lowercase(), aliases(a).to_string(), format!("{} {} {} {category} {}", i.desc, lang::english(i.desc), i.name, lang::english(category)))
                }
                Bind::Command(i) => (self.label(b).to_lowercase(), self.commands[i].run.to_lowercase(), format!("{category} {}", lang::english(category))),
            };
            let other = other.to_lowercase();
            let score = if !query.is_empty() && keys.iter().any(|k| k == query.trim()) {
                Some(0)
            } else {
                words.iter().map(|w| fits(w, &title, 1).or_else(|| fits(w, &more, 4)).or_else(|| fits(w, &other, 7))).try_fold(0, |a, s| Some(a.max(s?)))
            };
            if let Some(n) = score {
                v.push((n, Row { bind: b, keys: keys.join(", "), title: self.label(b).into(), category: lang::label(category) }));
            }
        }
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }
}

/// Пояснение и примеры своих команд для конца `keymap.toml`.
pub fn commands_sample() -> &'static str {
    sample_in(lang::russian())
}

fn sample_in(ru: bool) -> &'static str {
    if ru {
        r#"
# Свои команды: "клавиши" = "команда". Выполняются в открытой папке; {} заменяется выделенными файлами.
# Уберите # в начале строки, чтобы включить пример. Подпись для F1: { run = "...", title = "..." }.
# mode = "terminal" — в окне внизу (по умолчанию), "suspend" — вместо easy-tui, "detach" — отдельная программа.
[commands]
# "x d" = "df -Th"
# "x i" = "df -i"
# "x u" = "du -sh ."
# "x b" = "btop"
# "x c" = { run = "docker compose up -d", title = "Запустить контейнеры" }
# "x w" = { run = "wc -l {}", title = "Сколько строк в файлах" }
# "x e" = { run = "code {}", title = "Открыть в VS Code", mode = "detach" }
"#
    } else {
        r#"
# Your own commands: "keys" = "command". They run in the open folder; {} becomes the selected files.
# Remove the # at the start of a line to turn an example on. A label for F1: { run = "...", title = "..." }.
# mode = "terminal" runs in the pane below (default), "suspend" replaces easy-tui, "detach" is a separate app.
[commands]
# "x d" = "df -Th"
# "x i" = "df -i"
# "x u" = "du -sh ."
# "x b" = "btop"
# "x c" = { run = "docker compose up -d", title = "Start containers" }
# "x w" = { run = "wc -l {}", title = "Count lines in files" }
# "x e" = { run = "code {}", title = "Open in VS Code", mode = "detach" }
"#
    }
}

/// Содержимое `keymap.toml` по умолчанию — строится из той же таблицы, что и справка.
pub fn default_toml() -> String {
    toml_in(lang::russian())
}

fn toml_in(ru: bool) -> String {
    let label = |s| if ru { s } else { lang::english(s) };
    let mut s = String::from(if ru {
        "# Горячие клавиши easy-tui.\n\
         # действие = [\"сочетание\", ...]; аккорд — клавиши через пробел: \"g h\".\n\
         # Модификаторы: ctrl+ alt+ shift+. Заглавная буква = Shift: \"D\".\n\
         # Пустой список [] отключает действие. Конфликты проверяются при запуске.\n\
         # Чтобы F искала по содержимому: content_search = [\"F\"], filter = [].\n\n[keys]\n"
    } else {
        "# easy-tui keyboard shortcuts.\n\
         # action = [\"keys\", ...]; for a sequence put a space between keys: \"g h\".\n\
         # Modifiers: ctrl+ alt+ shift+. A capital letter means Shift: \"D\".\n\
         # An empty list [] turns the action off. Conflicts are checked at startup.\n\
         # To make F search inside files: content_search = [\"F\"], filter = [].\n\n[keys]\n"
    });
    let mut cat = "";
    for i in ACTIONS {
        if i.category != cat {
            cat = i.category;
            s += &format!("\n# {}\n", label(cat));
        }
        let keys: Vec<String> = i.keys.iter().map(|k| format!("{k:?}")).collect();
        s += &format!("{:<18} = [{}]  # {}\n", i.name, keys.join(", "), label(i.desc));
    }
    s + sample_in(ru)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(s: &str) -> Vec<Key> {
        s.split_whitespace().map(|k| Key::parse(k).unwrap()).collect()
    }
    fn run(m: &Keymap, s: &str) -> Option<Action> {
        match m.step(&seq(s)) {
            Step::Run(Bind::Action(a)) => Some(a),
            _ => None,
        }
    }

    #[test]
    fn chords() {
        let m = Keymap::default();
        assert!(matches!(m.step(&seq("g")), Step::Pending));
        assert!(matches!(m.step(&seq("g x")), Step::Miss));
        for (k, a) in [
            ("s s", Action::SortMtime),
            ("s c", Action::SortCtime),
            ("s z", Action::SortSize),
            ("g space", Action::GoTo),
            ("g g", Action::Top),
            ("G", Action::Bottom),
            ("D", Action::Delete),
            ("d", Action::Trash),
            ("ctrl+c", Action::Copy),
            ("shift+down", Action::ExtendDown),
            ("ctrl+down", Action::SkipDown),
            ("ctrl+]", Action::LeaveRunner),
        ] {
            assert_eq!(run(&m, k), Some(a), "{k}");
        }
        let c: Vec<_> = m.continuations(&seq("s")).into_iter().map(|x| x.0).collect();
        assert_eq!(c, ["c", "n", "s", "z"]);
    }

    #[test]
    fn normalization() {
        let shifted = Key { shift: true, ..Key::new(Code::Char('a')) }.normalized();
        assert_eq!(shifted, Key::parse("A").unwrap());
        assert_eq!(Key::parse("shift+a").unwrap(), shifted);
        let cyr = Key { ctrl: true, ..Key::new(Code::Char('с')) }.normalized();
        assert_eq!(cyr, Key::parse("ctrl+c").unwrap());
        assert_eq!(Key::new(Code::Char('Ы')).normalized(), Key::parse("S").unwrap());
        let legacy = Key { ctrl: true, ..Key::new(Code::Char('5')) }.normalized();
        assert_eq!(legacy, Key::parse("ctrl+]").unwrap());
        assert!(Key::parse("ctrl+nope").is_err());
    }

    #[test]
    fn user_overrides_and_conflicts() {
        let m = Keymap::parse("[keys]\nquit = [\"ctrl+q\"]").unwrap();
        assert_eq!(run(&m, "ctrl+q"), Some(Action::Quit));
        assert_eq!(run(&m, "q"), None);
        assert_eq!(run(&m, "t"), Some(Action::NewPanel));
        let bad = "[keys]\nquit = [\"t\", \"zzz\"]\nnew_panel = [\"t\"]\nfoo = []\npin = [\"s\"]\nsort_name = [\"s n\"]\n\
            [commands]\n\"t\" = \"df\"\n\"x a\" = \"\"\n\"x b\" = { run = \"b\", mod = 1 }";
        let e = Keymap::parse(bad).err().unwrap().to_string();
        for part in ["“t”", "zzz", "foo", "unreachable", "«df»", "x a", "mod"] {
            assert!(e.contains(part), "{part} в {e}");
        }
    }

    #[test]
    fn own_commands() {
        let m = Keymap::parse("[commands]\n\"x d\" = \"df -Th\"\n\"g f\" = { run = \"btop\", title = \"Нагрузка\", mode = \"suspend\" }\nz = \"echo\"").unwrap();
        let own = |s: &str| match m.step(&seq(s)) {
            Step::Run(Bind::Command(i)) => m.commands[i].clone(),
            _ => panic!("{s}"),
        };
        assert_eq!((own("x d").run.as_str(), own("x d").mode), ("df -Th", RunMode::Terminal));
        assert_eq!((own("g f").label(), own("g f").mode), ("Нагрузка", RunMode::Suspend));
        // сочетания по умолчанию уступают, остальные на месте
        assert_eq!(own("z").run, "echo");
        assert_eq!((run(&m, "g h"), m.keys_for(Action::ZoomPreview).len(), m.yielded.len()), (Some(Action::GoHome), 0, 2));
        assert_eq!(m.rows("нагр")[0].title, "Нагрузка");
        assert_eq!(m.rows("btop")[0].title, "Нагрузка");
        let on = sample_in(true).lines().map(|l| l.strip_prefix("# \"").map_or(l.into(), |r| format!("\"{r}"))).collect::<Vec<_>>().join("\n");
        assert_eq!(Keymap::parse(&on).unwrap().commands.len(), 7);
    }

    #[test]
    fn commands_are_found_by_other_words() {
        let m = Keymap::default();
        let first = |q: &str| m.rows(q).first().map(|r| r.bind);
        for (q, a) in [
            ("упаковать", Action::Compress),
            ("chmod", Action::Permissions),
            ("дубли", Action::Duplicates),
            ("одинак", Action::Duplicates),
            ("i d", Action::Duplicates),
            ("D", Action::Delete),
            ("undo", Action::Undo),
            ("размонтировать", Action::Eject),
            ("вернуть", Action::Undo),
            ("бинды", Action::EditKeys),
            ("sort size", Action::SortSize),
        ] {
            assert_eq!(first(q), Some(Bind::Action(a)), "{q}");
        }
        assert!(m.rows("архивы").len() >= 2 && m.rows("абракадабра").is_empty());
        assert_eq!(m.rows("").len(), ACTIONS.len());
    }

    #[test]
    fn default_file_matches_builtin() {
        let (a, b) = (Keymap::parse(&default_toml()).unwrap(), Keymap::default());
        assert_eq!(a.map, b.map);
        assert_eq!(toml_in(false), include_str!("../../../config/keymap.toml"));
        assert_eq!(toml_in(true), include_str!("../../../config/ru/keymap.toml"));
    }
}
