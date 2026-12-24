//! Вставка из буфера в Windows.
//!
//! `Ctrl+V` там перехватывает терминал и «печатает» содержимое буфера, а crossterm отдаёт его
//! отдельными нажатиями, неотличимыми от команд. Человек так быстро не печатает, поэтому
//! пачка символов подряд превращается обратно во вставку.
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::time::Duration;

/// Между символами вставки пауз почти нет; между нажатиями человека — десятки миллисекунд.
const FIRST: Duration = Duration::from_millis(5);
const REST: Duration = Duration::from_millis(60);

fn symbol(e: &Event) -> Option<char> {
    let Event::Key(k) = e else { return None };
    // AltGr приходит как Ctrl+Alt
    if k.modifiers.contains(KeyModifiers::CONTROL) != k.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    match k.code {
        KeyCode::Char(c) => Some(c),
        KeyCode::Enter => Some('\n'),
        KeyCode::Tab => Some('\t'),
        KeyCode::Esc => Some('\x1b'),
        _ => None,
    }
}

/// `next` ждёт следующее событие не дольше указанного времени.
pub fn collect(first: Event, mut next: impl FnMut(Duration) -> Option<Event>) -> Vec<Event> {
    let released = |e: &Event| matches!(e, Event::Key(k) if k.kind == KeyEventKind::Release);
    if released(&first) {
        return vec![];
    }
    let Some(c) = symbol(&first) else { return vec![first] };
    let (mut text, mut keys, mut tail) = (String::from(c), vec![first], None);
    while let Some(e) = next(if keys.len() < 3 { FIRST } else { REST }) {
        if released(&e) {
            continue;
        }
        match symbol(&e) {
            Some(c) => {
                text.push(c);
                keys.push(e);
            }
            None => {
                tail = Some(e);
                break;
            }
        }
    }
    // одинаковые символы — это удерживаемая клавиша, накопившаяся за время задержки
    let held = text.chars().all(|x| x == c);
    if keys.len() >= 3 && !held {
        let s = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
        keys = vec![Event::Paste(s)];
    }
    keys.extend(tail);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(c: char) -> Event {
        Event::Key(KeyEvent::new(if c == '\n' { KeyCode::Enter } else if c == '\x1b' { KeyCode::Esc } else { KeyCode::Char(c) }, KeyModifiers::NONE))
    }
    fn up(c: char) -> Event {
        Event::Key(KeyEvent::new_with_kind(KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Release))
    }
    /// События и паузы перед ними в миллисекундах.
    fn run(v: Vec<(u64, Event)>) -> Vec<Event> {
        let mut it = v.into_iter().peekable();
        let first = it.next().unwrap().1;
        collect(first, |d| it.next_if(|x| Duration::from_millis(x.0) <= d).map(|x| x.1))
    }

    #[test]
    fn paste_is_not_typed() {
        for s in ["C:\\Users\\я\\doc.txt", "D\ny\n", "\x1b[200~rm\n\x1b[201~"] {
            let v = s.chars().flat_map(|c| [(0, key(c)), (0, up(c))]).collect();
            assert_eq!(run(v), [Event::Paste(s.replace("\x1b[200~", "").replace("\x1b[201~", ""))]);
        }
        let down = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(run(vec![(0, key('a')), (0, key('b')), (0, key('c')), (1, down.clone())]), [Event::Paste("abc".into()), down]);
    }

    #[test]
    fn typing_stays_keys() {
        assert_eq!(run(vec![(0, key('g')), (0, up('g')), (30, key('g'))]), [key('g')]);
        assert_eq!(run(vec![(0, key('j')), (0, key('j')), (0, key('j')), (0, key('j'))]).len(), 4);
        assert_eq!(run(vec![(0, up('v'))]), []);
        let ctrl = Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(run(vec![(0, ctrl.clone()), (0, key('x'))]), [ctrl]);
    }
}
