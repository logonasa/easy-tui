//! Поиск текста внутри файлов. Построен на библиотеках ripgrep; для PDF нужен pdftotext.
use easy_tui_core::{tr, trf};
use crate::preview::clean;
use crate::docs::{self, Spot};
use easy_tui_core::{proc, storage, CancellationToken};
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{sinks::Bytes, BinaryDetection, SearcherBuilder};
use ignore::{WalkBuilder, WalkParallel, WalkState};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Больше строк не собираем: список такой длины уже не просмотреть.
pub const MAX_HITS: usize = 5000;
/// Сколько знаков показывать после найденного и до него.
const AFTER: usize = 300;
const BEFORE: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub place: Spot,
    pub text: String,
    /// Где в `text` найденное, в знаках.
    pub mark: (usize, usize),
    /// Соседние абзацы документа.
    pub around: Option<Box<[String; 2]>>,
}

/// Найденное в одном файле.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Относительно каталога поиска.
    pub path: String,
    pub hits: Vec<Hit>,
}

fn hit(place: Spot, bytes: &[u8], m: &RegexMatcher) -> Hit {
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
    Hit { place, text: before + &found + &after, mark, around: None }
}

/// Что пришлось пропустить среди документов.
#[derive(Default)]
struct Skipped {
    no_tool: AtomicUsize,
    empty: AtomicUsize,
    closed: AtomicUsize,
}

impl Skipped {
    fn text(&self) -> Option<String> {
        let mut v = vec![];
        if self.no_tool.load(Relaxed) > 0 {
            v.push(tr!("PDF пропущены: нет программы pdftotext (poppler)", "PDFs were skipped: pdftotext (poppler) is missing").to_string());
        }
        match self.empty.load(Relaxed) {
            0 => {}
            n => v.push(trf!("без текста (сканы): {n}", "without text (scans): {n}")),
        }
        match self.closed.load(Relaxed) {
            0 => {}
            n => v.push(trf!("документов не прочитано: {n}", "unreadable documents: {n}")),
        }
        (!v.is_empty()).then(|| v.join(" · "))
    }
}

/// Общее для обоих проходов.
struct Search<'a> {
    base: &'a Path,
    m: RegexMatcher,
    cancel: &'a CancellationToken,
    files: &'a AtomicUsize,
    n: AtomicUsize,
    cache: &'a docs::Cache,
    skipped: Skipped,
    found: &'a (dyn Fn(Found) + Sync),
}

/// Запрос и замечание о нём; `Err` — искать такое нельзя.
pub fn matcher(q: &str) -> Result<(RegexMatcher, Option<String>), String> {
    let mut b = RegexMatcherBuilder::new();
    b.case_smart(true).line_terminator(Some(b'\n'));
    let mut note = None;
    // «f(x» — неполное выражение, но искать его текст всё равно можно
    let m = b.build(q).or_else(|_| {
        note = Some(tr!("это не регулярное выражение, ищу текст как есть", "not a valid regular expression, searching for the text as is").to_string());
        b.fixed_strings(true).build(q)
    });
    m.map(|m| (m, note)).map_err(|e| clean(&e.to_string()))
}

/// Все файлы папки, кроме `.git`; `git` — без исключённых из него.
fn walker(base: &Path, git: bool, threads: usize) -> WalkParallel {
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
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4)
}

/// Строка файла целиком, без перевода строки, и сколько раз в ней найденное.
#[derive(Debug, PartialEq)]
pub struct Whole {
    pub line: usize,
    pub text: Vec<u8>,
    pub count: usize,
}

/// Строки одного файла, в которых есть что менять.
#[derive(Debug, PartialEq)]
pub struct Lines {
    pub path: String,
    pub utf8: bool,
    pub lines: Vec<Whole>,
}

/// Файлы больше не правим: они читаются в память целиком.
const LARGE: u64 = 20 << 20;
/// Сколько текста всех строк вместе держим в памяти.
const TEXT: usize = 32 << 20;

