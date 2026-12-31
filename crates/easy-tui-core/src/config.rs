//! Файлы конфигурации. Любой ключ можно опустить — возьмётся значение по умолчанию.
use crate::{lang, trf};
use crate::entry::SortBy;
use crate::keymap::{self, Keymap};
use crate::places::Pins;
use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Файлы по умолчанию: config, theme, open, tidy.
const EN: [&str; 4] = [
    include_str!("../../../config/config.toml"),
    include_str!("../../../config/theme.toml"),
    include_str!("../../../config/open.toml"),
    include_str!("../../../config/tidy.toml"),
];
const RU: [&str; 4] = [
    include_str!("../../../config/ru/config.toml"),
    include_str!("../../../config/ru/theme.toml"),
    include_str!("../../../config/ru/open.toml"),
    include_str!("../../../config/ru/tidy.toml"),
];

pub(crate) fn shipped() -> [&'static str; 4] {
    if lang::russian() { RU } else { EN }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub language: String,
    pub theme: String,
    pub icons: String,
    pub pixel_badge: bool,
    pub graphics: String,
    pub mouse: bool,
    pub show_host: bool,
    pub drag_and_drop: bool,
    pub drop_action: String,
    pub confirm_remote_drop: bool,
    pub show_hidden: bool,
    pub dirs_first: bool,
    pub sort: SortBy,
    pub sort_repeat_inverts: bool,
    pub restore_panels: bool,
    pub focus_new_panel: bool,
    pub min_panel_width: u16,
    pub max_columns: u16,
    pub enter_opens_files: bool,
    pub select_all_hidden: bool,
    pub clear_selection_on_move: bool,
    pub confirm_trash: bool,
    pub git_status: bool,
    pub workers: usize,
    pub verify_content: bool,
    pub keep_versions: usize,
    pub notify_after: u64,
    pub preview_text_kb: u64,
    pub preview_line_numbers: bool,
    pub preview_wrap: bool,
    pub preview_cache_mb: usize,
    pub media_thumbnails: bool,
    pub play_music: bool,
    pub shell: String,
    pub terminal_sync_cwd: bool,
    pub config_dir: String,
    pub tools: Tools,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tools {
    pub seven_zip: String,
    pub fzf: String,
    pub libreoffice: String,
    pub rclone: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: "auto".into(),
            theme: "theme".into(),
            icons: "auto".into(),
            pixel_badge: false,
            graphics: "auto".into(),
            mouse: true,
            show_host: true,
            drag_and_drop: true,
            drop_action: "ask".into(),
            confirm_remote_drop: true,
            show_hidden: false,
            dirs_first: true,
            sort: SortBy::Name,
            sort_repeat_inverts: true,
            restore_panels: true,
            focus_new_panel: true,
            min_panel_width: 32,
            max_columns: 3,
            enter_opens_files: false,
            select_all_hidden: true,
            clear_selection_on_move: true,
            confirm_trash: false,
            git_status: true,
            workers: 2,
            verify_content: false,
            keep_versions: 50,
            notify_after: 10,
            preview_text_kb: 256,
            preview_line_numbers: true,
            preview_wrap: true,
            preview_cache_mb: 64,
            media_thumbnails: true,
            play_music: true,
            shell: String::new(),
            terminal_sync_cwd: true,
            config_dir: String::new(),
            tools: Tools::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let bad = || serde::de::Error::custom(trf!("цвет «{s}» должен иметь вид #rrggbb", "color “{s}” must look like #rrggbb"));
        let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii()).ok_or_else(bad)?;
        let n = u32::from_str_radix(h, 16).map_err(|_| bad())?;
        Ok(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
    }
}

