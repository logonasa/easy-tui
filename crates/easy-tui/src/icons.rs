use easy_tui_core::entry::Entry;
use easy_tui_core::tasks::Kind;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icons {
    Nerd,
    Unicode,
    Ascii,
}

/// Есть ли на macOS и Windows откуда взять значки: Ghostty, kitty и WezTerm носят их с собой, остальным нужен установленный Nerd Font.
fn has_font(term: &str) -> bool {
    if ["ghostty", "kitty", "wezterm"].contains(&term.to_lowercase().as_str()) || std::env::var_os("KITTY_WINDOW_ID").is_some() {
        return true;
    }
    let home = easy_tui_core::places::home();
    let dirs = if cfg!(windows) {
        let win = std::env::var_os("WINDIR").map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from);
        [home.join("AppData\\Local\\Microsoft\\Windows\\Fonts"), win.join("Fonts")]
    } else {
        [home.join("Library/Fonts"), "/Library/Fonts".into()]
    };
    dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase().replace([' ', '-', '_'], "");
        n.contains("nerd")
    })
}

impl Icons {
    pub fn detect(cfg: &str) -> Icons {
        match cfg {
            "nerd" => Icons::Nerd,
            "unicode" => Icons::Unicode,
            "ascii" => Icons::Ascii,
            _ => {
                // узнать шрифт у терминала нельзя; отсекаем среды, где Nerd Font точно нет
                let var = |k| std::env::var(k).unwrap_or_default();
                let loc = [var("LC_ALL"), var("LC_CTYPE"), var("LANG")].into_iter().find(|s| !s.is_empty());
                let utf8 = loc.is_none_or(|l| l.to_lowercase().replace('-', "").contains("utf8"));
                if !cfg!(windows) && !utf8 {
                    Icons::Ascii
                } else if var("TERM") == "linux" || (cfg!(any(target_os = "macos", windows)) && !has_font(&var("TERM_PROGRAM"))) {
                    Icons::Unicode
                } else {
                    Icons::Nerd
                }
            }
        }
    }

    pub fn pick(self, nerd: &'static str, uni: &'static str, ascii: &'static str) -> &'static str {
        match self {
            Icons::Nerd => nerd,
            Icons::Unicode => uni,
            Icons::Ascii => ascii,
        }
    }

    pub fn place(self, name: &str) -> &'static str {
        match name {
            "Home" => self.pick("\u{f015}", "⌂", "~"),
            "Downloads" => self.pick("\u{f019}", "↓", "v"),
            "Documents" => self.pick("\u{f0219}", "≡", "="),
            "Pictures" => self.pick("\u{f03e}", "▣", "#"),
            "Videos" => self.pick("\u{f03d}", "▶", ">"),
            "Music" => self.pick("\u{f001}", "♪", "%"),
            "Templates" => self.pick("\u{f0c5}", "❏", "+"),
            _ => self.pick("\u{f0c0}", "◇", "*"),
        }
    }

    pub fn trash(self) -> &'static str {
        self.task(Kind::Trash)
    }

    pub fn task(self, k: Kind) -> &'static str {
        match k {
            Kind::Copy => self.pick("\u{f0c5}", "⧉", "cp"),
            Kind::Move => self.pick("\u{f0c4}", "✂", "mv"),
            Kind::Trash => self.pick("\u{f1f8}", "♺", "tr"),
            Kind::Delete => self.pick("\u{f00d}", "✖", "rm"),
            Kind::Compress => self.pick("\u{f410}", "▤", "7z"),
            Kind::Convert => self.pick("\u{f1c8}", "▶", "av"),
            Kind::Replace => self.pick("\u{f044}", "✎", "ed"),
            Kind::Undo => self.pick("\u{f0e2}", "↶", "<-"),
            Kind::Restore => self.pick("\u{f0e2}", "↶", "<-"),
            Kind::Test => self.pick("\u{f0a0}", "◉", "ok"),
            #[cfg(unix)]
            Kind::Perms => self.pick("\u{f084}", "⚿", "ch"),
            Kind::Extract => self.pick("\u{f0c6}", "▥", "un"),
        }
    }

    /// Значок и имя цвета темы.
    pub fn file(self, e: &Entry) -> (&'static str, Tint) {
        if e.broken {
            return (self.pick("\u{f127}", "⚠", "!"), Tint::Red);
        }
        if e.is_dir {
            let i = if e.is_link { self.pick("\u{f482}", "↳", "/") } else { self.pick("\u{f07b}", "▸", "/") };
            return (i, Tint::Blue);
        }
        let (nerd, uni, tint) = match e.ext().as_str() {
            "rs" => ("\u{e7a8}", "λ", Tint::Orange),
            "py" => ("\u{e73c}", "λ", Tint::Yellow),
            "js" | "mjs" | "cjs" => ("\u{e74e}", "λ", Tint::Yellow),
            "ts" | "tsx" | "jsx" => ("\u{e628}", "λ", Tint::Blue),
            "go" => ("\u{e626}", "λ", Tint::Aqua),
            "c" | "h" => ("\u{e61e}", "λ", Tint::Blue),
            "cpp" | "hpp" | "cc" | "cxx" => ("\u{e61d}", "λ", Tint::Blue),
            "java" | "kt" | "jar" => ("\u{e738}", "λ", Tint::Red),
            "html" | "htm" => ("\u{e736}", "λ", Tint::Orange),
            "css" | "scss" => ("\u{e749}", "λ", Tint::Blue),
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" => ("\u{f489}", "$", Tint::Green),
            "md" | "markdown" => ("\u{f48a}", "¶", Tint::Aqua),
            "json" | "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg" | "xml" => ("\u{e615}", "⚙", Tint::Purple),
            "pdf" => ("\u{f1c1}", "▤", Tint::Red),
            "doc" | "docx" | "odt" | "rtf" => ("\u{f1c2}", "▤", Tint::Blue),
            "xls" | "xlsx" | "ods" | "csv" => ("\u{f1c3}", "▦", Tint::Green),
            "ppt" | "pptx" | "odp" => ("\u{f1c4}", "▧", Tint::Orange),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tiff" | "tif" | "avif" | "heic" | "ico" => {
                ("\u{f1c5}", "▣", Tint::Purple)
            }
            "mp4" | "mkv" | "webm" | "avi" | "mov" => ("\u{f1c8}", "▶", Tint::Purple),
            "mp3" | "flac" | "ogg" | "wav" | "m4a" | "opus" => ("\u{f1c7}", "♪", Tint::Aqua),
            _ if easy_tui_core::archive::is_archive(&e.name) => ("\u{f1c6}", "▥", Tint::Red),
            _ if e.is_exec => ("\u{f489}", "∗", Tint::Green),
            "txt" | "log" => ("\u{f15c}", "≡", Tint::Fg),
            _ => ("\u{f15b}", "·", Tint::Fg),
        };
        (self.pick(nerd, uni, if e.is_exec { "*" } else { " " }), tint)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tint {
    Fg,
    Red,
    Green,
    Blue,
    Yellow,
    Orange,
    Aqua,
    Purple,
}