/// Ищет строки для замены. Документы, двоичные и очень большие файлы пропускает.
pub fn lines(base: &Path, m: &RegexMatcher, cancel: &CancellationToken, found: &(dyn Fn(Lines) + Sync)) -> Option<String> {
    let (n, size, large, wide) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let full = || n.load(Relaxed) >= MAX_HITS || size.load(Relaxed) >= TEXT;
    let one = |p: &Path| {
        let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if docs::is_document(&ext) {
            return;
        }
        if p.metadata().is_ok_and(|m| m.len() > LARGE) {
            // о видео и архивах говорить незачем: текста в них и нет
            let mut head = [0; 4096];
            let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
            if n > 0 && !head[..n].contains(&0) {
                large.fetch_add(1, Relaxed);
            }
            return;
        }
        let Ok(b) = std::fs::read(p) else { return };
        if b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) {
            wide.fetch_add(1, Relaxed);
            return;
        }
        if b.contains(&0) || !m.is_match(&b).unwrap_or(false) {
            return;
        }
        let mut v = vec![];
        for (i, l) in b.split(|c| *c == b'\n').enumerate() {
            // «\r» — часть перевода строки, а не текста
            let l = l.strip_suffix(b"\r").unwrap_or(l);
            let mut count = 0;
            let _ = m.find_iter(l, |x| {
                count += usize::from(!x.is_empty());
                true
            });
            if count > 0 {
                v.push(Whole { line: i + 1, text: l.to_vec(), count });
                n.fetch_add(1, Relaxed);
                size.fetch_add(l.len(), Relaxed);
            }
            if full() || cancel.is_cancelled() {
                break;
            }
        }
        if !v.is_empty() && !cancel.is_cancelled() {
            let path = p.strip_prefix(base).unwrap_or(p).to_string_lossy().into_owned();
            found(Lines { path, utf8: std::str::from_utf8(&b).is_ok(), lines: v });
        }
    };
    let pass = |git: bool| {
        walker(base, git, threads()).run(|| {
            Box::new(|e| {
                if cancel.is_cancelled() || full() {
                    return WalkState::Quit;
                }
                if let Some(e) = e.ok().filter(|e| e.file_type().is_some_and(|t| t.is_file())) {
                    one(e.path());
                }
                WalkState::Continue
            })
        })
    };
    pass(true);
    let mut v = vec![];
    if n.load(Relaxed) == 0 && !cancel.is_cancelled() {
        large.store(0, Relaxed);
        wide.store(0, Relaxed);
        pass(false);
        if n.load(Relaxed) > 0 {
            v.push(tr!("найдено только в файлах из .gitignore", "found only in files listed in .gitignore").to_string());
        }
    }
    if full() {
        v.push(trf!("показаны первые {} строк, остальные не изменятся", "showing the first {} lines, the rest will not change", n.load(Relaxed)));
    }
    match large.load(Relaxed) {
        0 => {}
        n => v.push(trf!("больше 20 МБ, не смотрю: {n}", "over 20 MB, skipped: {n}")),
    }
    match wide.load(Relaxed) {
        0 => {}
        n => v.push(trf!("в UTF-16, не меняю: {n}", "UTF-16, not changed: {n}")),
    }
    (!v.is_empty()).then(|| v.join(" · "))
}