macro_rules! theme {
    ($($f:ident = $v:literal,)*) => {
        #[derive(Debug, Clone, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct Theme {
            $(pub $f: Rgb,)*
            pub gradient_border: bool,
            pub border_gradient: [Rgb; 2],
            pub progress_gradient: [Rgb; 2],
        }
        impl Default for Theme {
            fn default() -> Self {
                Theme {
                    $($f: Rgb(($v >> 16) as u8, (($v >> 8) & 255) as u8, ($v & 255) as u8),)*
                    gradient_border: true,
                    border_gradient: [Rgb(0xfa, 0xbd, 0x2f), Rgb(0xfe, 0x80, 0x19)],
                    progress_gradient: [Rgb(0x83, 0xa5, 0x98), Rgb(0xb8, 0xbb, 0x26)],
                }
            }
        }
    };
}
theme! {
    bg = 0x282828, panel = 0x1d2021, panel_alt = 0x32302f, cursor = 0x3c3836,
    fg = 0xebdbb2, muted = 0x928374, border = 0x504945,
    yellow = 0xfabd2f, orange = 0xfe8019, green = 0xb8bb26, blue = 0x83a598,
    aqua = 0x8ec07c, purple = 0xd3869b, red = 0xfb4934,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecMode {
    Ask,
    EmbeddedTerminal,
    SuspendTui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    /// Отдельное окно, easy-tui продолжает работать.
    Detach,
    /// Программа занимает терминал до своего выхода.
    Suspend,
    /// Во встроенном терминале.
    Terminal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    #[serde(default)]
    pub ext: Vec<String>,
    /// `image/png` или `image/*`.
    #[serde(default)]
    pub mime: String,
    /// `{}` заменяется путём; без `{}` путь дописывается в конец.
    pub command: String,
    #[serde(default = "detach")]
    pub mode: RunMode,
}
fn detach() -> RunMode {
    RunMode::Detach
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Open {
    pub editor: String,
    pub exec_mode: ExecMode,
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
}
impl Default for Open {
    fn default() -> Self {
        Open { editor: String::new(), exec_mode: ExecMode::Ask, rules: vec![] }
    }
}

impl Rule {
    pub fn matches(&self, ext: &str, mime: &str) -> bool {
        let by_mime = match self.mime.strip_suffix("/*") {
            Some(top) => mime.split('/').next() == Some(top),
            None => !self.mime.is_empty() && self.mime == mime,
        };
        by_mime || (!ext.is_empty() && self.ext.iter().any(|e| e.eq_ignore_ascii_case(ext)))
    }
}

pub struct Settings {
    pub dir: PathBuf,
    pub config: Config,
    pub theme: Theme,
    pub keymap: Keymap,
    /// Почему `keymap.toml` не подошёл: тогда действуют клавиши по умолчанию.
    pub keymap_error: Option<String>,
    pub open: Open,
    pub pins: Pins,
    pub layout: Layout,
}

/// Размеры окон, которые пользователь выбрал мышью или клавишами.
#[derive(Default, serde::Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Layout {
    /// Ширина превью в тысячных долях места, общего с файловыми панелями.
    pub preview: Option<u16>,
    /// Громкость плеера, 0–100.
    pub volume: Option<u8>,
    /// Повтор: folder, song, off.
    pub repeat: String,
}

pub fn default_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    if cfg!(windows) {
        let old = home.join(".config").join("easy-tui");
        if old.is_dir() {
            return old;
        }
        return dirs::config_dir().unwrap_or(home).join("easy-tui");
    }
    user_config_home().join("easy-tui")
}

/// `~/.config` (или `$XDG_CONFIG_HOME`), в том числе на macOS.
pub fn user_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"))
}

/// Куда ведёт `g c`, если не задано в конфиге.
pub fn go_config_dir() -> PathBuf {
    let p = user_config_home();
    if cfg!(windows) && !p.is_dir() {
        return dirs::config_dir().unwrap_or(p);
    }
    p
}

