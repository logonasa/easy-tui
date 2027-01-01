//! Поиск файлов по условиям: имя, вид, размер и время изменения.
use crate::{tr, CancellationToken};
use chrono::{DateTime, Days, Local, Months};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::SystemTime;

/// Больше не собираем: такой список уже не просмотреть.
pub const MAX: usize = 50_000;

macro_rules! choice {
    ($(#[$m:meta])* $name:ident { $($id:ident $ru:literal $en:literal;)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub enum $name { #[default] $($id),* }
        impl $name {
            pub const ALL: &[$name] = &[$($name::$id),*];
            pub fn label(self) -> &'static str {
                match self { $($name::$id => tr!($ru, $en)),* }
            }
        }
    };
}
choice! { What {
    Any "любой" "any";
    Video "видео" "video";
    Photo "фото" "photos";
    Music "музыка" "music";
    Text "документы" "documents";
    Archive "архивы" "archives";
    Code "код и настройки" "code and configs";
    Dir "папки" "folders";
} }
choice! { Size {
    Any "любой" "any";
    Over1M "больше 1 МБ" "over 1 MB";
    Over10M "больше 10 МБ" "over 10 MB";
    Over100M "больше 100 МБ" "over 100 MB";
    Over1G "больше 1 ГБ" "over 1 GB";
    Over10G "больше 10 ГБ" "over 10 GB";
    Under1M "меньше 1 МБ" "under 1 MB";
    Empty "пустые" "empty";
} }
choice! { Age {
    Any "когда угодно" "any time";
    Today "сегодня" "today";
    Week "за неделю" "in the past week";
    Month "за месяц" "in the past month";
    Year "за год" "in the past year";
    OldMonth "раньше, чем месяц назад" "over a month ago";
    OldYear "раньше, чем год назад" "over a year ago";
} }
choice! { Order {
    New "новые" "newest";
    Big "большие" "largest";
    Name "по имени" "by name";
} }

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    /// Слова через пробел, все должны быть в имени. В слове можно `*` и `?`.
    pub name: String,
    pub what: What,
    pub size: Size,
    pub age: Age,
    pub order: Order,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    /// У папок размера нет.
    pub size: Option<u64>,
    pub time: Option<SystemTime>,
}

fn kind(ext: &str) -> What {
    match ext {
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp" | "mts" | "m2ts" | "vob" | "ogv" => What::Video,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif" | "tiff" | "svg" | "ico" | "psd" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" => What::Photo,
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "m4b" | "aac" | "wma" | "aif" | "aiff" | "ape" | "wv" | "mka" => What::Music,
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "odp" | "pages" | "numbers" | "key" | "epub" | "fb2" | "djvu" | "mobi" => What::Text,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "iso" | "dmg" | "jar" => What::Archive,
        "rs" | "py" | "sh" | "js" | "jsx" | "ts" | "tsx" | "go" | "c" | "h" | "cpp" | "hpp" | "cc" | "java" | "kt" | "swift" | "rb" | "php" | "pl" | "lua" | "sql" | "html" | "css" | "scss" | "vue" | "json" | "yaml"
        | "yml" | "toml" | "xml" | "ini" | "conf" | "cfg" | "env" | "ps1" | "bat" | "cmd" | "zsh" | "fish" | "tf" | "nix" | "gradle" | "cs" | "r" | "ipynb" => What::Code,
        _ => What::Any,
    }
}

/// `*` — сколько угодно знаков, `?` — один.
fn glob(p: &[char], s: &[char]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        match p.get(i) {
            Some('*') => {
                star = Some((i, j));
                i += 1;
            }
            Some(c) if *c == '?' || *c == s[j] => {
                i += 1;
                j += 1;
            }
            _ => {
                let Some((a, b)) = star else { return false };
                star = Some((a, b + 1));
                (i, j) = (a + 1, b + 1);
            }
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Приводит имена к одному виду: macOS хранит «й» двумя знаками.
fn plain(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    if s.is_ascii() { s.to_ascii_lowercase() } else { s.nfc().flat_map(char::to_lowercase).collect() }
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.name.trim().is_empty() && self.what == What::Any && self.size == Size::Any && self.age == Age::Any
    }

    /// Границы времени изменения: не раньше и не позже.
    fn span(&self, now: DateTime<Local>) -> (Option<SystemTime>, Option<SystemTime>) {
        let back = |d: Option<DateTime<Local>>| d.map(SystemTime::from);
        match self.age {
            Age::Any => (None, None),
            Age::Today => (back(now.date_naive().and_hms_opt(0, 0, 0).and_then(|d| d.and_local_timezone(Local).earliest())), None),
            Age::Week => (back(now.checked_sub_days(Days::new(7))), None),
            Age::Month => (back(now.checked_sub_months(Months::new(1))), None),
            Age::Year => (back(now.checked_sub_months(Months::new(12))), None),
            Age::OldMonth => (None, back(now.checked_sub_months(Months::new(1)))),
            Age::OldYear => (None, back(now.checked_sub_months(Months::new(12)))),
        }
    }

    fn fits_size(&self, n: Option<u64>) -> bool {
        let over = |m: u64| n.is_some_and(|n| n > m);
        match self.size {
            Size::Any => true,
            Size::Over1M => over(1 << 20),
            Size::Over10M => over(10 << 20),
            Size::Over100M => over(100 << 20),
            Size::Over1G => over(1 << 30),
            Size::Over10G => over(10 << 30),
            Size::Under1M => n.is_some_and(|n| n < 1 << 20),
            Size::Empty => n == Some(0),
        }
    }

    pub fn sort(&self, v: &mut [Item]) {
        match self.order {
            Order::New => v.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.path.cmp(&b.path))),
            Order::Big => v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path))),
            Order::Name => v.sort_by_cached_key(|i| (plain(&i.path.file_name().unwrap_or_default().to_string_lossy()), i.path.clone())),
        }
    }
}

