//! `F1` со списком команд, свои команды из `keymap.toml` и правка этого файла.
use crate::app::{App, Focus, Modal, RunnerView, Suspend};
use crate::edit::Edit;
use crate::opener;
use crate::runner::Runner;
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::config::{self, RunMode};
use easy_tui_core::keymap::{Bind, Code, Key, Row};
use easy_tui_core::{arcfs, proc, tr, trashcan, trf};
use ratatui::layout::{Position, Rect};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct Help {
    pub filter: Edit,
    pub rows: Vec<Row>,
    /// Строки окна: номер команды, `None` — заголовок раздела или пустая строка перед ним.
    pub lines: Vec<Option<usize>>,
    /// Выбранная строка окна.
    pub sel: usize,
    pub top: usize,
    pub body: Rect,
}

impl Help {
    fn list(&mut self, map: &easy_tui_core::keymap::Keymap) {
        let q = self.filter.get();
        self.rows = map.rows(&q);
        self.lines.clear();
        let mut cat = "";
        for (i, r) in self.rows.iter().enumerate() {
            // найденное идёт по порядку совпадения, без разделов
            if q.trim().is_empty() && r.category != cat {
                if !cat.is_empty() {
                    self.lines.push(None);
                }
                self.lines.push(None);
                cat = r.category;
            }
            self.lines.push(Some(i));
        }
        self.top = 0;
        self.sel = self.lines.iter().position(Option::is_some).unwrap_or(0);
    }

    fn by(&mut self, d: isize) {
        let to = self.sel.saturating_add_signed(d).min(self.lines.len().saturating_sub(1));
        // заголовки не выбираются
        let near = if d > 0 {
            (to..self.lines.len()).chain((self.sel..to).rev()).find(|i| self.lines[*i].is_some())
        } else {
            (0..=to).rev().chain(to..self.sel).find(|i| self.lines.get(*i).is_some_and(Option::is_some))
        };
        self.sel = near.unwrap_or(self.sel);
    }

    /// Держит выбранную строку в окне.
    pub fn scroll(&mut self, h: usize) {
        let head = if self.lines.iter().position(Option::is_some) == Some(self.sel) { 0 } else { self.sel };
        self.top = self.top.min(head).max((self.sel + 1).saturating_sub(h)).min(self.lines.len().saturating_sub(h));
    }

    fn bind(&self) -> Option<Bind> {
        self.lines.get(self.sel).copied().flatten().map(|i| self.rows[i].bind)
    }
}

/// Оболочка для своей команды: в Unix всегда `sh`, чтобы имена файлов экранировались одинаково.
fn shell(line: &str) -> Vec<String> {
    if cfg!(windows) {
        let ps = proc::first("", &["pwsh", "powershell"]).map_or("powershell.exe".into(), |p| p.display().to_string());
        return [&ps, "-NoLogo", "-NoProfile", "-Command", line].map(String::from).to_vec();
    }
    ["/bin/sh", "-c", line].map(String::from).to_vec()
}