fn read<T: DeserializeOwned + Default>(p: &Path) -> Result<T> {
    match fs::read_to_string(p) {
        Ok(s) => toml::from_str(&s).with_context(|| trf!("ошибка в {}", "error in {}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| p.display().to_string()),
    }
}

/// Суммы прежних `tidy.toml` из поставки: такой файл никто не правил, и его можно заменить новым.
const OLD_TIDY: [&str; 4] = [
    "dbfa7a1f100f47fe0a237d4e166786e8fbdc22c331dbdf34d5a90e9a3a4aa7c2",
    "60934205b5c032904b1b5d64196749bebad6565129cfde87ef18897e9ea19598",
    "1bfd4ad8e454ecd074f74e2b841ec5fecd4d497af9614a61e0813d5c296d4251",
    "d87f8ec63dbb8197faa0a17e573e6ac6297e1979eb5b329b8a60581737ed6df9",
];

fn untouched(p: &Path) -> bool {
    use sha2::{Digest, Sha256};
    let Ok(b) = fs::read(p) else { return false };
    let sum: String = Sha256::digest(&b).iter().map(|b| format!("{b:02x}")).collect();
    OLD_TIDY.contains(&sum.as_str())
}

/// При первом запуске раскладывает файлы по умолчанию; существующие не трогает.
pub fn load(dir: &Path) -> Result<Settings> {
    let path = dir.join("config.toml");
    let old = fs::read_to_string(&path).unwrap_or_default();
    // язык нужен раньше остального: на нём пишутся файлы и сообщения об ошибках
    let language = toml::from_str::<toml::Table>(&old).ok().and_then(|t| Some(t.get("language")?.as_str()?.to_string()));
    lang::set(lang::choose(language.as_deref().unwrap_or("auto"), &old));
    if fs::create_dir_all(dir).is_ok() {
        let [config, theme, open, tidy] = shipped();
        let keymap = keymap::default_toml();
        for (n, text) in [
            ("config.toml", config),
            ("theme.toml", theme),
            ("open.toml", open),
            ("tidy.toml", tidy),
            ("keymap.toml", &keymap),
        ] {
            let p = dir.join(n);
            if !p.exists() || (n == "tidy.toml" && untouched(&p)) {
                let _ = fs::write(p, text); // каталог может быть только для чтения
            }
        }
    }
    let config: Config = read(&path)?;
    let theme = if config.theme == "theme" {
        read(&dir.join("theme.toml"))?
    } else {
        let p = dir.join("themes").join(format!("{}.toml", config.theme));
        if !p.exists() {
            anyhow::bail!("{}", trf!("тема «{}» не найдена: {}", "theme “{}” not found: {}", config.theme, p.display()));
        }
        read(&p)?
    };
    // из-за опечатки в клавишах программа не должна перестать запускаться
    let (keymap, keymap_error) = match read_keymap(dir) {
        Ok(k) => (k, None),
        Err(e) => (Keymap::default(), Some(format!("{e:#}"))),
    };
    Ok(Settings {
        keymap,
        keymap_error,
        open: read(&dir.join("open.toml"))?,
        pins: read(&dir.join("pins.toml"))?,
        layout: read(&dir.join("layout.toml")).unwrap_or_default(),
        dir: dir.to_path_buf(),
        config,
        theme,
    })
}

pub fn read_keymap(dir: &Path) -> Result<Keymap> {
    let p = dir.join("keymap.toml");
    Keymap::parse(&fs::read_to_string(&p).unwrap_or_default()).with_context(|| trf!("ошибки в {}", "errors in {}", p.display()))
}

/// `keymap.toml` для правки. В файл от прежней версии дописывается раздел своих команд с примерами.
pub fn keymap_to_edit(dir: &Path) -> Result<PathBuf> {
    let p = dir.join("keymap.toml");
    let text = match fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| p.display().to_string()),
    };
    if text.is_empty() {
        fs::create_dir_all(dir)?;
        fs::write(&p, keymap::default_toml()).with_context(|| p.display().to_string())?;
    } else if !text.lines().any(|l| l.trim_start().starts_with("[commands")) {
        // ссылка на файл из dotfiles должна уцелеть, поэтому дописываем на месте
        use std::io::Write;
        let gap = if text.ends_with('\n') { "" } else { "\n" };
        let mut f = fs::OpenOptions::new().append(true).open(&p).with_context(|| p.display().to_string())?;
        f.write_all(format!("{gap}{}", keymap::commands_sample()).as_bytes())?;
    }
    Ok(p)
}