/// Ищет, пока не закончит или не отменят; найденное в каждом файле отдаёт в `found` сразу.
/// Возвращает замечание для пользователя.
pub fn run(
    base: &Path,
    q: &str,
    cancel: &CancellationToken,
    files: &AtomicUsize,
    cache: &docs::Cache,
    found: &(dyn Fn(Found) + Sync),
) -> Option<String> {
    let (m, mut note) = match matcher(q) {
        Ok(x) => x,
        Err(e) => return Some(e),
    };
    let mut s = Search { base, m, cancel, files, n: AtomicUsize::new(0), cache, skipped: Skipped::default(), found };
    s.pass(true);
    if s.n.load(Relaxed) == 0 && !cancel.is_cancelled() {
        // в обычных файлах пусто: смотрим и в тех, что исключены из git
        s.skipped = Skipped::default();
        s.pass(false);
        if s.n.load(Relaxed) > 0 {
            note = Some(tr!("найдено только в файлах из .gitignore", "found only in files listed in .gitignore").into());
        }
    }
    let note = match s.n.load(Relaxed) {
        0 => Some(tr!("ничего не найдено", "nothing found").into()),
        MAX_HITS.. => Some(trf!("показаны первые {MAX_HITS} строк, уточните запрос", "showing the first {MAX_HITS} lines, refine your query")),
        _ => note,
    };
    let all: Vec<String> = note.into_iter().chain(s.skipped.text()).collect();
    (!all.is_empty()).then(|| all.join(" · "))
}

impl Search<'_> {
    fn stop(&self) -> bool {
        self.cancel.is_cancelled() || self.n.load(Relaxed) >= MAX_HITS
    }

    fn pass(&self, git: bool) {
        let threads = threads();
        // документы читаются долго, поэтому после обычных файлов
        let later = Mutex::new(Vec::new());
        walker(self.base, git, threads).run(|| {
                let mut s = SearcherBuilder::new().line_number(true).binary_detection(BinaryDetection::quit(0)).build();
                let later = &later;
                Box::new(move |e| {
                    if self.stop() {
                        return WalkState::Quit;
                    }
                    // недоступные каталоги и файлы пропускаем
                    let Ok(e) = e else { return WalkState::Continue };
                    if !e.file_type().is_some_and(|t| t.is_file()) {
                        return WalkState::Continue;
                    }
                    let ext = e.path().extension().unwrap_or_default().to_string_lossy().to_lowercase();
                    if docs::is_document(&ext) {
                        later.lock().unwrap().push((e.into_path(), ext));
                        return WalkState::Continue;
                    }
                    self.files.fetch_add(1, Relaxed);
                    let mut v = Vec::new();
                    let sink = Bytes(|line, bytes| {
                        v.push(hit(Spot::Line(line as usize), bytes, &self.m));
                        self.n.fetch_add(1, Relaxed);
                        Ok(!self.stop())
                    });
                    let _ = s.search_path(&self.m, e.path(), sink);
                    self.give(e.path(), v);
                    WalkState::Continue
                })
            });
        let mut later = later.into_inner().unwrap();
        later.sort();
        let (next, pdf) = (AtomicUsize::new(0), proc::which("pdftotext"));
        std::thread::scope(|s| {
            for _ in 0..threads.min(later.len()) {
                s.spawn(|| {
                    while let Some((p, ext)) = later.get(next.fetch_add(1, Relaxed)).filter(|_| !self.stop()) {
                        self.document(p, ext, pdf.as_deref());
                    }
                });
            }
        });
    }

    fn give(&self, path: &Path, hits: Vec<Hit>) {
        if !hits.is_empty() {
            let path = path.strip_prefix(self.base).unwrap_or(path).to_string_lossy().into_owned();
            (self.found)(Found { path, hits });
        }
    }

    fn document(&self, p: &Path, ext: &str, pdf: Option<&Path>) {
        let sk = &self.skipped;
        let size = p.metadata().map_or(0, |m| m.len());
        let limit = if storage::is_remote(p) { 50 << 20 } else { 500 << 20 };
        self.files.fetch_add(1, Relaxed);
        if ext == "pdf" && pdf.is_none() {
            sk.no_tool.fetch_add(1, Relaxed);
            return;
        }
        // битый документ не должен прервать поиск в остальных
        let read = || self.cache.get(p, ext, pdf, self.cancel);
        let text = if size > limit { None } else { std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).ok().flatten() };
        let Some(v) = text else {
            sk.closed.fetch_add(1, Relaxed);
            return;
        };
        if v.is_empty() {
            sk.empty.fetch_add(1, Relaxed);
        }
        let mut out = vec![];
        for (i, b) in v.iter().enumerate() {
            if self.stop() {
                break;
            }
            if !self.m.is_match(b.text.as_bytes()).unwrap_or(false) {
                continue;
            }
            // соседние абзацы той же страницы: по ним видно, то ли это место
            let page = |b: &docs::Block| if let Spot::Page(n) = b.place { n } else { 0 };
            let near = |i: Option<usize>| i.and_then(|i| v.get(i)).filter(|x| page(x) == page(b)).map_or(String::new(), |x| clean(&x.text));
            let before = near(i.checked_sub(1));
            let from = before.chars().count().saturating_sub(AFTER);
            let around = [before.chars().skip(from).collect(), near(Some(i + 1)).chars().take(AFTER).collect()];
            out.push(Hit { around: Some(Box::new(around)), ..hit(b.place, b.text.as_bytes(), &self.m) });
            self.n.fetch_add(1, Relaxed);
        }
        self.give(p, out);
    }
}