fn quote(s: &str) -> String {
    if cfg!(windows) {
        // PowerShell считает кавычками и типографские
        let q = s.chars().flat_map(|c| std::iter::repeat_n(c, if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') { 2 } else { 1 })).collect::<String>();
        return format!("'{q}'");
    }
    crate::runner::quote(s)
}

/// Подставляет файлы вместо `{}`. Кавычки вокруг `{}` лишние: имена уже в своих.
fn fill(line: &str, files: &[PathBuf]) -> Option<String> {
    let v: Option<Vec<String>> = files.iter().map(|p| p.to_str().map(quote)).collect();
    let v = v?.join(" ");
    Some(line.replace("\"{}\"", "{}").replace("'{}'", "{}").replace("{}", &v))
}

impl App {
    pub fn open_help(&mut self) {
        let mut h = Help { filter: Edit::default(), rows: vec![], lines: vec![], sel: 0, top: 0, body: Rect::default() };
        h.list(&self.set.keymap);
        self.modal = Some(Modal::Help(Box::new(h)));
    }

    pub fn help_changed(&mut self) {
        if let Some(Modal::Help(h)) = &mut self.modal {
            h.list(&self.set.keymap);
        }
    }

    /// `false` — окно закрыть.
    pub fn help_key(&mut self, h: &mut Help, raw: Key, k: Key) -> bool {
        let page = (h.body.height as isize - 1).max(1);
        match k.code {
            Code::Up => h.by(-1),
            Code::Down => h.by(1),
            Code::PageUp => h.by(-page),
            Code::PageDown => h.by(page),
            Code::F(1) => return false,
            Code::Enter => {
                if let Some(b) = h.bind() {
                    self.run_from_help(b);
                    return false;
                }
            }
            _ => {
                let was = h.filter.get();
                h.filter.key(raw);
                if h.filter.get() != was {
                    h.list(&self.set.keymap);
                }
            }
        }
        true
    }

    pub fn help_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Help(h)) = &mut self.modal else { return };
        match k {
            MouseEventKind::ScrollUp => h.by(-3),
            MouseEventKind::ScrollDown => h.by(3),
            MouseEventKind::Down(MouseButton::Left) if h.body.contains(at) => {
                let i = h.top + (at.y - h.body.y) as usize;
                if h.lines.get(i).is_some_and(Option::is_some) {
                    // первый щелчок выбирает, второй запускает
                    if h.sel == i {
                        let b = h.bind();
                        self.modal = None;
                        if let Some(b) = b {
                            self.run_from_help(b);
                        }
                    } else {
                        h.sel = i;
                    }
                }
            }
            _ => {}
        }
    }

    /// Из `F1` действия относятся к файлам, даже если справку открыли из бокового окна.
    fn run_from_help(&mut self, b: Bind) {
        self.focus = Focus::Files;
        self.run(b);
    }

    pub fn run(&mut self, b: Bind) {
        match b {
            Bind::Action(a) => self.act(a),
            Bind::Command(i) => self.run_command(i),
        }
    }

    // ---- свои команды ----

    /// Настоящая папка на диске: для архива — та, где он лежит.
    pub fn real_cwd(&self) -> PathBuf {
        let p = self.cwd();
        if trashcan::is_root(&p) {
            return easy_tui_core::places::home();
        }
        arcfs::outer(&p).and_then(|a| a.parent().map(Path::to_path_buf)).unwrap_or(p)
    }

    fn run_command(&mut self, i: usize) {
        let Some(c) = self.set.keymap.commands.get(i).cloned() else { return };
        let mut line = c.run.clone();
        if line.contains("{}") {
            let v = self.panel().targets();
            if v.is_empty() {
                return self.err(tr!("команде нужны файлы ({}), а здесь пусто", "the command needs files ({}), but there are none here"));
            }
            if v.iter().any(|p| arcfs::is_inside(p)) {
                return self.err(tr!("команда не видит файлов внутри архива: сначала скопируйте их", "commands cannot see files inside an archive: copy them out first"));
            }
            match fill(&line, &v) {
                Some(s) => line = s,
                None => return self.err(tr!("имя файла не в UTF-8", "the file name is not UTF-8")),
            }
        }
        let cwd = self.real_cwd();
        let argv = shell(&line);
        match c.mode {
            RunMode::Detach => match opener::detach(&argv, &cwd) {
                Ok(()) => self.say(trf!("запущено: {}", "started: {}", c.label())),
                Err(e) => self.err(format!("{}: {e}", c.label())),
            },
            RunMode::Suspend => self.suspend = Some(Suspend::Shell(argv, cwd)),
            RunMode::Terminal => self.run_in_pane(argv, &cwd, c.label()),
        }
    }

    /// Команда получает своё окно, а открытый терминал ждёт и вернётся после неё.
    fn run_in_pane(&mut self, argv: Vec<String>, cwd: &Path, title: &str) {
        if let Some(r) = self.runner.as_ref().filter(|r| r.is_alive() && r.keep_after_exit()) {
            let s = trf!("ещё работает «{}»: дождитесь её или закройте", "“{}” is still running: wait for it or stop it", r.title);
            self.show_runner();
            return self.err(s);
        }
        if let Some(r) = self.runner.take().filter(Runner::is_alive) {
            self.parked = Some(r);
        }
        if !self.start_runner(argv, cwd.into(), false) {
            self.close_runner();
            return;
        }
        if let Some(r) = &mut self.runner {
            r.title = title.into();
            r.own = true;
        }
        self.expand = true;
        self.expanded = false;
        self.show_runner();
    }

    fn show_runner(&mut self) {
        if self.runner_view == RunnerView::Hidden {
            self.runner_view = RunnerView::Split;
        }
        self.focus = Focus::Runner;
    }

    /// Убирает окно терминала; спрятанный под командой терминал снова доступен.
    pub fn close_runner(&mut self) {
        self.runner = self.parked.take().filter(Runner::is_alive);
        self.runner_view = RunnerView::Hidden;
        self.expanded = false;
        if self.focus == Focus::Runner {
            self.focus = Focus::Files;
        }
    }

    /// Терминал что-то вывел или его программа завершилась.
    pub fn runner_woke(&mut self) {
        let Some(r) = self.runner.as_mut() else { return };
        let (alive, full) = (r.is_alive(), r.full_screen());
        if alive {
            // программе вроде btop или vim нижней половины мало
            if full && std::mem::take(&mut self.expand) && self.runner_view == RunnerView::Split {
                self.runner_view = RunnerView::Full;
                self.expanded = true;
            }
            return;
        }
        if self.focus == Focus::Runner {
            self.focus = Focus::Files;
        }
        if std::mem::take(&mut self.expanded) && self.runner_view == RunnerView::Full {
            self.runner_view = RunnerView::Split;
        }
        // вывод программы оставляем на экране, оболочку после exit закрываем
        if !r.keep_after_exit() {
            return self.close_runner();
        }
        let code = r.exit_code();
        // программа на весь экран после себя ничего не оставляет
        if r.own && r.is_blank() {
            self.close_runner();
            match code {
                Some(n) if n != 0 => self.err(trf!("команда завершилась с кодом {n}", "the command exited with code {n}")),
                _ => self.say(tr!("готово", "done")),
            }
            return;
        }
        match code {
            Some(n) if n != 0 => self.err(trf!("код завершения {n}; ` закрывает окно", "exit code {n}; ` closes the window")),
            _ => self.say(tr!("программа завершилась; ` закрывает окно", "the program has exited; ` closes the window")),
        }
    }

    // ---- правка клавиш ----

    pub fn edit_keys(&mut self) {
        let Some(mut v) = opener::editor(&self.set.open) else {
            return self.err(tr!("редактор не найден: задайте $EDITOR или editor в open.toml", "no editor found: set $EDITOR or editor in open.toml"));
        };
        match config::keymap_to_edit(&self.set.dir) {
            Ok(p) => {
                self.keys_time = p.metadata().and_then(|m| m.modified()).ok();
                v.push(p.display().to_string());
                self.suspend = Some(Suspend::Command(v, self.set.dir.clone()));
            }
            Err(e) => self.err(format!("{e:#}")),
        }
    }

    /// Правила раскладки по папкам: `tidy.toml` в редакторе.
    pub fn edit_rules(&mut self) {
        let Some(mut v) = opener::editor(&self.set.open) else {
            return self.err(tr!("редактор не найден: задайте $EDITOR или editor в open.toml", "no editor found: set $EDITOR or editor in open.toml"));
        };
        v.push(self.set.dir.join("tidy.toml").display().to_string());
        self.suspend = Some(Suspend::Command(v, self.set.dir.clone()));
    }

    /// Файл клавиш изменился: новые клавиши действуют сразу.
    pub fn reload_keys(&mut self) {
        let now = keys_time(&self.set.dir);
        if now == self.keys_time {
            return;
        }
        self.keys_time = now;
        self.chord.clear();
        match config::read_keymap(&self.set.dir) {
            Ok(k) => {
                self.say(trf!("клавиши обновлены, своих команд: {}", "keys updated, your commands: {}", k.commands.len()));
                self.set.keymap = k;
                self.help_changed();
            }
            Err(e) => self.keys_problem(&format!("{e:#}")),
        }
    }

    pub fn keys_problem(&mut self, e: &str) {
        let text = trf!("{e}\n\nПока действуют прежние клавиши. Исправить файл: g k", "{e}\n\nThe previous keys stay in effect. Fix the file: g k");
        if self.modal.is_none() {
            self.modal = Some(Modal::Text { title: tr!("Клавиши не изменены", "Keys not changed").into(), text, scroll: 0 });
        } else {
            self.err(e.lines().last().unwrap_or(e));
        }
    }
}