pub fn save_layout(dir: &Path, l: &Layout) -> Result<()> {
    write_atomic(&dir.join("layout.toml"), &toml::to_string(l)?)
}

pub fn save_pins(dir: &Path, pins: &Pins) -> Result<()> {
    write_atomic(&dir.join("pins.toml"), &toml::to_string(pins)?)
}

pub(crate) fn write_atomic(p: &Path, text: &str) -> Result<()> {
    let tmp = p.with_extension("toml.new");
    fs::write(&tmp, text).with_context(|| tmp.display().to_string())?;
    fs::rename(&tmp, p).with_context(|| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_files_equal_builtin_defaults() {
        for [c, t, o, d] in [EN, RU] {
            assert!(toml::from_str::<crate::tidy::Rules>(d).unwrap().rules.len() > 5);
            let c: Config = toml::from_str(c).unwrap();
            assert_eq!(format!("{c:?}"), format!("{:?}", Config::default()));
            let t: Theme = toml::from_str(t).unwrap();
            assert_eq!(format!("{t:?}"), format!("{:?}", Theme::default()));
            let o: Open = toml::from_str(o).unwrap();
            assert_eq!(o.exec_mode, ExecMode::Ask);
        }
    }

    #[test]
    fn only_untouched_old_rules_are_replaced() {
        for old in [include_str!("../tests/data/tidy-0.10.0-ru.toml"), include_str!("../tests/data/tidy-0.10.0-en.toml"), include_str!("../tests/data/tidy-formats-ru.toml")] {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("tidy.toml");
            fs::write(&p, old).unwrap();
            load(t.path()).unwrap();
            assert!(shipped()[3] == fs::read_to_string(&p).unwrap() && old != shipped()[3], "старые правила обновились");
            let mine = format!("{old}# моё\n");
            fs::write(&p, &mine).unwrap();
            load(t.path()).unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), mine, "правленый файл не трогаем");
        }
    }

    #[test]
    fn first_run_and_pins() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("easy-tui");
        let mut s = load(&dir).unwrap();
        assert!(dir.join("keymap.toml").exists());
        assert!(s.pins.toggle(Path::new("/a")) && s.pins.toggle(Path::new("/b")));
        assert_eq!(s.pins.shift(0, true), 1);
        assert_eq!(s.pins.shift(1, true), 1);
        save_pins(&dir, &s.pins).unwrap();
        assert_eq!(load(&dir).unwrap().pins, s.pins);
        let old = "[keys]\nquit = [\"Q\"]";
        fs::write(dir.join("keymap.toml"), old).unwrap();
        for _ in 0..2 {
            let text = fs::read_to_string(keymap_to_edit(&dir).unwrap()).unwrap();
            assert!(text.starts_with(old) && text.matches("[commands]").count() == 1);
        }
        assert!(load(&dir).unwrap().keymap_error.is_none());
        fs::write(dir.join("keymap.toml"), "[keys]\nquit = [\"zzz\"]").unwrap();
        assert!(load(&dir).unwrap().keymap_error.unwrap().contains("zzz"));
        fs::write(dir.join("theme.toml"), "bg = \"red\"").unwrap();
        let e = format!("{:#}", load(&dir).err().unwrap());
        assert!(e.contains("theme.toml") && e.contains("#rrggbb"), "{e}");
    }

    #[test]
    fn rules() {
        let r = Rule { ext: vec!["pdf".into()], mime: "image/*".into(), command: "x".into(), mode: RunMode::Detach };
        assert!(r.matches("PDF", "") && r.matches("png", "image/png") && !r.matches("txt", "text/plain"));
    }
}
