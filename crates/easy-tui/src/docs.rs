//! Текст документов: для превью и для поиска внутри файлов.
use anyhow::{bail, Context, Result};
use easy_tui_core::{entry, proc, tr, CancellationToken};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Slide,
    Head,
    Para,
    /// Строка таблицы.
    Row,
}

/// Место в файле. Абзац считается так же, как в превью, поэтому к нему можно перейти.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spot {
    Line(usize),
    Page(usize),
    /// Номер слайда и абзаца.
    Slide(usize, usize),
    Para(usize),
}

pub struct Block {
    pub place: Spot,
    pub text: String,
}

/// Чей текст умеет доставать `read`.
pub fn is_document(ext: &str) -> bool {
    matches!(ext, "pdf" | "docx" | "odt" | "pptx" | "odp")
}

/// Абзацы документа по порядку. `out` возвращает `false`, когда хватит.
pub fn office(path: &Path, ext: &str, cancel: &CancellationToken, out: &mut dyn FnMut(Kind, String) -> bool) -> Result<()> {
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(path)?)).context(tr!("файл повреждён", "the file is damaged"))?;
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
        if ext == "pptx" && !out(Kind::Slide, easy_tui_core::trf!("Слайд {}", "Slide {}", i + 1)) {
            break;
        }
        let mut b = Vec::new();
        z.by_name(part).context(tr!("неожиданная структура документа", "unexpected document structure"))?.take(32 << 20).read_to_end(&mut b)?;
        if !xml(&String::from_utf8_lossy(&b), cancel, out)? {
            break;
        }
    }
    Ok(())
}

fn xml(xml: &str, cancel: &CancellationToken, out: &mut dyn FnMut(Kind, String) -> bool) -> Result<bool> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    let (mut cur, mut in_text, mut head, mut row, mut cells) = (String::new(), false, false, 0u32, Vec::<String>::new());
    // в Word и PowerPoint текст лежит в <t>, в OpenDocument — прямо в <p>/<h>
    let ooxml = !xml.contains("office:document-content");
    loop {
        let mut more = true;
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
                        more = out(if std::mem::take(&mut head) { Kind::Head } else { Kind::Para }, s);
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
                    more = out(Kind::Row, s);
                }
                _ => {}
            },
            Event::Eof => return Ok(true),
            _ => {}
        }
        if !more || cancel.is_cancelled() {
            return Ok(false);
        }
    }
}

/// Приводит текст к виду, в котором его набирают: буква «й» одним знаком, обычные пробелы, без слитных «ﬁ».
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfc() {
        match c {
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            '\u{ad}' | '\u{200b}' => {}
            c if c.is_whitespace() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }
    out.trim().into()
}

/// Страницы из вывода pdftotext. Строки абзаца склеиваются: искомое часто переходит на следующую.
fn pdf_blocks(text: &str) -> Vec<Block> {
    let mut v = Vec::new();
    for (n, page) in text.split('\u{c}').enumerate() {
        let mut cur = String::new();
        for l in page.lines().map(str::trim).chain([""]) {
            if !l.is_empty() {
                let word = cur.strip_suffix('-').filter(|w| w.ends_with(char::is_alphabetic) && l.starts_with(char::is_lowercase));
                match word.map(str::len) {
                    Some(n) => cur.truncate(n), // перенос слова
                    None => cur.push(' '),
                }
                cur.push_str(l);
            } else if !cur.is_empty() {
                let text = tidy(&std::mem::take(&mut cur));
                if !text.is_empty() {
                    v.push(Block { place: Spot::Page(n + 1), text });
                }
            }
        }
    }
    v
}

/// Весь текст документа. Пустой список — текста в нём нет, например это скан.
pub fn read(path: &Path, ext: &str, pdftotext: Option<&Path>, cancel: &CancellationToken) -> Result<Vec<Block>> {
    if ext == "pdf" {
        let bin = pdftotext.context("no pdftotext")?;
        let mut c = Command::new(bin);
        c.args(["-q", "-enc", "UTF-8"]).arg(path).arg("-");
        let o = proc::output(&mut c, cancel, Duration::from_secs(60), 64 << 20)?;
        return Ok(pdf_blocks(&String::from_utf8_lossy(&o)));
    }
    let (mut v, mut n, mut slide) = (Vec::new(), 0, 0);
    office(path, ext, cancel, &mut |k, s| {
        n += 1;
        slide += usize::from(k == Kind::Slide);
        let text = tidy(&s);
        if k != Kind::Slide && !text.is_empty() {
            v.push(Block { place: if slide > 0 { Spot::Slide(slide, n) } else { Spot::Para(n) }, text });
        }
        true
    })?;
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    Ok(v)
}

type Text = Option<Arc<Vec<Block>>>;
/// Время и размер файла, для которых прочитан текст.
type Entry = (Option<SystemTime>, u64, Text);

/// Прочитанные документы: запрос меняется с каждой буквой, а доставать текст заново долго.
#[derive(Default)]
pub struct Cache(Mutex<(HashMap<PathBuf, Entry>, usize)>);

impl Cache {
    const MAX: usize = 48 << 20;

    /// `None` — прочитать не удалось: файл защищён паролем или повреждён.
    pub fn get(&self, path: &Path, ext: &str, pdftotext: Option<&Path>, cancel: &CancellationToken) -> Text {
        let m = path.metadata().ok()?;
        let key = (m.modified().ok(), m.len());
        if let Some(x) = self.0.lock().unwrap().0.get(path).filter(|x| (x.0, x.1) == key) {
            return x.2.clone();
        }
        let t = read(path, ext, pdftotext, cancel).ok().map(Arc::new);
        if cancel.is_cancelled() {
            return None;
        }
        let size = t.iter().flat_map(|v| v.iter()).map(|b| b.text.len() + 48).sum::<usize>() + 200;
        let mut c = self.0.lock().unwrap();
        if c.1 + size > Self::MAX {
            *c = Default::default();
        }
        c.1 += size;
        c.0.insert(path.into(), (key.0, key.1, t.clone()));
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_text_reads_like_typed() {
        let v = pdf_blocks("Договор\n\nсрок опла-\nты и\nﬁнал\n\n\u{c}\u{c}и\u{306}од\u{a0} web-\nServer\n\u{c}");
        let v: Vec<_> = v.iter().map(|b| (b.place, b.text.as_str())).collect();
        assert_eq!(v, [(Spot::Page(1), "Договор"), (Spot::Page(1), "срок оплаты и fiнал"), (Spot::Page(3), "йод web- Server")]);
    }
}
