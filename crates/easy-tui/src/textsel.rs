//! Выделение текста мышью во встроенном терминале и превью, отправка в буфер обмена.
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use vt100::{Callbacks, Parser};

/// Строка от начала истории прокрутки и столбец: так выделение не съезжает при прокрутке и новом выводе.
pub type Point = (usize, u16);

#[derive(Default)]
pub struct TextSel {
    pub range: Option<(Point, Point)>,
    /// Что было скопировано: если на экране уже другое, выделение снимается.
    pub text: String,
    /// Где нажали; `None` — кнопка отпущена.
    pub from: Option<Point>,
    last: Option<(Instant, Point, u8)>,
}

/// Текст, который можно выделять: история терминала или превью.
pub trait Grid {
    /// Текст между точками включительно; первая не позже второй.
    fn text(&mut self, range: (Point, Point)) -> String;
    fn word(&mut self, at: Point) -> (Point, Point);
    fn line(&mut self, at: Point) -> (Point, Point);
}

impl<C: Callbacks> Grid for Parser<C> {
    fn text(&mut self, range: (Point, Point)) -> String {
        text(self, range)
    }
    fn word(&mut self, at: Point) -> (Point, Point) {
        word(self, at)
    }
    fn line(&mut self, at: Point) -> (Point, Point) {
        ((at.0, 0), (at.0, self.screen().size().1.get().saturating_sub(1)))
    }
}

/// Выполняет `f` с длиной истории и возвращает прокрутку на место.
fn scan<C: Callbacks, T>(p: &mut Parser<C>, f: impl FnOnce(&mut Parser<C>, usize) -> T) -> T {
    let now = p.screen().scrollback();
    p.screen_mut().set_scrollback(usize::MAX);
    let len = p.screen().scrollback();
    let r = f(p, len);
    p.screen_mut().set_scrollback(now);
    r
}

/// Номер верхней видимой строки.
pub fn top<C: Callbacks>(p: &mut Parser<C>) -> usize {
    let now = p.screen().scrollback();
    scan(p, |_, len| len - now)
}

/// Ставит строку `n` на экран и возвращает её номер на нём.
fn show<C: Callbacks>(p: &mut Parser<C>, len: usize, n: usize) -> Option<u16> {
    p.screen_mut().set_scrollback(len.saturating_sub(n));
    let y = n.saturating_sub(len);
    (y < p.screen().size().0.get() as usize).then_some(y as u16)
}

pub fn ordered((a, b): (Point, Point)) -> (Point, Point) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Текст между точками включительно. Строки, разорванные только шириной окна, склеиваются.
pub fn text<C: Callbacks>(p: &mut Parser<C>, range: (Point, Point)) -> String {
    let (a, b) = ordered(range);
    scan(p, |p, len| {
        let mut out = String::new();
        for n in a.0..=b.0 {
            let Some(y) = show(p, len, n) else { break };
            let s = p.screen();
            let width = s.size().1.get();
            let mut from = if n == a.0 { a.1 } else { 0 };
            let to = if n == b.0 { b.1.saturating_add(1).min(width) } else { width };
            // правая половина широкого символа берётся вместе с левой
            if from > 0 && s.cell(y, from).is_some_and(|c| c.is_wide_continuation()) {
                from -= 1;
            }
            let mut line = String::new();
            for c in (from..to).filter_map(|x| s.cell(y, x)).filter(|c| !c.is_wide_continuation()) {
                line.push_str(if c.has_contents() { c.contents() } else { " " });
            }
            let glued = s.row_wrapped(y) && n < b.0;
            out.push_str(if glued { &line } else { line.trim_end() });
            if !glued && n < b.0 {
                out.push('\n');
            }
        }
        out
    })
}

/// Крайние столбцы слова в столбце `x`; путь и адрес считаются одним словом.
pub fn word_at(x: u16, char_at: impl Fn(u16) -> Option<char>) -> (u16, u16) {
    let part = |x: u16| char_at(x).is_some_and(|c| c.is_alphanumeric() || "_-./~:@%+=?&#,$*".contains(c));
    if !part(x) {
        return (x, x);
    }
    let (mut l, mut r) = (x, x);
    while l > 0 && part(l - 1) {
        l -= 1;
    }
    while part(r + 1) {
        r += 1;
    }
    // точка или запятая в конце предложения — не часть слова
    while r > l && matches!(char_at(r), Some('.' | ',' | ':')) {
        r -= 1;
    }
    (l, r)
}

fn word<C: Callbacks>(p: &mut Parser<C>, at: Point) -> (Point, Point) {
    scan(p, |p, len| {
        let Some(y) = show(p, len, at.0) else { return (at, at) };
        let s = p.screen();
        let (l, r) = word_at(at.1, |x| {
            let c = s.cell(y, x)?;
            // у правой половины широкого символа своего содержимого нет
            let c = if c.is_wide_continuation() { s.cell(y, x.checked_sub(1)?)? } else { c };
            c.contents().chars().next()
        });
        ((at.0, l), (at.0, r))
    })
}

impl TextSel {
    /// Нажатие. Второе и третье подряд сразу выделяют слово и строку.
    pub fn press(&mut self, p: &mut impl Grid, at: Point) {
        let n = match self.last {
            Some((t, q, n)) if q == at && t.elapsed() < Duration::from_millis(400) => n % 3 + 1,
            _ => 1,
        };
        self.last = Some((Instant::now(), at, n));
        self.from = Some(at);
        self.range = match n {
            1 => None,
            2 => Some(p.word(at)),
            _ => Some(p.line(at)),
        };
    }