/// Обходит папку и всё внутри. Найденное отдаёт частями; `seen` — сколько уже просмотрено.
pub fn run(base: &Path, q: &Query, hidden: bool, cancel: &CancellationToken, seen: &AtomicUsize, mut give: impl FnMut(Vec<Item>)) {
    let words: Vec<(bool, Vec<char>, String)> = plain(&q.name)
        .split_whitespace()
        .map(|w| (w.contains(['*', '?']), w.chars().collect(), w.to_string()))
        .collect();
    let (from, to) = q.span(Local::now());
    let (mut dirs, mut part, mut total) = (vec![base.to_path_buf()], vec![], 0);
    let mut sent = std::time::Instant::now();
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if cancel.is_cancelled() {
                return;
            }
            let (Ok(t), name) = (e.file_type(), e.file_name()) else { continue };
            let name = name.to_string_lossy();
            if !hidden && name.starts_with('.') || name == ".git" {
                continue;
            }
            let p = e.path();
            if t.is_dir() && !(d == Path::new("/") && ["proc", "sys", "dev"].contains(&&*name)) {
                dirs.push(p.clone());
            }
            seen.fetch_add(1, Relaxed);
            let ext = || p.extension().map_or(String::new(), |x| x.to_string_lossy().to_lowercase());
            let fits = match q.what {
                What::Any => true,
                What::Dir => t.is_dir(),
                w => t.is_file() && kind(&ext()) == w,
            };
            let low = if words.is_empty() { String::new() } else { plain(&name) };
            if !fits || !words.iter().all(|(star, w, s)| if *star { glob(w, &low.chars().collect::<Vec<_>>()) } else { low.contains(s.as_str()) }) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            let (size, time) = (t.is_file().then_some(m.len()), m.modified().ok());
            if !q.fits_size(size) || from.is_some_and(|f| time.is_none_or(|t| t < f)) || to.is_some_and(|x| time.is_none_or(|t| t > x)) {
                continue;
            }
            part.push(Item { path: p, size, time });
            total += 1;
            if total >= MAX {
                return give(part);
            }
        }
        if !part.is_empty() && sent.elapsed().as_millis() > 100 {
            give(std::mem::take(&mut part));
            sent = std::time::Instant::now();
        }
    }
    if !part.is_empty() {
        give(part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    fn find(d: &Path, q: &Query, hidden: bool) -> Vec<String> {
        let mut v = vec![];
        run(d, q, hidden, &CancellationToken::new(), &AtomicUsize::new(0), |p| v.extend(p));
        q.sort(&mut v);
        v.iter().map(|i| i.path.strip_prefix(d).unwrap().to_string_lossy().replace('\\', "/")).collect()
    }

    #[test]
    fn finds_by_conditions() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        fs::create_dir_all(d.join("Видео/2026")).unwrap();
        fs::create_dir_all(d.join(".скрытая")).unwrap();
        let day = Duration::from_secs(86400);
        for (n, size, days) in [("Видео/Отпуск море.MOV", 3 << 20, 1), ("Видео/2026/отпуск горы.mp4", 2 << 20, 40), ("отпуск.txt", 0, 400), (".скрытая/отпуск.mp4", 5, 0)] {
            let f = fs::File::create(d.join(n)).unwrap();
            f.set_len(size).unwrap();
            f.set_modified(SystemTime::now() - day * days).unwrap();
        }
        let q = Query { name: "отпуск".into(), ..Default::default() };
        assert_eq!(find(d, &q, false), ["Видео/Отпуск море.MOV", "Видео/2026/отпуск горы.mp4", "отпуск.txt"]);
        assert_eq!(find(d, &q, true).len(), 4);
        assert_eq!(find(d, &Query { name: "ГОРЫ отп".into(), ..q.clone() }, false), ["Видео/2026/отпуск горы.mp4"]);
        assert_eq!(find(d, &Query { name: "*.mov".into(), ..q.clone() }, false), ["Видео/Отпуск море.MOV"]);
        let q = Query { what: What::Video, size: Size::Over1M, order: Order::Name, ..Default::default() };
        assert_eq!(find(d, &q, false), ["Видео/2026/отпуск горы.mp4", "Видео/Отпуск море.MOV"]);
        assert_eq!(find(d, &Query { age: Age::Week, ..q.clone() }, false), ["Видео/Отпуск море.MOV"]);
        assert_eq!(find(d, &Query { age: Age::OldYear, ..Default::default() }, false), ["отпуск.txt"]);
        assert_eq!(find(d, &Query { size: Size::Empty, ..Default::default() }, false), ["отпуск.txt"]);
        assert_eq!(find(d, &Query { what: What::Dir, name: "20".into(), ..Default::default() }, false), ["Видео/2026"]);
    }

    #[test]
    fn stars_and_empty() {
        let g = |p: &str, s: &str| glob(&p.chars().collect::<Vec<_>>(), &s.chars().collect::<Vec<_>>());
        assert!(g("*.mov", "a.b.mov") && g("img_??.jpg", "img_01.jpg") && g("*", "") && g("a*b*c", "axxbybc"));
        assert!(!g("*.mov", "mov") && !g("?", "") && !g("a*b", "abc"));
        assert!(Query::default().is_empty() && Query { name: "  ".into(), order: Order::Big, ..Default::default() }.is_empty());
        assert!(!Query { size: Size::Empty, ..Default::default() }.is_empty());
    }
}
