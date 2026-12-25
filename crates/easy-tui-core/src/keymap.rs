//! Клавиши, аккорды и `keymap.toml`.
use crate::trf;
use crate::lang;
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
fn from_cyrillic(c: char) -> Option<char> {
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
        ToggleRunner "toggle_runner" ["`"] "Встроенный терминал";
        ZoomRunner "zoom_runner" ["Z"] "Терминал на весь экран и обратно";
        LeaveRunner "leave_runner" ["ctrl+]", "f12"] "Вернуться из терминала в easy-tui";
        ZoomPreview "zoom_preview" ["z"] "Превью на весь экран и обратно";
        PreviewWider "preview_wider" ["+", "="] "Окно превью шире";
        PreviewNarrower "preview_narrower" ["-"] "Окно превью уже";
        PreviewDown "preview_down" ["J"] "Прокрутить превью или PDF вперёд";
        PreviewUp "preview_up" ["K"] "Прокрутить превью или PDF назад";
    }
    "Файловые операции" {
        Cut "cut" ["ctrl+x"] "Вырезать";
        Copy "copy" ["ctrl+c"] "Копировать";
        PasteOver "paste_overwrite" ["ctrl+v"] "Вставить с заменой";
        PasteNew "paste_rename" ["p"] "Вставить без замены (суффикс _1)";
        Create "create" ["a"] "Создать файл или каталог (имя/)";
        Rename "rename" ["r"] "Переименовать; несколько — в редакторе";
        Trash "trash" ["d"] "В корзину";
        Delete "delete" ["D"] "Удалить навсегда";
        Undo "undo" ["u"] "Отменить последнее действие";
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
    }
    "Переходы" {
        GoHome "go_home" ["g h"] "Домашний каталог";
        GoDownloads "go_downloads" ["g d"] "Каталог загрузок";
        GoStorage "go_storage" ["g s"] "Хранилища: S3, SMB, NFS, SFTP, облака";
        GoConfig "go_config" ["g c"] "Каталог конфигурации";
        GoTo "go_to" ["g space"] "Перейти по пути";
        FollowLink "follow_link" ["g l"] "К цели симлинка";
    }
    "Служебные" {
        Pin "pin" ["m"] "Закрепить или открепить каталог";
        ToggleHidden "toggle_hidden" ["."] "Скрытые файлы";
        Refresh "refresh" ["f5"] "Перечитать каталог";
        Help "help" ["f1"] "Эта справка";
        Quit "quit" ["q"] "Выйти";
    }
}

pub fn info(a: Action) -> &'static Info {
    ACTIONS.iter().find(|i| i.action == a).expect("every action is described")
}

pub struct Keymap {
    map: HashMap<Vec<Key>, Action>,
}

pub enum Step {
    Run(Action),
    /// Нажат префикс — ждём продолжение.
    Pending,
    Miss,
}

fn show(seq: &[Key]) -> String {
    seq.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" ")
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
        }
        let f: File = toml::from_str(text)?;
        let mut errs = Vec::new();
        for name in f.keys.keys() {
            if !ACTIONS.iter().any(|i| i.name == name) {
                errs.push(trf!("неизвестное действие «{name}»", "unknown action “{name}”"));
            }
        }
        let mut map: HashMap<Vec<Key>, Action> = HashMap::new();
        for i in ACTIONS {
            let keys: Vec<String> = match f.keys.get(i.name) {
                Some(v) => v.clone(),
                None => i.keys.iter().map(|s| s.to_string()).collect(),
            };
            for s in keys {
                let seq: Result<Vec<Key>, String> = s.split_whitespace().map(Key::parse).collect();
                match seq {
                    Err(e) => errs.push(format!("{}: {e}", i.name)),
                    Ok(q) if q.is_empty() => errs.push(trf!("{}: пустое сочетание", "{}: empty key combination", i.name)),
                    Ok(q) => {
                        if let Some(old) = map.insert(q.clone(), i.action) {
                            if old != i.action {
                                errs.push(trf!("«{}» назначена и на {}, и на {}", "“{}” is bound to both {} and {}", show(&q), info(old).name, i.name));
                            }
                        }
                    }
                }
            }
        }
        for (q, a) in &map {
            for n in 1..q.len() {
                if let Some(b) = map.get(&q[..n]) {
                    errs.push(trf!(
                        "«{}» ({}) недостижима: «{}» уже занята действием {}", "“{}” ({}) is unreachable: “{}” is already bound to {}",
                        show(q), info(*a).name, show(&q[..n]), info(*b).name
                    ));
                }
            }
        }
        if !errs.is_empty() {
            errs.sort();
            bail!("{}", errs.join("\n"));
        }
        Ok(Keymap { map })
    }

    pub fn step(&self, seq: &[Key]) -> Step {
        if let Some(a) = self.map.get(seq) {
            return Step::Run(*a);
        }
        if self.map.keys().any(|k| k.starts_with(seq)) {
            Step::Pending
        } else {
            Step::Miss
        }
    }

    /// Продолжения префикса для подсказки which-key.
    pub fn continuations(&self, prefix: &[Key]) -> Vec<(String, Action)> {
        let mut v: Vec<_> = self
            .map
            .iter()
            .filter(|(k, _)| k.len() > prefix.len() && k.starts_with(prefix))
            .map(|(k, a)| (show(&k[prefix.len()..]), *a))
            .collect();
        v.sort();
        v
    }

    pub fn keys_for(&self, a: Action) -> Vec<String> {
        let mut v: Vec<_> = self.map.iter().filter(|(_, x)| **x == a).map(|(k, _)| show(k)).collect();
        v.sort_by_key(|s| (s.chars().count(), s.clone()));
        v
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
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(s: &str) -> Vec<Key> {
        s.split_whitespace().map(|k| Key::parse(k).unwrap()).collect()
    }
    fn run(m: &Keymap, s: &str) -> Option<Action> {
        match m.step(&seq(s)) {
            Step::Run(a) => Some(a),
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
        let e = Keymap::parse("[keys]\nquit = [\"t\", \"zzz\"]\nfoo = []\npin = [\"s\"]").err().unwrap().to_string();
        for part in ["“t”", "zzz", "foo", "unreachable"] {
            assert!(e.contains(part), "{part} в {e}");
        }
    }

    #[test]
    fn default_file_matches_builtin() {
        let (a, b) = (Keymap::parse(&default_toml()).unwrap(), Keymap::default());
        assert_eq!(a.map, b.map);
        assert_eq!(toml_in(false), include_str!("../../../config/keymap.toml"));
        assert_eq!(toml_in(true), include_str!("../../../config/ru/keymap.toml"));
    }
}
