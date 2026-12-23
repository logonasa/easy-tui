//! Поиск текста внутри файлов. Построен на библиотеках ripgrep, внешние программы не нужны.
use easy_tui_core::{tr, trf};
use crate::preview::clean;
use easy_tui_core::CancellationToken;
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{sinks::Bytes, BinaryDetection, SearcherBuilder};
use ignore::{WalkBuilder, WalkState};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Больше строк не собираем: список такой длины уже не просмотреть.
pub const MAX_HITS: usize = 5000;
/// Сколько знаков показывать после найденного и до него.
const AFTER: usize = 300;
const BEFORE: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Относительно каталога поиска.
    pub path: String,
    pub line: usize,
    pub text: String,
    /// Где в `text` найденное, в знаках.
    pub mark: (usize, usize),
}

fn hit(path: &str, line: usize, bytes: &[u8], m: &RegexMatcher) -> Hit {
    let (s, e) = m.find(bytes).ok().flatten().map_or((0, 0), |m| (m.start(), m.end()));
    let part = |b: &[u8]| clean(&String::from_utf8_lossy(b));
    let before = part(&bytes[..s]);
    let mut before = before.trim_start().to_string();
    let extra = before.chars().count().saturating_sub(BEFORE * 3);
    if extra > 0 {
        // иначе в очень длинной строке найденное осталось бы за краем
        let n = before.chars().count();
        before = format!("…{}", before.chars().skip(n - BEFORE).collect::<String>());
    }
    let found: String = part(&bytes[s..e]).chars().take(AFTER).collect();
    let after: String = part(&bytes[e..]).trim_end().chars().take(AFTER).collect();
    let a = before.chars().count();
    let mark = (a, a + found.chars().count());
    Hit { path: path.into(), line, text: before + &found + &after, mark }
}

/// Ищет, пока не закончит или не отменят; строки каждого файла отдаёт в `found` сразу.
/// Возвращает замечание для пользователя.
pub fn run(
    base: &Path,
    q: &str,
    cancel: &CancellationToken,
    files: &AtomicUsize,
    found: &(dyn Fn(Vec<Hit>) + Sync),
) -> Option<String> {
    let mut b = RegexMatcherBuilder::new();
    b.case_smart(true).line_terminator(Some(b'\n'));
    let mut note = None;
    // «f(x» — неполное выражение, но искать его текст всё равно можно
    let m = match b.build(q).or_else(|_| {
        note = Some(tr!("это не регулярное выражение, ищу текст как есть", "not a valid regular expression, searching for the text as is").to_string());
        b.fixed_strings(true).build(q)
    }) {
        Ok(m) => m,
        Err(e) => return Some(clean(&e.to_string())),
    };
    let n = AtomicUsize::new(0);
    pass(base, &m, true, cancel, files, &n, found);
    if n.load(Relaxed) == 0 && !cancel.is_cancelled() {
        // в обычных файлах пусто: смотрим и в тех, что исключены из git
        pass(base, &m, false, cancel, files, &n, found);
        if n.load(Relaxed) > 0 {
            note = Some(tr!("найдено только в файлах из .gitignore", "found only in files listed in .gitignore").into());
        }
    }
    match n.load(Relaxed) {
        0 => Some(tr!("ничего не найдено", "nothing found").into()),
        MAX_HITS.. => Some(trf!("показаны первые {MAX_HITS} строк, уточните запрос", "showing the first {MAX_HITS} lines, refine your query")),
        _ => note,
    }
}

