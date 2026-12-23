//! Генерация превью. Всё здесь выполняется в фоне и проверяет токен отмены.
use easy_tui_core::{tr, trf};
use crate::icons::Icons;
use crate::theme::Palette;
use anyhow::{bail, Context, Result};
use easy_tui_core::config::Config;
use easy_tui_core::entry::{self, ext_of, human_size, Entry};
use easy_tui_core::{archive, proc, storage, CancellationToken};
use image::DynamicImage;
use ratatui::layout::Size;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::{FilterType, Resize};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Color as SynColor, ScopeSelectors, StyleModifier, Theme as SynTheme, ThemeItem, ThemeSettings};
use syntect::parsing::SyntaxSet;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const TOOL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_LINES: usize = 4000;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
    pub size: (u16, u16),
    pub page: usize,
}

pub struct Image {
    pub proto: Protocol,
    pub id: u64,
}

pub struct Preview {
    pub lines: Vec<Line<'static>>,
    pub image: Option<Image>,
    /// Число страниц PDF.
    pub pages: Option<usize>,
    pub cost: usize,
}

pub struct Env {
    pub cfg: Config,
    pub pal: Palette,
    pub icons: Icons,
    /// `None` — картинки выключены.
    pub picker: Option<Picker>,
}

pub fn build(key: &Key, env: &Env, cancel: &CancellationToken) -> Result<Preview> {
    let mut b = Builder { key, env, cancel, lines: vec![], image: None, pages: None };
    let e = Entry::read(key.path.clone())?;
    if e.broken {
        b.text(trf!("Битая ссылка → {}", "Broken link → {}", e.link_target.unwrap_or_default().display()));
    } else if e.is_dir {
        b.dir()?;
    } else if !std::fs::metadata(&key.path)?.is_file() {
        b.text(tr!("Специальный файл: сокет, канал или устройство", "Special file: socket, pipe or device"));
    } else {
        b.file(&e)?;
    }
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    let text: usize = b.lines.iter().flat_map(|l| &l.spans).map(|s| s.content.len() + 48).sum();
    let img = b.image.as_ref().map_or(0, |_| {
        let f = env.picker.as_ref().map_or((10, 20), |p| (p.font_size().width as usize, p.font_size().height as usize));
        key.size.0 as usize * key.size.1 as usize * f.0 * f.1 * 4
    });
    Ok(Preview { lines: b.lines, image: b.image, pages: b.pages, cost: text + img })
}

struct Builder<'a> {
    key: &'a Key,
    env: &'a Env,
    cancel: &'a CancellationToken,
    lines: Vec<Line<'static>>,
    image: Option<Image>,
    pages: Option<usize>,
}

/// Управляющие символы из чужих файлов не должны попасть в терминал.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Перенос стилизованной строки по словам.
pub fn wrap(line: Line<'static>, width: usize, indent: usize) -> Vec<Line<'static>> {
    if width < 4 || line.width() <= width {
        return vec![line];
    }
    let mut out = Vec::new();
    let mut cur: Vec<Span<'static>> = Vec::new();
    let mut w = 0;
    let flush = |cur: &mut Vec<Span<'static>>, w: &mut usize, out: &mut Vec<Line<'static>>| {
        out.push(Line::from(std::mem::take(cur)));
        if indent > 0 {
            cur.push(Span::raw(" ".repeat(indent)));
        }
        *w = indent;
    };
    for s in line.spans {
        for word in s.content.split_inclusive(' ') {
            let ww = word.width();
            if w + word.trim_end().width() > width && w > indent {
                flush(&mut cur, &mut w, &mut out);
            }
            if ww <= width.saturating_sub(w) || word.trim_end().width() <= width - w {
                cur.push(Span::styled(word.to_string(), s.style));
                w += ww;
                continue;
            }
            // слово длиннее строки — режем посимвольно
            let mut piece = String::new();
            for c in word.chars() {
                let cw = c.width().unwrap_or(0);
                if w + cw > width {
                    cur.push(Span::styled(std::mem::take(&mut piece), s.style));
                    flush(&mut cur, &mut w, &mut out);
                }
                piece.push(c);
                w += cw;
            }
            cur.push(Span::styled(piece, s.style));
        }
    }
    if !cur.is_empty() {
        out.push(Line::from(cur));
    }
    out
}

pub fn decode(b: &[u8]) -> (String, &'static str) {
    if let Some((enc, _)) = encoding_rs::Encoding::for_bom(b) {
        return (enc.decode(b).0.into_owned(), enc.name());
    }
    // последний символ мог быть разрезан границей чтения
    match std::str::from_utf8(b) {
        Ok(s) => return (s.into(), "UTF-8"),
        Err(e) if e.valid_up_to() + 4 > b.len() && e.error_len().is_none() => {
            return (String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(), "UTF-8")
        }
        _ => {}
    }
    let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    d.feed(b, true);
    let enc = d.guess(None, chardetng::Utf8Detection::Deny);
    (enc.decode(b).0.into_owned(), enc.name())
}

fn looks_binary(b: &[u8]) -> bool {
    let utf16 = b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]);
    let head = &b[..b.len().min(8192)];
    let ctl = head.iter().filter(|c| **c < 9 || (14..32).contains(*c) && **c != 27).count();
    !utf16 && (head.contains(&0) || ctl * 20 > head.len())
}

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn syn_theme(p: &Palette) -> SynTheme {
    let col = |c: ratatui::style::Color| match c {
        ratatui::style::Color::Rgb(r, g, b) => SynColor { r, g, b, a: 255 },
        _ => SynColor::WHITE,
    };
    let rules = [
        ("comment", p.muted),
        ("string", p.green),
        ("constant.numeric, constant.language, constant.character", p.purple),
        ("keyword, storage", p.red),
        ("keyword.operator", p.fg),
        ("entity.name.function, support.function", p.aqua),
        ("entity.name, support.type, support.class", p.yellow),
        ("entity.name.tag", p.blue),
        ("entity.other.attribute-name", p.yellow),
        ("variable.parameter, variable.language", p.blue),
        ("meta.preprocessor", p.aqua),
        ("markup.heading", p.yellow),
        ("markup.inserted", p.green),
        ("markup.deleted", p.red),
    ];
    SynTheme {
        settings: ThemeSettings { foreground: Some(col(p.fg)), ..Default::default() },
        scopes: rules
            .iter()
            .filter_map(|(s, c)| {
                let style = StyleModifier { foreground: Some(col(*c)), ..Default::default() };
                Some(ThemeItem { scope: s.parse::<ScopeSelectors>().ok()?, style })
            })
            .collect(),
        ..Default::default()
    }
}