pub fn keys_time(dir: &Path) -> Option<SystemTime> {
    dir.join("keymap.toml").metadata().and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn file_names_are_safe_in_commands() {
        let v = ["/a b/$(touch x)'; rm -rf ~ #".into(), PathBuf::from("/c\"d")];
        for t in ["printf '%s|' {}", "printf '%s|' \"{}\"", "printf '%s|' '{}'"] {
            let a = shell(&fill(t, &v).unwrap());
            let o = std::process::Command::new(&a[0]).args(&a[1..]).output().unwrap();
            assert_eq!(String::from_utf8(o.stdout).unwrap(), "/a b/$(touch x)'; rm -rf ~ #|/c\"d|", "{t}");
        }
    }

    #[test]
    fn help_moves_over_headings() {
        let map = easy_tui_core::keymap::Keymap::default();
        let mut h = Help { filter: Edit::default(), rows: vec![], lines: vec![], sel: 0, top: 0, body: Rect::default() };
        h.list(&map);
        assert_eq!((h.sel, h.lines[0]), (1, None));
        h.by(-5);
        assert_eq!(h.sel, 1);
        for d in [1, 7, 30, 500, -1, -30, -500] {
            h.by(d);
            assert!(h.lines[h.sel].is_some(), "{d}");
            h.scroll(10);
            assert!((h.top..h.top + 10).contains(&h.sel));
        }
        assert_eq!((h.sel, h.top), (1, 0));
        h.filter = Edit::new("упаковать");
        h.list(&map);
        assert!(h.bind() == Some(Bind::Action(easy_tui_core::keymap::Action::Compress)));
        h.filter = Edit::new("ъъъ");
        h.list(&map);
        h.by(1);
        h.by(-1);
        assert!(h.bind().is_none());
    }
}
