//! Markdown → строки терминала.
use crate::preview::{clean, wrap};
use crate::theme::Palette;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

type Highlighter<'a> = dyn Fn(&str, &str) -> Vec<Line<'static>> + 'a;

struct R<'a> {
    out: Vec<Line<'static>>,
    cur: Vec<Span<'static>>,
    styles: Vec<Style>,
    lists: Vec<Option<u64>>,
    quote: usize,
    width: usize,
    pal: &'a Palette,
    indent: usize,
}

impl R<'_> {
    fn style(&self) -> Style {
        *self.styles.last().expect("the base style is always there")
    }
    fn push(&mut self, f: impl Fn(Style) -> Style) {
        self.styles.push(f(self.style()));
    }
    fn prefix(&self) -> Vec<Span<'static>> {
        vec![Span::styled("▌ ".repeat(self.quote), Style::new().fg(self.pal.muted))]
    }
    fn flush(&mut self) {
        if self.cur.is_empty() {
            return;
        }
        let l = Line::from(std::mem::take(&mut self.cur));
        let q = self.quote * 2;
        for l in wrap(l, self.width.saturating_sub(q).max(8), self.indent) {
            let mut s = if q > 0 { self.prefix() } else { vec![] };
            s.extend(l.spans);
            self.out.push(Line::from(s));
        }
    }
    fn gap(&mut self) {
        self.flush();
        if self.lists.is_empty() && self.out.last().is_some_and(|l| l.width() > 0) {
            self.out.push(Line::default());
        }
    }
}

pub fn render(src: &str, width: usize, pal: &Palette, highlight: impl Fn(&str, &str) -> Vec<Line<'static>>) -> Vec<Line<'static>> {
    let highlight: &Highlighter = &highlight;
    let mut r = R {
        out: vec![],
        cur: vec![],
        styles: vec![Style::new().fg(pal.fg)],
        lists: vec![],
        quote: 0,
        width,
        pal,
        indent: 0,
    };
    let mut code: Option<(String, String)> = None;
    let mut rows: Option<Vec<Vec<String>>> = None;
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for ev in Parser::new_ext(src, opts) {
        // ячейки таблиц собираются как простой текст
        if let Some(t) = rows.as_mut() {
            match &ev {
                Event::Start(Tag::TableHead | Tag::TableRow) => t.push(vec![]),
                Event::Start(Tag::TableCell) => t.last_mut().into_iter().for_each(|r| r.push(String::new())),
                Event::Text(s) | Event::Code(s) => {
                    if let Some(c) = t.last_mut().and_then(|r| r.last_mut()) {
                        c.push_str(&clean(s));
                    }
                }
                Event::End(TagEnd::Table) => {
                    let lines = table(t, true, width, pal);
                    rows = None;
                    r.out.extend(lines);
                    r.gap();
                }
                _ => {}
            }
            continue;
        }
        match ev {
            Event::Start(t) => match t {
                Tag::Heading { level, .. } => {
                    r.gap();
                    let c = match level {
                        HeadingLevel::H1 => pal.orange,
                        HeadingLevel::H2 => pal.yellow,
                        HeadingLevel::H3 => pal.green,
                        _ => pal.aqua,
                    };
                    r.push(|s| s.fg(c).add_modifier(Modifier::BOLD));
                    if level > HeadingLevel::H2 {
                        r.cur.push(Span::styled(format!("{} ", "#".repeat(level as usize)), Style::new().fg(pal.muted)));
                    }
                }
                Tag::BlockQuote(_) => {
                    r.gap();
                    r.quote += 1;
                    r.push(|s| s.fg(pal.muted).add_modifier(Modifier::ITALIC));
                }
                Tag::CodeBlock(k) => {
                    r.gap();
                    let lang = match k {
                        CodeBlockKind::Fenced(l) => l.split([' ', ',']).next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::List(n) => {
                    if r.lists.is_empty() {
                        r.gap();
                    }
                    r.flush();
                    r.lists.push(n);
                }
                Tag::Item => {
                    r.flush();
                    let depth = r.lists.len().saturating_sub(1);
                    let mark = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}. ", *n - 1)
                        }
                        _ => ["• ", "◦ ", "▪ "][depth % 3].into(),
                    };
                    r.indent = depth * 2 + mark.width();
                    r.cur.push(Span::styled(format!("{}{mark}", "  ".repeat(depth)), Style::new().fg(pal.orange)));
                }
                Tag::Table(_) => {
                    r.gap();
                    rows = Some(vec![]);
                }
                Tag::Emphasis => r.push(|s| s.add_modifier(Modifier::ITALIC)),
                Tag::Strong => r.push(|s| s.add_modifier(Modifier::BOLD)),
                Tag::Strikethrough => r.push(|s| s.add_modifier(Modifier::CROSSED_OUT)),
                Tag::Link { .. } => r.push(|s| s.fg(pal.blue).add_modifier(Modifier::UNDERLINED)),
                Tag::Image { .. } => {
                    r.cur.push(Span::styled("▣ ", Style::new().fg(pal.purple)));
                    r.push(|s| s.fg(pal.purple));
                }
                _ => {}
            },
            Event::End(t) => match t {
                TagEnd::Heading(l) => {
                    r.flush();
                    r.styles.pop();
                    if l == HeadingLevel::H1 {
                        r.out.push(Line::styled("━".repeat(width.min(60)), Style::new().fg(pal.border)));
                    } else {
                        r.gap();
                    }
                }
                TagEnd::Paragraph => r.gap(),
                TagEnd::BlockQuote(_) => {
                    r.flush();
                    // пустая строка перед концом цитаты уже добавлена абзацем
                    r.quote = r.quote.saturating_sub(1);
                    r.styles.pop();
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, text)) = code.take() {
                        for l in highlight(&text, &lang) {
                            let mut s = vec![Span::styled("│ ", Style::new().fg(pal.border))];
                            s.extend(l.spans);
                            r.out.push(Line::from(s));
                        }
                        r.gap();
                    }
                }
                TagEnd::List(_) => {
                    r.flush();
                    r.lists.pop();
                    r.indent = 0;
                    r.gap();
                }
                TagEnd::Item => r.flush(),
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image => {
                    r.styles.pop();
                }
                _ => {}
            },
            Event::Text(s) => match code.as_mut() {
                Some(c) => c.1.push_str(&s),
                None => {
                    let st = r.style();
                    r.cur.push(Span::styled(clean(&s), st));
                }
            },
            Event::Code(s) => r.cur.push(Span::styled(format!(" {} ", clean(&s)), Style::new().fg(pal.aqua).bg(pal.panel_alt))),
            Event::SoftBreak => r.cur.push(Span::raw(" ")),
            Event::HardBreak => r.flush(),
            Event::Rule => {
                r.gap();
                r.out.push(Line::styled("─".repeat(width), Style::new().fg(pal.border)));
                r.gap();
            }
            Event::TaskListMarker(x) => {
                let (m, c) = if x { ("[✓] ", pal.green) } else { ("[ ] ", pal.muted) };
                r.cur.push(Span::styled(m, Style::new().fg(c)));
            }
            Event::Html(s) | Event::InlineHtml(s) => r.cur.push(Span::styled(clean(&s), Style::new().fg(pal.muted))),
            _ => {}
        }
    }
    r.flush();
    r.out
}