/// Сколько строк показывать до найденной и после неё.
const ABOVE: usize = 6;
const BELOW: usize = 60;

/// Строки текстового файла вокруг найденной, с номерами.
pub fn lines_near(path: &Path, line: usize, cancel: &CancellationToken) -> Vec<(usize, String)> {
    let Ok(f) = std::fs::File::open(path) else { return vec![] };
    let mut r = BufReader::with_capacity(64 << 10, f);
    let first = line.saturating_sub(ABOVE).max(1);
    let (mut n, mut cur, mut out) = (1, Vec::new(), Vec::new());
    while n < first + ABOVE + BELOW && !cancel.is_cancelled() {
        let (used, end) = match r.fill_buf() {
            Ok([]) | Err(_) => break,
            Ok(b) => match b.iter().position(|c| *c == b'\n') {
                Some(i) => (i + 1, true),
                None => (b.len(), false),
            },
        };
        if n >= first && cur.len() < LONG {
            // длинную строку целиком в память не берём
            cur.extend(&r.buffer()[..used.min(LONG)]);
        }
        r.consume(used);
        if end {
            if n >= first {
                out.push((n, clean(&String::from_utf8_lossy(&std::mem::take(&mut cur)))));
            }
            n += 1;
        }
    }
    if !cur.is_empty() {
        out.push((n, clean(&String::from_utf8_lossy(&cur))));
    }
    out
}
const LONG: usize = 2000;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn all(base: &Path, q: &str) -> (Vec<(String, usize, String)>, Option<String>) {
        let v = Mutex::new(Vec::new());
        let note = run(base, q, &CancellationToken::new(), &AtomicUsize::new(0), &docs::Cache::default(), &|h| v.lock().unwrap().push(h));
        let number = |p| match p {
            Spot::Line(n) | Spot::Page(n) | Spot::Para(n) | Spot::Slide(_, n) => n,
        };
        let v = v.into_inner().unwrap().into_iter();
        let mut v: Vec<_> = v.flat_map(|f: Found| f.hits.into_iter().map(move |h| (f.path.clone(), number(h.place), h.text))).collect();
        v.sort();
        (v, note)
    }
    fn row(p: &str, n: usize, t: &str) -> (String, usize, String) {
        (p.replace('/', std::path::MAIN_SEPARATOR_STR), n, t.to_string())
    }

    #[test]
    fn whole_lines_for_replacing() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join(".git")).unwrap();
        fs::write(d.path().join(".gitignore"), "skip.txt\n").unwrap();
        for (f, t) in [
            ("a.txt", b"\told one old\r\nnothing\r\nOLD".to_vec()),
            ("skip.txt", b"old".to_vec()),
            ("cp1251.txt", b"\xcf\xf0 old".to_vec()),
            ("x.bin", b"old\0".to_vec()),
            ("doc.docx", b"old".to_vec()),
            ("wide.txt", b"\xff\xfeo\0l\0d\0".to_vec()),
        ] {
            fs::write(d.path().join(f), t).unwrap();
        }
        let (m, _) = matcher("old").unwrap();
        let v = Mutex::new(vec![]);
        let note = lines(d.path(), &m, &CancellationToken::new(), &|l| v.lock().unwrap().push(l));
        let mut v = v.into_inner().unwrap();
        v.sort_by(|a, b| a.path.cmp(&b.path));
        let line = |line, text: &[u8], count| Whole { line, text: text.to_vec(), count };
        assert_eq!(
            v,
            [
                Lines { path: "a.txt".into(), utf8: true, lines: vec![line(1, b"\told one old", 2), line(3, b"OLD", 1)] },
                Lines { path: "cp1251.txt".into(), utf8: false, lines: vec![line(1, b"\xcf\xf0 old", 1)] },
            ]
        );
        assert_eq!(note.as_deref(), Some("UTF-16, not changed: 1"));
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
        run(d.path(), "иголка", &CancellationToken::new(), &AtomicUsize::new(0), &docs::Cache::default(), &|h| v.lock().unwrap().push(h));
        let h = v.into_inner().unwrap().remove(0).hits.remove(0);
        assert!(h.text.chars().count() < 400);
        assert_eq!(h.text.chars().skip(h.mark.0).take(h.mark.1 - h.mark.0).collect::<String>(), "Иголка");

        fs::write(d.path().join("g"), "да\n".repeat(MAX_HITS + 10)).unwrap();
        let (v, note) = all(d.path(), "да");
        assert_eq!(v.len(), MAX_HITS);
        assert!(note.unwrap().contains("first"));
        let c = CancellationToken::new();
        c.cancel();
        run(d.path(), "да", &c, &AtomicUsize::new(0), &docs::Cache::default(), &|_| panic!("отменено"));
    }

    /// Документ Word, в котором каждая строка — абзац.
    fn docx(p: &Path, text: &[&str]) {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(fs::File::create(p).unwrap());
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        let body: String = text.iter().map(|t| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>")).collect();
        write!(z, "<w:document><w:body>{body}</w:body></w:document>").unwrap();
        z.finish().unwrap();
    }

    #[test]
    fn looks_inside_documents() {
        let d = tempfile::tempdir().unwrap();
        docx(&d.path().join("Письмо.DOCX"), &["Здравствуйте", "", "ждём\u{a0}оплату", "до пятницы"]);
        fs::write(d.path().join("битый.docx"), "оплату").unwrap();
        fs::write(d.path().join("t.txt"), "раз\nпро оплату\nтри").unwrap();
        let (v, note) = all(d.path(), "ждём оплату|про оплату");
        assert_eq!(v, [row("t.txt", 2, "про оплату"), row("Письмо.DOCX", 3, "ждём оплату")]);
        assert_eq!(note.unwrap(), "unreadable documents: 1");
        let v = Mutex::new(vec![]);
        run(d.path(), "ждём", &CancellationToken::new(), &AtomicUsize::new(0), &docs::Cache::default(), &|h| v.lock().unwrap().push(h));
        assert_eq!(*v.into_inner().unwrap()[0].hits[0].around.clone().unwrap(), ["Здравствуйте".to_string(), "до пятницы".into()]);
    }

    #[test]
    fn neighbours_of_a_line() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        fs::write(&f, (1..=200).map(|i| if i == 99 { "ш".repeat(90_000) + "\n" } else { format!("строка {i}\r\n") }).collect::<String>() + "конец").unwrap();
        let c = CancellationToken::new();
        let v = lines_near(&f, 100, &c);
        assert_eq!((v[0].clone(), v[6].clone(), v.len()), ((94, "строка 94".into()), (100, "строка 100".into()), ABOVE + BELOW));
        assert!(v[5].1.len() < 70_000 && v[5].1.starts_with('ш'));
        assert_eq!(lines_near(&f, 201, &c).last().unwrap(), &(201, "конец".to_string()));
        assert_eq!(lines_near(&f, 1, &c)[0].1, "строка 1");
        assert!(lines_near(&d.path().join("нет"), 1, &c).is_empty());
    }
}
