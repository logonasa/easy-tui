//! Разбор ввода терминала с перетаскиванием файлов (OSC 72).
//!
//! crossterm не знает OSC и превратил бы такие сообщения в нажатия клавиш. Поэтому в терминалах,
//! объявивших поддержку протокола, ввод читается здесь; в остальных по-прежнему работает crossterm.
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// Сообщение OSC 72: ключи метаданных и содержимое.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Packet {
    pub kind: char,
    pub keys: Vec<(char, i64)>,
    pub data: Vec<u8>,
}

impl Packet {
    pub fn parse(b: &[u8]) -> Option<Packet> {
        let at = b.iter().position(|c| *c == b';').unwrap_or(b.len());
        let mut p = Packet { kind: 'a', keys: vec![], data: b.get(at + 1..).unwrap_or_default().to_vec() };
        for kv in std::str::from_utf8(&b[..at]).ok()?.split(':') {
            let Some((k, v)) = kv.split_once('=') else { continue };
            match (k, v.parse()) {
                ("t", _) => p.kind = v.chars().next()?,
                (_, Ok(n)) if k.len() == 1 => p.keys.push((k.chars().next()?, n)),
                _ => {}
            }
        }
        Some(p)
    }
    pub fn get(&self, k: char) -> Option<i64> {
        self.keys.iter().find(|x| x.0 == k).map(|x| x.1)
    }
    pub fn num(&self, k: char) -> i64 {
        self.get(k).unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Event(Event),
    Dnd(Packet),
}

fn key(code: KeyCode, m: KeyModifiers) -> Input {
    Input::Event(Event::Key(KeyEvent::new(code, m)))
}

fn mods(n: u32) -> KeyModifiers {
    let n = n.saturating_sub(1);
    let mut m = KeyModifiers::NONE;
    for (bit, x) in [(1, KeyModifiers::SHIFT), (2, KeyModifiers::ALT), (4, KeyModifiers::CONTROL), (8, KeyModifiers::SUPER)] {
        if n & bit != 0 {
            m |= x;
        }
    }
    m
}

/// Конец строки управления: (длина содержимого, длина вместе с завершителем).
fn string_end(b: &[u8]) -> Option<(usize, usize)> {
    (0..b.len()).find_map(|i| match b[i] {
        7 => Some((i, i + 1)),
        0x1b if b.get(i + 1) == Some(&b'\\') => Some((i, i + 2)),
        _ => None,
    })
}

/// Забирает из буфера всё, что пришло целиком. `idle` — новых байтов нет, и одиночный ESC это клавиша.
pub fn drain(buf: &mut Vec<u8>, idle: bool) -> Vec<Input> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        match one(&buf[at..], idle) {
            Some((n, i)) => {
                at += n;
                out.extend(i);
            }
            None => break,
        }
    }
    buf.drain(..at);
    out
}

/// `None` — последовательность ещё не дошла целиком.
fn one(b: &[u8], idle: bool) -> Option<(usize, Option<Input>)> {
    let none = KeyModifiers::NONE;
    if b[0] != 0x1b {
        return plain(b).map(|(n, k)| (n, k.map(|(c, m)| key(c, m))));
    }
    match b.get(1) {
        None => idle.then(|| (1, Some(key(KeyCode::Esc, none)))),
        Some(b']') => {
            let (n, all) = string_end(&b[2..])?;
            let p = b[2..2 + n].strip_prefix(b"72;").and_then(Packet::parse);
            Some((2 + all, p.map(Input::Dnd)))
        }
        Some(b'_' | b'P' | b'^') => string_end(&b[2..]).map(|(_, all)| (2 + all, None)),
        Some(b'O') => {
            let c = *b.get(2)?;
            Some((3, letter(c).map(|c| key(c, none))))
        }
        Some(b'[') => csi(b),
        Some(0x1b) => Some((1, Some(key(KeyCode::Esc, none)))),
        Some(_) => plain(&b[1..]).map(|(n, k)| (n + 1, k.map(|(c, m)| key(c, m | KeyModifiers::ALT)))),
    }
}

fn plain(b: &[u8]) -> Option<(usize, Option<(KeyCode, KeyModifiers)>)> {
    let (none, ctrl) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
    let k = match b[0] {
        b'\r' | b'\n' => (KeyCode::Enter, none),
        b'\t' => (KeyCode::Tab, none),
        0x7f | 8 => (KeyCode::Backspace, none),
        0 => (KeyCode::Char(' '), ctrl),
        c @ 1..=26 => (KeyCode::Char((c + b'a' - 1) as char), ctrl),
        c @ 28..=31 => (KeyCode::Char((c - 28 + b'4') as char), ctrl),
        c => {
            let n = match c {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return Some((1, None)),
            };
            let s = b.get(..n)?;
            let c = std::str::from_utf8(s).ok().and_then(|s| s.chars().next());
            return Some((if c.is_some() { n } else { 1 }, c.map(|c| (KeyCode::Char(c), none))));
        }
    };
    Some((1, Some(k)))
}