fn pass(
    base: &Path,
    m: &RegexMatcher,
    git: bool,
    cancel: &CancellationToken,
    files: &AtomicUsize,
    n: &AtomicUsize,
    found: &(dyn Fn(Vec<Hit>) + Sync),
) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
    WalkBuilder::new(base)
        .hidden(false)
        .ignore(git)
        .git_ignore(git)
        .git_global(git)
        .git_exclude(git)
        .parents(git)
        .filter_entry(|e| e.depth() == 0 || e.file_name() != ".git")
        .threads(threads)
        .build_parallel()
        .run(|| {
            let mut s = SearcherBuilder::new().line_number(true).binary_detection(BinaryDetection::quit(0)).build();
            Box::new(move |e| {
                if cancel.is_cancelled() || n.load(Relaxed) >= MAX_HITS {
                    return WalkState::Quit;
                }
                // недоступные каталоги и файлы пропускаем
                let Ok(e) = e else { return WalkState::Continue };
                if !e.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                files.fetch_add(1, Relaxed);
                let path = e.path().strip_prefix(base).unwrap_or(e.path()).to_string_lossy().into_owned();
                let mut v = Vec::new();
                let sink = Bytes(|line, bytes| {
                    v.push(hit(&path, line as usize, bytes, m));
                    let k = n.fetch_add(1, Relaxed) + 1;
                    Ok(k < MAX_HITS && !cancel.is_cancelled())
                });
                let _ = s.search_path(m, e.path(), sink);
                if !v.is_empty() {
                    found(v);
                }
                WalkState::Continue
            })
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    fn all(base: &Path, q: &str) -> (Vec<(String, usize, String)>, Option<String>) {
        let v = Mutex::new(Vec::new());
        let note = run(base, q, &CancellationToken::new(), &AtomicUsize::new(0), &|h| v.lock().unwrap().extend(h));
        let mut v: Vec<_> = v.into_inner().unwrap().into_iter().map(|h: Hit| (h.path, h.line, h.text)).collect();
        v.sort();
        (v, note)
    }
    fn row(p: &str, n: usize, t: &str) -> (String, usize, String) {
        (p.replace('/', std::path::MAIN_SEPARATOR_STR), n, t.to_string())
    }

    #[test]
    fn finds_lines_with_numbers() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("в глубине/.git")).unwrap();
        for (f, t) in [
            ("a b.txt", "первая\n\tНужное: Слово: 5\r\nещё нужное слово\n"),
            ("в глубине/.скрытый", "нужное слово"),
            ("в глубине/.git/d", "нужное слово"),
            ("bin", "\0нужное слово"),
            ("нет", "-e f(x"),
        ] {
            fs::write(d.path().join(f), t).unwrap();
        }
        let want = vec![
            row("a b.txt", 2, "Нужное: Слово: 5"),
            row("a b.txt", 3, "ещё нужное слово"),
            row("в глубине/.скрытый", 1, "нужное слово"),
        ];
        assert_eq!(all(d.path(), "нужное:? с.ово"), (want, None));
        assert_eq!(all(d.path(), "Нужное").0.len(), 1, "заглавная буква — регистр важен");
        assert_eq!(all(d.path(), "-e").0, [row("нет", 1, "-e f(x")]);
        let (v, note) = all(d.path(), "f(x");
        assert_eq!(v, [row("нет", 1, "-e f(x")]);
        assert!(note.unwrap().contains("as is"));
        assert_eq!(all(d.path(), "такого нет").1.unwrap(), "nothing found");
    }

    #[test]
    fn ignored_files_are_the_last_resort() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join(".git")).unwrap();
        fs::write(d.path().join(".gitignore"), "target\n").unwrap();
        fs::write(d.path().join("src"), "слово").unwrap();
        fs::write(d.path().join("target"), "слово и секрет").unwrap();
        assert_eq!(all(d.path(), "слово"), (vec![row("src", 1, "слово")], None));
        let (v, note) = all(d.path(), "секрет");
        assert_eq!(v, [row("target", 1, "слово и секрет")]);
        assert!(note.unwrap().contains(".gitignore"));
    }

    #[test]
    fn long_line_limit_and_cancel() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f"), format!("{}Иголка{}", "x".repeat(5000), "y".repeat(5000))).unwrap();
        let v = Mutex::new(Vec::new());
        run(d.path(), "иголка", &CancellationToken::new(), &AtomicUsize::new(0), &|h| v.lock().unwrap().extend(h));
        let h = v.into_inner().unwrap().remove(0);
        assert!(h.text.chars().count() < 400);
        assert_eq!(h.text.chars().skip(h.mark.0).take(h.mark.1 - h.mark.0).collect::<String>(), "Иголка");

        fs::write(d.path().join("g"), "да\n".repeat(MAX_HITS + 10)).unwrap();
        let (v, note) = all(d.path(), "да");
        assert_eq!(v.len(), MAX_HITS);
        assert!(note.unwrap().contains("first"));
        let c = CancellationToken::new();
        c.cancel();
        run(d.path(), "да", &c, &AtomicUsize::new(0), &|_| panic!("отменено"));
    }
}