/// Дополняет или обрезает строку ровно до `w` ячеек.
pub fn fit(s: &str, w: usize) -> String {
    let sw = s.width();
    if sw <= w {
        return format!("{s}{}", " ".repeat(w - sw));
    }
    let (mut out, mut n) = (String::new(), 0);
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if n + cw + 1 > w {
            break;
        }
        out.push(c);
        n += cw;
    }
    if w > 0 {
        out.push('…');
        n += 1;
    }
    out + &" ".repeat(w.saturating_sub(n))
}

pub fn table(rows: &[Vec<String>], header: bool, width: usize, pal: &Palette) -> Vec<Line<'static>> {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    if n == 0 {
        return vec![];
    }
    let mut w: Vec<usize> =
        (0..n).map(|i| rows.iter().filter_map(|r| r.get(i)).map(|c| c.width()).max().unwrap_or(0).max(1)).collect();
    // не влезает — ужимаем самый широкий столбец, пока есть что ужимать
    while w.iter().sum::<usize>() + 3 * n + 1 > width {
        match w.iter_mut().max() {
            Some(m) if *m > 4 => *m -= 1,
            _ => break,
        }
    }
    let b = Style::new().fg(pal.border);
    let rule = |l: &str, m: &str, r: &str| {
        let mid: Vec<String> = w.iter().map(|x| "─".repeat(x + 2)).collect();
        Line::styled(format!("{l}{}{r}", mid.join(m)), b)
    };
    let mut out = vec![rule("┌", "┬", "┐")];
    for (i, r) in rows.iter().enumerate() {
        let mut s = vec![Span::styled("│", b)];
        for (j, x) in w.iter().enumerate() {
            let st = if header && i == 0 {
                Style::new().fg(pal.yellow).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(pal.fg)
            };
            s.push(Span::styled(format!(" {} ", fit(r.get(j).map_or("", |c| c), *x)), st));
            s.push(Span::styled("│", b));
        }
        out.push(Line::from(s));
        if header && i == 0 {
            out.push(rule("├", "┼", "┤"));
        }
    }
    out.push(rule("└", "┴", "┘"));
    out
}