fn letter(c: u8) -> Option<KeyCode> {
    Some(match c {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'P'..=b'S' => KeyCode::F(c - b'P' + 1),
        _ => return None,
    })
}

fn csi(b: &[u8]) -> Option<(usize, Option<Input>)> {
    let end = 2 + b[2..].iter().position(|c| (0x40..=0x7e).contains(c))?;
    let (body, fin, len) = (std::str::from_utf8(&b[2..end]).unwrap_or(""), b[end], end + 1);
    if let Some(m) = body.strip_prefix('<') {
        return Some((len, mouse(m, fin == b'm')));
    }
    if body.starts_with(['?', '>', '=']) {
        return Some((len, None)); // ответ терминала на запрос
    }
    if (body, fin) == ("200", b'~') {
        let stop = b"\x1b[201~";
        let n = b[len..].windows(stop.len()).position(|w| w == stop)?;
        let s = String::from_utf8_lossy(&b[len..len + n]).into_owned();
        return Some((len + n + stop.len(), Some(Input::Event(Event::Paste(s)))));
    }
    let mut parts = body.split(';').map(|p| p.split(':').map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>());
    let first = parts.next().and_then(|v| v.first().copied()).unwrap_or(0);
    let second = parts.next().unwrap_or_default();
    let m = mods(second.first().copied().unwrap_or(1));
    let code = match fin {
        b'Z' => return Some((len, Some(key(KeyCode::BackTab, m | KeyModifiers::SHIFT)))),
        b'I' => return Some((len, Some(Input::Event(Event::FocusGained)))),
        b'O' => return Some((len, Some(Input::Event(Event::FocusLost)))),
        b'~' => match first {
            1 | 7 => Some(KeyCode::Home),
            2 => Some(KeyCode::Insert),
            3 => Some(KeyCode::Delete),
            4 | 8 => Some(KeyCode::End),
            5 => Some(KeyCode::PageUp),
            6 => Some(KeyCode::PageDown),
            11..=15 => Some(KeyCode::F(first as u8 - 10)),
            17..=21 => Some(KeyCode::F(first as u8 - 11)),
            23..=26 => Some(KeyCode::F(first as u8 - 12)),
            _ => None,
        },
        b'u' => match first {
            27 => Some(KeyCode::Esc),
            13 | 57414 => Some(KeyCode::Enter),
            9 if m.contains(KeyModifiers::SHIFT) => Some(KeyCode::BackTab),
            9 => Some(KeyCode::Tab),
            127 | 8 => Some(KeyCode::Backspace),
            57399..=57408 => char::from_digit(first - 57399, 10).map(KeyCode::Char),
            57409..=57413 => Some(KeyCode::Char(['.', '/', '*', '-', '+'][first as usize - 57409])),
            57415 => Some(KeyCode::Char('=')),
            57417 => Some(KeyCode::Left),
            57418 => Some(KeyCode::Right),
            57419 => Some(KeyCode::Up),
            57420 => Some(KeyCode::Down),
            57421 => Some(KeyCode::PageUp),
            57422 => Some(KeyCode::PageDown),
            57423 => Some(KeyCode::Home),
            57424 => Some(KeyCode::End),
            57425 => Some(KeyCode::Insert),
            57426 => Some(KeyCode::Delete),
            57344..=63743 => None, // прочие служебные клавиши
            c => char::from_u32(c).filter(|c| !c.is_control()).map(KeyCode::Char),
        },
        c => letter(c),
    };
    let kind = match second.get(1) {
        Some(2) => KeyEventKind::Repeat,
        Some(3) => KeyEventKind::Release,
        _ => KeyEventKind::Press,
    };
    Some((len, code.map(|c| Input::Event(Event::Key(KeyEvent::new_with_kind(c, m, kind))))))
}