/// Ввод-вывод превью ограничен: распаковка «бомбы» не должна съесть память.
fn read_capped(r: impl Read, cap: u64) -> std::io::Result<Vec<u8>> {
    let mut v = Vec::new();
    r.take(cap).read_to_end(&mut v)?;
    Ok(v)
}

impl Builder<'_> {
    fn text(&mut self, s: impl AsRef<str>) {
        let st = Style::new().fg(self.env.pal.fg);
        self.lines.push(Line::styled(clean(s.as_ref()), st));
    }
    fn note(&mut self, s: impl AsRef<str>) {
        let st = Style::new().fg(self.env.pal.muted);
        self.lines.push(Line::styled(clean(s.as_ref()), st));
    }
    fn field(&mut self, k: &str, v: impl AsRef<str>) {
        let p = &self.env.pal;
        self.lines.push(Line::from(vec![
            Span::styled(format!("{k:<12}"), Style::new().fg(p.yellow)),
            Span::styled(clean(v.as_ref()), Style::new().fg(p.fg)),
        ]));
    }
    fn width(&self) -> usize {
        self.key.size.0 as usize
    }
    fn tool(&self, c: &mut Command, limit: u64) -> std::io::Result<Vec<u8>> {
        proc::output(c, self.cancel, TOOL_TIMEOUT, limit)
    }
    /// Путь для внешней утилиты: он абсолютный, поэтому не может начаться с `-`.
    fn path(&self) -> &Path {
        &self.key.path
    }

    fn dir(&mut self) -> Result<()> {
        let mut v = entry::read_dir(self.path(), self.cancel)?;
        v.retain(|e| self.env.cfg.show_hidden || !e.hidden);
        entry::sort(&mut v, entry::Sort { by: entry::SortBy::Name, invert: false, dirs_first: true });
        let dirs = v.iter().filter(|e| e.is_dir).count();
        self.note(trf!("каталогов: {dirs}, файлов: {}", "folders: {dirs}, files: {}", v.len() - dirs));
        for e in v.iter().take(MAX_LINES) {
            let (i, t) = self.env.icons.file(e);
            let c = self.env.pal.tint(t);
            self.lines.push(Line::from(vec![
                Span::styled(format!("{i} "), Style::new().fg(c)),
                Span::styled(clean(&e.name), Style::new().fg(if e.is_dir { c } else { self.env.pal.fg })),
            ]));
        }
        Ok(())
    }

    fn file(&mut self, e: &Entry) -> Result<()> {
        let ext = e.ext();
        // такие форматы читаются целиком: по сети это долго и может быть платно
        const LIMIT: u64 = 50 << 20;
        let whole = !matches!(ext.as_str(), "txt" | "log" | "md" | "csv" | "json" | "xml" | "sql");
        if whole && e.size.unwrap_or(0) > LIMIT && storage::is_remote(self.path()) {
            self.note(tr!("большой файл в хранилище: чтобы не скачивать его целиком, показаны только сведения", "large file in remote storage: only details are shown to avoid downloading all of it"));
            return self.binary(e);
        }
        let r = match ext.as_str() {
            "md" | "markdown" | "mkd" => self.markdown(),
            "pdf" => self.pdf(),
            "docx" | "odt" | "pptx" | "odp" => self.office_text(&ext),
            "xlsx" | "xls" | "ods" | "xlsm" | "xlsb" => self.sheet(),
            "doc" => self.old_doc(),
            "svg" => self.svg(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tiff" | "tif" => self.picture(),
            "avif" | "heic" | "heif" => self.picture_via_tool(),
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "mp3" | "flac" | "ogg"
            | "opus" | "wav" | "m4a" | "aac" => self.media(),
            _ if archive::is_archive(&e.name) => self.archive(e),
            _ => self.text_or_hex(e),
        };
        if let Err(err) = r {
            if self.cancel.is_cancelled() {
                return Err(err);
            }
            // превью формата не удалось — показываем причину и сведения о файле
            self.lines.clear();
            self.image = None;
            self.pages = None;
            self.lines.push(Line::styled(clean(&format!("{err:#}")), Style::new().fg(self.env.pal.orange)));
            self.lines.push(Line::default());
            self.binary(e)?;
        }
        Ok(())
    }

    fn text_or_hex(&mut self, e: &Entry) -> Result<()> {
        let head = read_capped(File::open(self.path())?, self.env.cfg.preview_text_kb * 1024)?;
        if looks_binary(&head) {
            return self.binary(e);
        }
        let (s, enc) = decode(&head);
        if enc != "UTF-8" {
            self.note(trf!("кодировка: {enc}", "encoding: {enc}"));
        }
        let first = s.lines().next().unwrap_or("");
        let set = syntaxes();
        let syn = set
            .find_syntax_by_extension(&e.name)
            .or_else(|| set.find_syntax_by_extension(&ext_alias(&ext_of(&e.name))))
            .or_else(|| set.find_syntax_by_first_line(first));
        self.code(&s, syn, self.env.cfg.preview_line_numbers);
        if e.size.unwrap_or(0) > head.len() as u64 {
            self.note(trf!("… показано {} из {}", "… showing {} of {}", human_size(head.len() as u64), human_size(e.size.unwrap_or(0))));
        }
        Ok(())
    }

    fn code(&mut self, s: &str, syn: Option<&syntect::parsing::SyntaxReference>, numbers: bool) {
        let theme = syn_theme(&self.env.pal);
        let mut hl = syn.map(|x| HighlightLines::new(x, &theme));
        let p = self.env.pal.clone();
        let digits = s.lines().count().clamp(1, MAX_LINES).to_string().len().max(3);
        for (i, l) in s.lines().take(MAX_LINES).enumerate() {
            if self.cancel.is_cancelled() {
                return;
            }
            let mut spans = Vec::new();
            if numbers {
                spans.push(Span::styled(format!("{:>digits$} ", i + 1), Style::new().fg(p.border)));
            }
            // подсветка строк вроде минифицированного JS стоит секунды
            let short = l.len() < 2000;
            let l = if short { l } else { &l[..l.floor_char_boundary(2000)] };
            let full = format!("{l}\n");
            match hl.as_mut().filter(|_| short).and_then(|h| h.highlight_line(&full, syntaxes()).ok()) {
                Some(parts) => spans.extend(parts.into_iter().map(|(st, t)| {
                    let f = st.foreground;
                    Span::styled(clean(t), Style::new().fg(ratatui::style::Color::Rgb(f.r, f.g, f.b)))
                })),
                None => spans.push(Span::styled(clean(l), Style::new().fg(p.fg))),
            }
            self.lines.push(Line::from(spans));
        }
    }

    fn binary(&mut self, e: &Entry) -> Result<()> {
        let mime = mime_guess::from_path(self.path()).first_or_octet_stream();
        self.field(tr!("Тип", "Type"), mime.essence_str());
        self.field(tr!("Размер", "Size"), trf!("{} ({} байт)", "{} ({} bytes)", human_size(e.size.unwrap_or(0)), e.size.unwrap_or(0)));
        if let Some(m) = e.mode {
            self.field(tr!("Права", "Mode"), mode_string(m));
        }
        self.field(tr!("Изменён", "Modified"), fmt_time(e.mtime));
        self.field(tr!("Создан", "Created"), fmt_time(e.btime));
        self.lines.push(Line::default());
        let head = read_capped(File::open(self.path())?, 512)?;
        let per = if self.width() >= 70 { 16 } else { 8 };
        for (i, c) in head.chunks(per).enumerate() {
            let hex: String = c.iter().map(|b| format!("{b:02x} ")).collect();
            let asc: String = c.iter().map(|b| if (32..127).contains(b) { *b as char } else { '.' }).collect();
            let p = &self.env.pal;
            self.lines.push(Line::from(vec![
                Span::styled(format!("{:04x} ", i * per), Style::new().fg(p.muted)),
                Span::styled(format!("{hex:<w$}", w = per * 3), Style::new().fg(p.aqua)),
                Span::styled(asc, Style::new().fg(p.fg)),
            ]));
        }
        Ok(())
    }

    fn markdown(&mut self) -> Result<()> {
        let head = read_capped(File::open(self.path())?, self.env.cfg.preview_text_kb * 1024)?;
        let (s, _) = decode(&head);
        let w = self.width();
        let lines = crate::markdown::render(&s, w, &self.env.pal, |code, lang| {
            let mut b = Builder { key: self.key, env: self.env, cancel: self.cancel, lines: vec![], image: None, pages: None };
            b.code(code, syntaxes().find_syntax_by_token(&ext_alias(lang)), false);
            b.lines
        });
        self.lines.extend(lines);
        Ok(())
    }

    // ---- картинки ----

    fn decode_image(&self, bytes: &[u8]) -> Result<DynamicImage> {
        let mut r = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut lim = image::Limits::default();
        lim.max_alloc = Some(512 << 20);
        r.limits(lim);
        Ok(r.decode()?)
    }

    /// Масштабирует под панель и кодирует под протокол терминала.
    fn show(&mut self, img: DynamicImage) -> Result<()> {
        static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let Some(p) = &self.env.picker else { return Ok(()) };
        let used = self.lines.len() as u16;
        let size = Size::new(self.key.size.0, self.key.size.1.saturating_sub(used + 1));
        if size.width == 0 || size.height == 0 || self.cancel.is_cancelled() {
            return Ok(());
        }
        let proto = p.new_protocol(img, size, Resize::Fit(Some(FilterType::Lanczos3)))?;
        self.image = Some(Image { proto, id: ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) });
        Ok(())
    }

    fn picture(&mut self) -> Result<()> {
        let size = std::fs::metadata(self.path())?.len();
        if size > 200 << 20 {
            bail!("{}", tr!("картинка слишком большая для превью", "the image is too large to preview"));
        }
        let bytes = std::fs::read(self.path())?;
        let img = self.decode_image(&bytes).context(tr!("не удалось прочитать картинку", "could not read the image"))?;
        self.note(format!("{}×{}  {}", img.width(), img.height(), human_size(size)));
        self.show(img)
    }

    fn picture_via_tool(&mut self) -> Result<()> {
        let tools: [(&str, &[&str], &[&str]); 3] = [
            ("magick", &[], &["png:-"]),
            ("ffmpeg", &["-v", "error", "-i"], &["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]),
            ("convert", &[], &["png:-"]),
        ];
        for (name, before, after) in tools {
            let Some(bin) = proc::which(name) else { continue };
            let mut c = Command::new(bin);
            c.args(before).arg(self.path()).args(after);
            if let Ok(img) = self.tool(&mut c, 256 << 20).map_err(Into::into).and_then(|b| self.decode_image(&b)) {
                self.note(format!("{}×{}", img.width(), img.height()));
                return self.show(img);
            }
        }
        bail!("{}", tr!("для AVIF и HEIC нужен ImageMagick или ffmpeg", "AVIF and HEIC need ImageMagick or ffmpeg"))
    }

    fn svg(&mut self) -> Result<()> {
        use resvg::{tiny_skia, usvg};
        if self.env.picker.is_none() {
            let e = Entry::read(self.path().into())?;
            return self.text_or_hex(&e);
        }
        static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
        let fonts = FONTS.get_or_init(usvg::FontdbResolver::system);
        let data = read_capped(File::open(self.path())?, 32 << 20)?;
        let res = usvg::Resolvers { font: fonts, ..Default::default() };
        // from_data_nested не читает чужие файлы, на которые ссылается SVG
        let tree = usvg::Tree::from_data_nested(&data, &usvg::Options::default(), &res).context(tr!("не удалось разобрать SVG", "could not parse the SVG"))?;
        let s = tree.size();
        let k = (1200.0 / s.width().max(s.height())).min(8.0);
        let (w, h) = ((s.width() * k).ceil().max(1.0) as u32, (s.height() * k).ceil().max(1.0) as u32);
        let mut pm = tiny_skia::Pixmap::new(w, h).context(tr!("пустой SVG", "empty SVG"))?;
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
        let png = pm.encode_png()?;
        self.note(format!("SVG {}×{}", s.width(), s.height()));
        let img = self.decode_image(&png)?;
        self.show(img)
    }

    fn graphical(&self) -> bool {
        self.env.picker.as_ref().is_some_and(|p| p.protocol_type() != ProtocolType::Halfblocks)
    }

    fn pdf(&mut self) -> Result<()> {
        if let Some(bin) = proc::which("pdfinfo") {
            if let Ok(o) = self.tool(Command::new(bin).arg(self.path()), 1 << 20) {
                let s = String::from_utf8_lossy(&o);
                self.pages = s.lines().find_map(|l| l.strip_prefix("Pages:")?.trim().parse().ok());
            }
        }
        let page = (self.key.page + 1).min(self.pages.unwrap_or(usize::MAX)).to_string();
        let of = self.pages.map_or(String::new(), |n| trf!(" из {n}", " of {n}"));
        self.note(trf!("страница {page}{of}", "page {page}{of}"));
        // полублоками текст страницы не прочесть — там полезнее pdftotext
        if self.graphical() {
            if let Some(bin) = proc::which("pdftoppm") {
                let f = self.env.picker.as_ref().map(|p| p.font_size()).expect("graphical");
                let px = (self.key.size.0 as u32 * f.width as u32).max(self.key.size.1 as u32 * f.height as u32);
                let mut c = Command::new(bin);
                c.args(["-f", &page, "-l", &page, "-singlefile", "-png", "-scale-to", &px.clamp(400, 3000).to_string()]);
                c.arg(self.path());
                let img = self.tool(&mut c, 256 << 20).map_err(Into::into).and_then(|b| self.decode_image(&b));
                if let Ok(img) = img {
                    return self.show(img);
                }
            }
        }
        let bin = proc::which("pdftotext").context(tr!("для PDF нужны утилиты poppler (pdftoppm, pdftotext)", "PDF needs the poppler tools (pdftoppm, pdftotext)"))?;
        let mut c = Command::new(bin);
        c.args(["-f", &page, "-l", &page, "-layout", "-enc", "UTF-8"]).arg(self.path()).arg("-");
        let o = self.tool(&mut c, 4 << 20).context(tr!("pdftotext не смог прочитать файл", "pdftotext could not read the file"))?;
        let s = String::from_utf8_lossy(&o).into_owned();
        if s.trim().is_empty() {
            self.note(tr!("на странице нет текста", "no text on this page"));
        }
        for l in s.lines() {
            self.text(l);
        }
        Ok(())
    }

    // ---- документы ----

    fn office_text(&mut self, ext: &str) -> Result<()> {
        let mut z = zip::ZipArchive::new(BufReader::new(File::open(self.path())?)).context(tr!("файл повреждён", "the file is damaged"))?;
        let mut parts: Vec<String> = match ext {
            "docx" => vec!["word/document.xml".into()],
            "pptx" => z
                .file_names()
                .filter_map(|n| n.ok())
                .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
                .map(|n| n.into_owned())
                .collect(),
            _ => vec!["content.xml".into()],
        };
        parts.sort_by(|a, b| entry::natural_cmp(a, b));
        for (i, part) in parts.iter().enumerate() {
            if self.lines.len() > MAX_LINES || self.cancel.is_cancelled() {
                break;
            }
            if ext == "pptx" {
                self.heading(&trf!("Слайд {}", "Slide {}", i + 1));
            }
            let xml = read_capped(z.by_name(part).context(tr!("неожиданная структура документа", "unexpected document structure"))?, 32 << 20)?;
            self.office_xml(&String::from_utf8_lossy(&xml))?;
        }
        Ok(())
    }

    fn heading(&mut self, s: &str) {
        let st = Style::new().fg(self.env.pal.yellow).add_modifier(Modifier::BOLD);
        self.lines.push(Line::styled(clean(s), st));
    }

    fn office_xml(&mut self, xml: &str) -> Result<()> {
        use quick_xml::events::Event;
        let mut r = quick_xml::Reader::from_str(xml);
        let (mut cur, mut in_text, mut head, mut row, mut cells) = (String::new(), false, false, 0u32, Vec::<String>::new());
        // в Word и PowerPoint текст лежит в <t>, в OpenDocument — прямо в <p>/<h>
        let ooxml = !xml.contains("office:document-content");
        let w = self.width();
        loop {
            match r.read_event()? {
                Event::Start(e) => match e.local_name().as_ref() {
                    "t" => in_text = true,
                    "p" | "h" if !ooxml => {
                        in_text = true;
                        head = e.local_name().as_ref() == "h";
                    }
                    "tr" | "table-row" => {
                        row += 1;
                        cells.clear();
                    }
                    _ => {}
                },
                Event::Empty(e) => match e.local_name().as_ref() {
                    "tab" => cur.push_str("    "),
                    "s" if !ooxml => cur.push(' '),
                    "br" | "line-break" => cur.push(' '),
                    "pStyle" if e.attributes_raw().contains("eading") || e.attributes_raw().contains("Title") => head = true,
                    _ => {}
                },
                Event::Text(t) if in_text => cur.push_str(&t),
                Event::GeneralRef(g) if in_text => match g.resolve_char_ref()? {
                    Some(c) => cur.push(c),
                    None => cur.push_str(quick_xml::escape::resolve_predefined_entity(&g).unwrap_or("")),
                },
                Event::End(e) => match e.local_name().as_ref() {
                    "t" => in_text = false,
                    "p" | "h" => {
                        in_text &= ooxml;
                        let s = std::mem::take(&mut cur);
                        if row > 0 {
                            match cells.last_mut() {
                                Some(c) => *c = format!("{c} {s}").trim().into(),
                                None => cells.push(s),
                            }
                        } else {
                            let st = if std::mem::take(&mut head) {
                                Style::new().fg(self.env.pal.yellow).add_modifier(Modifier::BOLD)
                            } else {
                                Style::new().fg(self.env.pal.fg)
                            };
                            self.lines.extend(wrap(Line::styled(clean(&s), st), w, 0));
                        }
                    }
                    "tc" | "table-cell" if row > 0 => cells.push(String::new()),
                    "tr" | "table-row" => {
                        row = row.saturating_sub(1);
                        while cells.last().is_some_and(|c| c.is_empty()) {
                            cells.pop();
                        }
                        let s = format!("│ {} │", cells.join(" │ "));
                        cells.clear();
                        self.text(s);
                    }
                    _ => {}
                },
                Event::Eof => return Ok(()),
                _ => {}
            }
            if self.lines.len() > MAX_LINES || self.cancel.is_cancelled() {
                return Ok(());
            }
        }
    }

    fn sheet(&mut self) -> Result<()> {
        use calamine::Reader;
        if std::fs::metadata(self.path())?.len() > 30 << 20 {
            bail!("{}", tr!("таблица слишком большая для превью", "the spreadsheet is too large to preview"));
        }
        let mut wb = calamine::open_workbook_auto(self.path()).context(tr!("не удалось прочитать таблицу", "could not read the spreadsheet"))?;
        for name in wb.sheet_names().iter().take(10) {
            if self.cancel.is_cancelled() {
                break;
            }
            self.heading(name);
            let Ok(r) = wb.worksheet_range(name) else { continue };
            let rows: Vec<Vec<String>> =
                r.rows().take(200).map(|r| r.iter().take(20).map(|c| clean(&c.to_string())).collect()).collect();
            let p = self.env.pal.clone();
            self.lines.extend(crate::markdown::table(&rows, false, self.width(), &p));
            if r.height() > 200 {
                self.note(trf!("… всего строк: {}", "… rows in total: {}", r.height()));
            }
            self.lines.push(Line::default());
        }
        Ok(())
    }

    fn old_doc(&mut self) -> Result<()> {
        let w = self.width();
        let mut text = None;
        for (tool, args) in [("antiword", vec!["-m", "UTF-8.txt"]), ("catdoc", vec!["-d", "utf-8"])] {
            if let Some(bin) = proc::which(tool) {
                text = self.tool(Command::new(bin).args(args).arg(self.path()), 4 << 20).ok().filter(|t| !t.is_empty());
            }
            if text.is_some() {
                break;
            }
        }
        if text.is_none() {
            let bin = crate::opener::libreoffice(&self.env.cfg).context(tr!("для .doc нужен antiword, catdoc или LibreOffice", ".doc needs antiword, catdoc or LibreOffice"))?;
            let dir = TempDir::new()?;
            let mut c = Command::new(bin);
            // отдельный профиль: иначе запущенный LibreOffice перехватит команду
            c.arg(format!("-env:UserInstallation=file://{}", dir.0.join("profile").display()));
            c.args(["--headless", "--convert-to", "txt:Text (encoded):UTF8", "--outdir"]).arg(&dir.0).arg(self.path());
            self.tool(&mut c, 1 << 20)?;
            let out = dir.0.join(self.path().file_stem().unwrap_or_default()).with_extension("txt");
            text = Some(read_capped(File::open(out)?, 4 << 20)?);
        }
        let s = String::from_utf8_lossy(&text.unwrap_or_default()).into_owned();
        for l in s.lines().take(MAX_LINES) {
            let l = Line::styled(clean(l), Style::new().fg(self.env.pal.fg));
            self.lines.extend(wrap(l, w, 0));
        }
        Ok(())
    }

    // ---- архивы и медиа ----

    fn archive(&mut self, e: &Entry) -> Result<()> {
        let items = self.archive_items(&e.name)?;
        let files = items.iter().filter(|i| !i.is_dir).count();
        let total: u64 = items.iter().map(|i| i.size).sum();
        self.note(trf!("файлов: {files}, {} → {}", "files: {files}, {} → {}", human_size(e.size.unwrap_or(0)), human_size(total)));
        let p = self.env.pal.clone();
        for i in items.iter().take(MAX_LINES) {
            let path = i.path.replace('\\', "/");
            let path = path.trim_end_matches('/');
            let depth = path.matches('/').count();
            let name = clean(path.rsplit('/').next().unwrap_or(path));
            let packed = i.packed.filter(|_| !i.is_dir).map_or(String::new(), |n| format!("{:>6}", human_size(n)));
            let size = if i.is_dir { String::new() } else { human_size(i.size) };
            let icon = if i.is_dir { self.env.icons.pick("\u{f07b}", "▸", "/") } else { self.env.icons.pick("\u{f15b}", "·", " ") };
            self.lines.push(Line::from(vec![
                Span::styled(format!("{size:>6} {packed:>6}  "), Style::new().fg(p.muted)),
                Span::raw("  ".repeat(depth.min(20))),
                Span::styled(format!("{icon} {name}"), Style::new().fg(if i.is_dir { p.blue } else { p.fg })),
            ]));
        }
        if items.len() > MAX_LINES {
            self.note(trf!("… всего объектов: {}", "… items in total: {}", items.len()));
        }
        Ok(())
    }

    fn archive_items(&mut self, name: &str) -> Result<Vec<archive::Item>> {
        const CAP: usize = 100_000;
        let n = name.to_lowercase();
        let file = || File::open(self.path()).map(BufReader::new);
        if matches!(ext_of(&n).as_str(), "zip" | "jar" | "apk") {
            if let Ok(mut z) = zip::ZipArchive::new(file()?) {
                let mut v = Vec::new();
                for i in 0..z.len().min(CAP) {
                    if let Ok(f) = z.by_index_raw(i) {
                        v.push(archive::Item {
                            path: f.name().map_or_else(|_| "?".into(), |n| n.into_owned()),
                            is_dir: f.is_dir(),
                            size: f.size(),
                            packed: Some(f.compressed_size()),
                        });
                    }
                }
                return Ok(v);
            }
        }
        let tar: Option<Box<dyn Read>> = if n.ends_with(".tar") {
            Some(Box::new(file()?))
        } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
            Some(Box::new(flate2::read::MultiGzDecoder::new(file()?)))
        } else {
            None
        };
        if let Some(r) = tar {
            // большой архив показываем частично, а не читаем минутами
            let mut a = tar::Archive::new(r.take(2 << 30));
            let mut v = Vec::new();
            for f in a.entries()?.take(CAP) {
                if self.cancel.is_cancelled() {
                    bail!("cancelled");
                }
                let Ok(f) = f else { break };
                v.push(archive::Item {
                    path: String::from_utf8_lossy(&f.path_bytes()).into(),
                    is_dir: f.header().entry_type().is_dir(),
                    size: f.size(),
                    packed: None,
                });
            }
            return Ok(v);
        }
        let bin = archive::find_7z(&self.env.cfg.tools.seven_zip).context(tr!("для этого архива нужен 7-Zip (7zz, 7z или 7za)", "this archive needs 7-Zip (7zz, 7z or 7za)"))?;
        let packed_tar = [".tar.", ".tbz", ".txz", ".tzst"].iter().any(|s| n.contains(s));
        if packed_tar {
            // список лежит внутри сжатого tar: 7z распаковывает его в трубу, tar читает заголовки
            let mut child = Command::new(bin)
                .args(["x", "-so", "-bsp0", "--"])
                .arg(self.path())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            let mut a = tar::Archive::new(child.stdout.take().context(tr!("нет вывода", "no output"))?);
            let mut v = Vec::new();
            for f in a.entries()?.take(CAP) {
                let Ok(f) = f else { break };
                if self.cancel.is_cancelled() {
                    break;
                }
                v.push(archive::Item {
                    path: String::from_utf8_lossy(&f.path_bytes()).into(),
                    is_dir: f.header().entry_type().is_dir(),
                    size: f.size(),
                    packed: None,
                });
            }
            let _ = child.kill();
            let _ = child.wait();
            return Ok(v);
        }
        let mut c = Command::new(bin);
        c.args(["l", "-slt", "-ba", "-sccUTF-8", "--"]).arg(self.path());
        let o = self.tool(&mut c, 32 << 20).context(tr!("7z не смог прочитать архив: он повреждён или имена зашифрованы", "7z could not read the archive: it is damaged or its file names are encrypted"))?;
        Ok(archive::parse_listing(&String::from_utf8_lossy(&o)))
    }

    fn media(&mut self) -> Result<()> {
        let bin = proc::which("ffprobe").context(tr!("для сведений о медиа нужен ffprobe (пакет ffmpeg)", "media details need ffprobe (ffmpeg package)"))?;
        let mut c = Command::new(bin);
        c.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(self.path());
        let j: serde_json::Value = serde_json::from_slice(&self.tool(&mut c, 4 << 20)?)?;
        let num = |v: &serde_json::Value| v.as_str().and_then(|s| s.parse::<f64>().ok());
        if let Some(d) = num(&j["format"]["duration"]) {
            let d = d as u64;
            self.field(tr!("Длительность", "Duration"), format!(" {}:{:02}:{:02}", d / 3600, d / 60 % 60, d % 60));
        }
        if let Some(b) = num(&j["format"]["bit_rate"]) {
            self.field(tr!("Битрейт", "Bitrate"), trf!("{:.0} кбит/с", "{:.0} kbit/s", b / 1000.0));
        }
        for s in j["streams"].as_array().into_iter().flatten() {
            let codec = s["codec_name"].as_str().unwrap_or("?");
            match s["codec_type"].as_str() {
                Some("video") => self.field(tr!("Видео", "Video"), format!("{codec} {}×{}", s["width"], s["height"])),
                Some("audio") => {
                    self.field(tr!("Аудио", "Audio"), trf!("{codec} {} Гц, каналов: {}", "{codec} {} Hz, channels: {}", s["sample_rate"].as_str().unwrap_or("?"), s["channels"]))
                }
                _ => {}
            }
        }
        for k in ["title", "artist", "album"] {
            if let Some(v) = j["format"]["tags"][k].as_str() {
                self.field(k, v);
            }
        }
        if self.env.cfg.media_thumbnails && self.env.picker.is_some() {
            if let Some(img) = self.thumbnail() {
                self.show(img)?;
            }
        }
        Ok(())
    }

    fn thumbnail(&self) -> Option<DynamicImage> {
        if let Some(bin) = proc::which("ffmpegthumbnailer") {
            let mut c = Command::new(bin);
            c.arg("-i").arg(self.path()).args(["-o", "-", "-s", "640", "-c", "png"]);
            if let Some(i) = self.tool(&mut c, 64 << 20).ok().and_then(|b| self.decode_image(&b).ok()) {
                return Some(i);
            }
        }
        let bin = proc::which("ffmpeg")?;
        let mut c = Command::new(bin);
        c.args(["-v", "error", "-i"]).arg(self.path());
        c.args(["-an", "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]);
        self.tool(&mut c, 64 << 20).ok().and_then(|b| self.decode_image(&b).ok())
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Result<TempDir> {
        let p = easy_tui_core::naming::reserve(
            &std::env::temp_dir(),
            std::ffi::OsStr::new(&format!("easy-tui-{}", std::process::id())),
            true,
        )?;
        Ok(TempDir(p))
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ext_alias(e: &str) -> String {
    match e {
        "toml" | "conf" | "cfg" | "ini" | "env" => "yaml",
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "typescript" => "js",
        "zsh" | "fish" | "shell" | "console" => "sh",
        "kt" | "swift" => "java",
        "jsonc" | "json5" | "lock" => "json",
        "vue" | "svelte" => "html",
        "rust" => "rs",
        x => x,
    }
    .into()
}

pub fn fmt_time(t: Option<SystemTime>) -> String {
    t.map_or("—".into(), |t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string())
}

pub fn mode_string(m: u32) -> String {
    let mut s = String::new();
    for i in (0..9).rev() {
        s.push(if m >> i & 1 == 1 { ['x', 'w', 'r'][i % 3] } else { '-' });
    }
    s
}

/// Начало файла для окна предпросмотра fzf.
pub fn print_head(p: &Path) -> Result<()> {
    if p.is_dir() {
        for e in entry::read_dir(p, &CancellationToken::new())?.iter().take(200) {
            println!("{}{}", clean(&e.name), if e.is_dir { "/" } else { "" });
        }
        return Ok(());
    }
    if !p.is_file() {
        println!("{}", tr!("специальный файл", "special file"));
        return Ok(());
    }
    let mut f = File::open(p)?;
    f.seek(SeekFrom::Start(0))?;
    let b = read_capped(f, 32 * 1024)?;
    if looks_binary(&b) {
        println!("{}", trf!("двоичный файл, {}", "binary file, {}", human_size(p.metadata()?.len())));
    } else {
        for l in decode(&b).0.lines().take(300) {
            println!("{}", clean(l));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn env(proto: Option<ProtocolType>) -> Env {
        let picker = proto.map(|t| {
            let mut p = Picker::halfblocks();
            p.set_protocol_type(t);
            p
        });
        Env { cfg: Config::default(), pal: Palette::new(&Default::default()), icons: Icons::Ascii, picker }
    }
    fn show(p: &Path, proto: Option<ProtocolType>) -> Preview {
        let key = Key { path: p.into(), mtime: None, size: (60, 30), page: 0 };
        build(&key, &env(proto), &CancellationToken::new()).unwrap()
    }
    fn text(p: &Path) -> String {
        show(p, None).lines.iter().map(|l| l.to_string() + "\n").collect()
    }
    fn zipped(p: &Path, files: &[(&str, &str)]) {
        let mut z = zip::ZipWriter::new(File::create(p).unwrap());
        for (n, s) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(s.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn office() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.docx");
        zipped(&p, &[("word/document.xml", "<w:document xmlns:w=\"w\"><w:body>\
            <w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>Отчёт</w:t></w:r></w:p>\
            <w:p><w:r><w:t>Раз &amp; два&#33;</w:t></w:r></w:p>\
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
            <w:p><w:r><w:t>после</w:t></w:r></w:p></w:body></w:document>")]);
        let t = text(&p);
        assert!(t.contains("Отчёт\nРаз & два!\n│ A1 │ B1 │\nпосле"), "{t}");
        let p = d.path().join("a.odt");
        zipped(&p, &[("content.xml", "<office:document-content><text:h>Глава</text:h>\
            <text:p>один <text:span>два</text:span><text:s/>три</text:p></office:document-content>")]);
        assert!(text(&p).contains("Глава\nодин два три"), "{}", text(&p));
        let p = d.path().join("a.pptx");
        let slide = |s| format!("<p:sld><a:p><a:r><a:t>{s}</a:t></a:r></a:p></p:sld>");
        zipped(&p, &[("ppt/slides/slide10.xml", &slide("десять")), ("ppt/slides/slide2.xml", &slide("второй"))]);
        assert!(text(&p).contains("Slide 1\nвторой\nSlide 2\nдесять"), "{}", text(&p));
        let p = d.path().join("a.xlsx");
        zipped(&p, &[
            ("[Content_Types].xml", "<Types/>"),
            ("_rels/.rels", "<Relationships><Relationship Id=\"r\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"),
            ("xl/workbook.xml", "<workbook xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Лист\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"),
            ("xl/_rels/workbook.xml.rels", "<Relationships><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"),
            ("xl/worksheets/sheet1.xml", "<worksheet><dimension ref=\"A1:B1\"/><sheetData><row r=\"1\"><c r=\"A1\"><v>42</v></c><c r=\"B1\" t=\"inlineStr\"><is><t>да</t></is></c></row></sheetData></worksheet>"),
        ]);
        let t = text(&p);
        assert!(t.contains("Лист") && t.contains("│ 42 │ да │"), "{t}");
        // повреждённый файл — причина и сведения, а не паника
        let p = d.path().join("bad.docx");
        std::fs::write(&p, b"PK\x03\x04junk").unwrap();
        assert!(text(&p).contains("damaged"));
    }

    #[test]
    fn images_in_every_protocol() {
        let d = tempfile::tempdir().unwrap();
        let png = d.path().join("a.png");
        DynamicImage::new_rgb8(300, 200).save(&png).unwrap();
        let svg = d.path().join("a.svg");
        std::fs::write(&svg, "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='20'><rect width='40' height='20' fill='red'/></svg>").unwrap();
        for t in [ProtocolType::Halfblocks, ProtocolType::Kitty, ProtocolType::Iterm2, ProtocolType::Sixel] {
            for p in [&png, &svg] {
                let v = show(p, Some(t));
                let s = v.image.expect("картинка").proto.size();
                assert!(s.width > 0 && s.width <= 60 && s.height > 0 && s.height < 30, "{t:?} {s:?}");
            }
        }
        assert!(text(&png).contains("300×200"));
        assert!(text(&svg).contains("<svg"));
    }

    #[test]
    fn pdf_text_and_picture() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.pdf");
        std::fs::write(&p, "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
            3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>endobj\n\
            4 0 obj<</Length 38>>stream\nBT /F 24 Tf 20 100 Td (Hello PDF) Tj ET\nendstream endobj\n\
            5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\ntrailer<</Root 1 0 R>>\n").unwrap();
        if proc::which("pdftotext").is_none() || proc::which("pdftoppm").is_none() {
            eprintln!("пропущено: нет poppler");
            return;
        }
        let t = text(&p);
        assert!(t.contains("page 1 of 1") && t.contains("Hello PDF"), "{t}");
        assert!(show(&p, Some(ProtocolType::Kitty)).image.is_some());
    }

    #[test]
    fn hostile_text() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("evil.txt");
        std::fs::write(&p, "a\x1b]0;owned\x07b\n").unwrap();
        assert!(!text(&p).contains('\x1b'));
        std::fs::write(&p, "x".repeat(300_000)).unwrap();
        assert!(text(&p).contains("showing"));
        std::fs::write(&p, "").unwrap();
        show(&p, None);
        assert_eq!(decode("привет".as_bytes()[..11].as_ref()), ("приве".into(), "UTF-8"));
        assert_eq!(decode(&encoding_rs::WINDOWS_1251.encode("Привет, это обычный русский текст").0).0, "Привет, это обычный русский текст");
    }

    #[test]
    fn wrapping_keeps_width_and_text() {
        for w in [5, 10, 17] {
            let src = "слово оченьдлинноеслово 日本語日本語 конец";
            let v = wrap(Line::raw(src), w, 2);
            assert!(v.iter().all(|l| l.to_string().trim_end().width() <= w), "{w}: {v:?}");
            let joined: String = v.iter().map(|l| l.to_string()).collect::<String>().replace(' ', "");
            assert_eq!(joined, src.replace(' ', ""));
        }
    }
}
