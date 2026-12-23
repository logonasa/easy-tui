//! Однострочный редактор для диалогов.
use easy_tui_core::keymap::{Code, Key};

#[derive(Default, Clone)]
pub struct Edit {
    pub text: Vec<char>,
    pub cursor: usize,
    /// Выделенный фрагмент: первый ввод его заменит.
    pub sel: Option<(usize, usize)>,
}

impl Edit {
    pub fn new(s: &str) -> Edit {
        let text: Vec<char> = s.chars().collect();
        Edit { cursor: text.len(), text, sel: None }
    }
    /// Курсор после первых `n` символов, они же выделены.
    pub fn selected(s: &str, n: usize) -> Edit {
        let mut e = Edit::new(s);
        e.cursor = n;
        e.sel = (n > 0).then_some((0, n));
        e
    }
    pub fn get(&self) -> String {
        self.text.iter().collect()
    }
    fn cut_sel(&mut self) -> bool {
        match self.sel.take() {
            Some((a, b)) => {
                self.text.drain(a..b);
                self.cursor = a;
                true
            }
            None => false,
        }
    }
    pub fn insert(&mut self, s: &str) {
        self.cut_sel();
        for c in s.chars().filter(|c| !c.is_control()) {
            self.text.insert(self.cursor, c);
            self.cursor += 1;
        }
    }
    /// `true`, если текст изменился. Принимает сырую клавишу, без приведения раскладки.
    pub fn key(&mut self, k: Key) -> bool {
        let before = self.text.len();
        match k.code {
            Code::Char(c) if !k.ctrl && !k.alt => {
                self.insert(c.encode_utf8(&mut [0; 4]));
                return true;
            }
            Code::Char(c) if k.ctrl => {
                let c = Key { code: Code::Char(c), ..k }.normalized().code;
                self.sel = None;
                match c {
                    Code::Char('a') => self.cursor = 0,
                    Code::Char('e') => self.cursor = self.text.len(),
                    Code::Char('u') => {
                        self.text.drain(..self.cursor);
                        self.cursor = 0;
                    }
                    Code::Char('k') => self.text.truncate(self.cursor),
                    Code::Char('w') => {
                        let end = self.cursor;
                        while self.cursor > 0 && self.text[self.cursor - 1] == ' ' {
                            self.cursor -= 1;
                        }
                        while self.cursor > 0 && ![' ', '/'].contains(&self.text[self.cursor - 1]) {
                            self.cursor -= 1;
                        }
                        self.text.drain(self.cursor..end);
                    }
                    _ => {}
                }
            }
            Code::Backspace => {
                if self.cut_sel() {
                    return true;
                }
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.text.remove(self.cursor);
                }
            }
            Code::Delete => {
                if self.cut_sel() {
                    return true;
                }
                if self.cursor < self.text.len() {
                    self.text.remove(self.cursor);
                }
            }
            Code::Left | Code::Right | Code::Home | Code::End => {
                self.sel = None;
                self.cursor = match k.code {
                    Code::Left => self.cursor.saturating_sub(1),
                    Code::Right => (self.cursor + 1).min(self.text.len()),
                    Code::Home => 0,
                    _ => self.text.len(),
                };
            }
            _ => {}
        }
        before != self.text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_keeps_extension() {
        let mut e = Edit::selected("отчёт.tar.gz", 5);
        for c in "новый".chars() {
            e.key(Key::new(Code::Char(c)));
        }
        assert_eq!(e.get(), "новый.tar.gz");
        e.key(Key { ctrl: true, ..Key::new(Code::Char('ц')) }); // Ctrl+W в русской раскладке
        assert_eq!(e.get(), ".tar.gz");
    }
}