fn mouse(s: &str, up: bool) -> Option<Input> {
    let v: Vec<u16> = s.split(';').map(|x| x.parse().unwrap_or(0)).collect();
    let [cb, x, y] = v[..] else { return None };
    let btn = [MouseButton::Left, MouseButton::Middle, MouseButton::Right].get(cb as usize & 3).copied();
    let kind = match (cb & 64 != 0, cb & 32 != 0) {
        (true, _) => [MouseEventKind::ScrollUp, MouseEventKind::ScrollDown, MouseEventKind::ScrollLeft, MouseEventKind::ScrollRight]
            [cb as usize & 3],
        (_, true) => btn.map_or(MouseEventKind::Moved, MouseEventKind::Drag),
        _ if up => MouseEventKind::Up(btn?),
        _ => MouseEventKind::Down(btn?),
    };
    let mut m = KeyModifiers::NONE;
    for (bit, x) in [(4, KeyModifiers::SHIFT), (8, KeyModifiers::ALT), (16, KeyModifiers::CONTROL)] {
        if cb & bit != 0 {
            m |= x;
        }
    }
    let e = MouseEvent { kind, column: x.saturating_sub(1), row: y.saturating_sub(1), modifiers: m };
    Some(Input::Event(Event::Mouse(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(s: &str) -> Vec<Input> {
        let mut b = s.as_bytes().to_vec();
        let v = drain(&mut b, false);
        assert!(b.is_empty(), "остаток {b:?}");
        v
    }
    fn k(c: KeyCode, m: KeyModifiers) -> Input {
        key(c, m)
    }

    #[test]
    fn keys() {
        let (n, c, s) = (KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::SHIFT);
        assert_eq!(
            all("jЖ\x03\x1b[27u\x1b[99;5u\x1b[1;2B\x1b[1;5A\x1b[A\x1bOH\x1b[15~\x1b[Z\x1b[93;5u\x1bx"),
            [
                k(KeyCode::Char('j'), n),
                k(KeyCode::Char('Ж'), n),
                k(KeyCode::Char('c'), c),
                k(KeyCode::Esc, n),
                k(KeyCode::Char('c'), c),
                k(KeyCode::Down, s),
                k(KeyCode::Up, c),
                k(KeyCode::Up, n),
                k(KeyCode::Home, n),
                k(KeyCode::F(5), n),
                k(KeyCode::BackTab, s),
                k(KeyCode::Char(']'), c),
                k(KeyCode::Char('x'), KeyModifiers::ALT),
            ]
        );
        assert_eq!(all("\x1b[200~a\nб\x1b[201~"), [Input::Event(Event::Paste("a\nб".into()))]);
    }

    #[test]
    fn mouse_events() {
        let m = |kind, column, row| Input::Event(Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }));
        assert_eq!(
            all("\x1b[<0;43;21M\x1b[<32;50;22M\x1b[<0;50;22m\x1b[<65;1;1M\x1b[<35;2;2M"),
            [
                m(MouseEventKind::Down(MouseButton::Left), 42, 20),
                m(MouseEventKind::Drag(MouseButton::Left), 49, 21),
                m(MouseEventKind::Up(MouseButton::Left), 49, 21),
                m(MouseEventKind::ScrollDown, 0, 0),
                m(MouseEventKind::Moved, 1, 1),
            ]
        );
    }

    /// Сообщения записаны из настоящего kitty 0.51.
    #[test]
    fn dnd_packets_split_anywhere() {
        let s = "\x1b]72;t=m:x=42:y=19:X=-2:Y=0:o=1:m=0;text/uri-list \x1b\\q\x1b]72;t=m:x=-1:y=-1\x1b\\\x1b]72;t=E:m=0;OK\x1b\\";
        let want = all(s);
        assert_eq!(want.len(), 4);
        let Input::Dnd(p) = &want[0] else { panic!() };
        assert_eq!((p.kind, p.num('x'), p.num('X'), p.data.as_slice()), ('m', 42, -2, &b"text/uri-list "[..]));
        let Input::Dnd(p) = &want[2] else { panic!() };
        assert_eq!(p.num('x'), -1);
        // каким бы кускам ни пришли байты, результат один и лишних клавиш нет
        for cut in 1..s.len() {
            let mut b = s.as_bytes()[..cut].to_vec();
            let mut got = drain(&mut b, false);
            b.extend(&s.as_bytes()[cut..]);
            got.extend(drain(&mut b, false));
            assert_eq!(got, want, "разрез {cut}");
        }
    }

    #[test]
    fn garbage_does_not_panic() {
        for s in ["\x1b[<1M", "\x1b[;;;u", "\x1b[999999999999u", "\x1b]72;\x07", "\x1b]72;t=;\x07", "\x1b_Gi=1;OK\x1b\\"] {
            all(s);
        }
        let mut b = vec![0xff, 0xc3, b'a', 0x1b];
        drain(&mut b, false);
        assert_eq!(drain(&mut b, true).last(), Some(&k(KeyCode::Esc, KeyModifiers::NONE)));
    }
}