    pub fn drag(&mut self, to: Point) {
        if let Some(a) = self.from.filter(|a| *a != to || self.range.is_some()) {
            // дрогнувшая рука не должна сбросить выделенное слово
            if a != to {
                self.range = Some((a, to));
                self.last = None;
            }
        }
    }

    /// Кнопка отпущена: что скопировать.
    pub fn release(&mut self, p: &mut impl Grid) -> Option<String> {
        self.from.take()?;
        self.text = p.text(ordered(self.range?));
        if self.text.trim().is_empty() {
            self.range = None;
            return None;
        }
        Some(self.text.clone())
    }

    /// Снимает выделение, если под ним уже другой текст.
    pub fn check(&mut self, p: &mut impl Grid) {
        if let (Some(r), None) = (self.range, self.from) {
            if p.text(ordered(r)) != self.text {
                self.range = None;
            }
        }
    }
}

/// Системный буфер обмена. На этом компьютере — его же средствами: не всякий терминал понимает OSC 52.
/// По SSH и когда средств нет, возвращает последовательность для терминала.
pub fn to_clipboard(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if !env("SSH_CONNECTION") && !env("SSH_TTY") {
        let tools: &[&[&str]] = if cfg!(target_os = "macos") {
            &[&["pbcopy"]]
        } else if cfg!(windows) {
            &[&["clip.exe"]]
        } else if env("WAYLAND_DISPLAY") {
            &[&["wl-copy"]]
        } else if env("DISPLAY") {
            &[&["xclip", "-selection", "clipboard"], &["xsel", "-ib"]]
        } else {
            &[]
        };
        if tools.iter().any(|t| feed(t, s)) {
            return None;
        }
    }
    let b = base64::engine::general_purpose::STANDARD.encode(s);
    Some(format!("\x1b]52;c;{b}\x07").into_bytes())
}

fn feed(t: &[&str], s: &str) -> bool {
    let Some(bin) = easy_tui_core::proc::which(t[0]) else { return false };
    let mut c = Command::new(bin);
    c.args(&t[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    if cfg!(target_os = "macos") {
        c.env("LC_CTYPE", "UTF-8"); // иначе pbcopy портит кириллицу
    }
    let Ok(mut p) = c.spawn() else { return false };
    // clip.exe понимает Юникод только в UTF-16 с меткой
    let b = if cfg!(windows) {
        std::iter::once(0xfeff).chain(s.encode_utf16()).flat_map(u16::to_le_bytes).collect()
    } else {
        s.as_bytes().to_vec()
    };
    let sent = p.stdin.take().is_some_and(|mut i| i.write_all(&b).is_ok());
    sent && p.wait().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(rows: u16, cols: u16, s: &str) -> Parser {
        let mut p = Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 100);
        p.process(s.as_bytes());
        p
    }

    #[test]
    fn picks_text() {
        let mut p = screen(4, 20, "один два  \r\nthree\r\n日本 x");
        assert_eq!(text(&mut p, ((0, 5), (1, 2))), "два\nthr");
        assert_eq!(text(&mut p, ((1, 2), (0, 5))), "два\nthr", "снизу вверх то же самое");
        assert_eq!(text(&mut p, ((2, 1), (2, 5))), "日本 x");
    }

    #[test]
    fn glues_wrapped_lines() {
        let mut p = screen(4, 10, "0123456789abcdef\r\nnext");
        assert_eq!(text(&mut p, ((0, 0), (2, 9))), "0123456789abcdef\nnext");
    }

    #[test]
    fn survives_scrolling() {
        let lines: String = (0..20).map(|i| format!("line{i}\r\n")).collect();
        let mut p = screen(5, 20, &lines);
        assert_eq!(top(&mut p), 16);
        p.screen_mut().set_scrollback(10);
        assert_eq!(top(&mut p), 6);
        let r = ((2, 0), (18, 19));
        let t = text(&mut p, r);
        assert!(t.starts_with("line2\n") && t.ends_with("line18"), "{t}");
        assert_eq!(t.lines().count(), 17);
        assert_eq!(p.screen().scrollback(), 10, "прокрутка на месте");
        p.process(b"more\r\nmore\r\n");
        assert_eq!(text(&mut p, r), t, "новый вывод выделение не сдвигает");
    }

    #[test]
    fn clicks() {
        let mut p = screen(3, 40, "see /usr/lib/a-b.so, ok");
        let mut s = TextSel::default();
        s.press(&mut p, (0, 8));
        assert_eq!(s.release(&mut p), None, "один щелчок ничего не копирует");
        s.press(&mut p, (0, 8));
        assert_eq!(s.release(&mut p).as_deref(), Some("/usr/lib/a-b.so"));
        s.press(&mut p, (0, 8));
        assert_eq!(s.release(&mut p).as_deref(), Some("see /usr/lib/a-b.so, ok"));
        s.check(&mut p);
        assert!(s.range.is_some());
        p.process(b"\x1b[2J");
        s.check(&mut p);
        assert!(s.range.is_none(), "текст стёрли");
    }
}
