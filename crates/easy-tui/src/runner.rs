//! Встроенный терминал: PTY и буфер экрана vt100.
use easy_tui_core::{tr, trf};
use crate::textsel::{self, TextSel};
use anyhow::{Context, Result};
use easy_tui_core::keymap::{Code, Key};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

type Parser = vt100::Parser<Replies>;

/// Ответы на запросы программ: без них fish и nvim ждут терминал до таймаута.
pub struct Replies(mpsc::Sender<Vec<u8>>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(&mut self, s: &mut vt100::Screen, i1: Option<u8>, _: Option<u8>, params: &[&[u16]], c: char) {
        let p = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let r = match (c, i1, p) {
            ('n', None, 6) => {
                let (row, col) = s.cursor_position();
                format!("\x1b[{};{}R", row + 1, col + 1)
            }
            ('n', None, 5) => "\x1b[0n".into(),
            ('c', None, 0) => "\x1b[?62;22c".into(),
            ('c', Some(b'>'), 0) => "\x1b[>0;0;0c".into(),
            _ => return,
        };
        let _ = self.0.send(r.into_bytes());
    }
}

pub struct Runner {
    pub parser: Arc<Mutex<Parser>>,
    pub dirty: Arc<AtomicBool>,
    pub alive: Arc<AtomicBool>,
    pub title: String,
    pub sel: TextSel,
    /// До этого момента вывод ждёт: пока тянут выделение, текст не должен убегать.
    hold: Arc<Mutex<Option<Instant>>>,
    master: Box<dyn MasterPty + Send>,
    tx: mpsc::Sender<Vec<u8>>,
    child: Box<dyn Child + Send + Sync>,
    size: (u16, u16),
    cwd: PathBuf,
    is_shell: bool,
    /// Своя команда из `keymap.toml`.
    pub own: bool,
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).expect("not zero")
}
fn pty_size((rows, cols): (u16, u16)) -> PtySize {
    PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
}

pub fn default_shell(cfg: &str) -> Vec<String> {
    let v = easy_tui_core::proc::split_command(cfg);
    if !v.is_empty() {
        return v;
    }
    if cfg!(windows) {
        let ps = easy_tui_core::proc::first("", &["pwsh", "powershell", "cmd"]);
        return vec![ps.map_or("cmd.exe".into(), |p| p.display().to_string())];
    }
    vec![std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())]
}

impl Runner {
    pub fn spawn(argv: &[String], cwd: &Path, size: (u16, u16), is_shell: bool, wake: impl Fn() + Send + 'static) -> Result<Runner> {
        let pair = native_pty_system().openpty(pty_size(size)).context(tr!("не удалось открыть PTY", "could not open a PTY"))?;
        let mut cmd = CommandBuilder::new(&argv[0]);
        cmd.args(&argv[1..]);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).with_context(|| trf!("не запускается «{}»", "could not start “{}”", argv[0]))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        // отдельный поток: запись в PTY блокируется, если программа не читает ввод
        std::thread::spawn(move || {
            while let Ok(b) = rx.recv() {
                if writer.write_all(&b).and_then(|_| writer.flush()).is_err() {
                    return;
                }
            }
        });
        let parser = Arc::new(Mutex::new(Parser::new_with_callbacks(nz(size.0), nz(size.1), 2000, Replies(tx.clone()))));
        let dirty = Arc::new(AtomicBool::new(true));
        let alive = Arc::new(AtomicBool::new(true));
        let hold = Arc::new(Mutex::new(None::<Instant>));
        let (p, d, a, h) = (parser.clone(), dirty.clone(), alive.clone(), hold.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        while h.lock().unwrap().is_some_and(|t| t > Instant::now()) {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        p.lock().unwrap().process(&buf[..n])
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    _ => break,
                }
                // одно уведомление на перерисовку, а не на каждый кусок вывода
                if !d.swap(true, Ordering::AcqRel) {
                    wake();
                }
            }
            a.store(false, Ordering::Release);
            wake();
        });
        Ok(Runner {
            parser,
            dirty,
            alive,
            title: argv.join(" "),
            sel: TextSel::default(),
            hold,
            master: pair.master,
            tx,
            child,
            size,
            cwd: cwd.into(),
            is_shell,
            own: false,
        })
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn resize(&mut self, size: (u16, u16)) {
        if size != self.size && size.0 > 0 && size.1 > 0 {
            self.size = size;
            self.sel = TextSel::default();
            let _ = self.master.resize(pty_size(size));
            self.parser.lock().unwrap().set_size(nz(size.0), nz(size.1));
        }
    }

    pub fn write(&self, b: impl Into<Vec<u8>>) {
        self.parser.lock().unwrap().screen_mut().set_scrollback(0);
        let _ = self.tx.send(b.into());
    }

    pub fn scroll(&self, up: bool) {
        let mut p = self.parser.lock().unwrap();
        let s = p.screen_mut();
        let now = s.scrollback();
        s.set_scrollback(if up { now + 3 } else { now.saturating_sub(3) });
    }

    /// Мышь в клетке `(строка, столбец)` окна: нажатие или движение с зажатой кнопкой.
    pub fn select(&mut self, (y, x): (u16, u16), press: bool) {
        *self.hold.lock().unwrap() = Some(Instant::now() + Duration::from_secs(3));
        let mut p = self.parser.lock().unwrap();
        let at = (textsel::top(&mut p) + y as usize, x);
        if press {
            self.sel.press(&mut *p, at);
        } else {
            self.sel.drag(at);
        }
    }

    /// Кнопка отпущена; возвращает выделенный текст.
    pub fn select_end(&mut self) -> Option<String> {
        *self.hold.lock().unwrap() = None;
        self.sel.release(&mut *self.parser.lock().unwrap())
    }

    pub fn key(&self, k: Key) {
        let app = self.parser.lock().unwrap().screen().application_cursor();
        let b = encode(k, app);
        if !b.is_empty() {
            self.write(b);
        }
    }

    pub fn paste(&self, s: &str) {
        let br = self.parser.lock().unwrap().screen().bracketed_paste();
        // закрывающая последовательность внутри текста вышла бы из режима вставки
        let s = s.replace("\x1b[201~", "");
        self.write(if br { format!("\x1b[200~{s}\x1b[201~") } else { s.replace('\n', "\r") });
    }

    /// `cd` в оболочку, но только когда на переднем плане она сама, а не vim или долгая команда.
    pub fn sync_cwd(&mut self, dir: &Path) {
        if !self.is_shell || self.cwd == dir || !self.shell_in_front() {
            return;
        }
        let Some(d) = dir.to_str().filter(|d| !d.contains(['\n', '\r'])) else { return };
        self.cwd = dir.into();
        // Ctrl+U стирает недонабранную строку; пробел в начале прячет команду из истории
        self.write(format!("\x15 cd -- {}\r", quote(d)));
    }

    /// Выполняет строку в оболочке, если та ждёт ввода. `false` — терминал занят.
    pub fn run_line(&self, line: &str) -> bool {
        let ok = self.is_shell && self.shell_in_front() && !line.contains(['\n', '\r']);
        if ok {
            self.write(format!("\x15{line}\r"));
        }
        ok
    }

    /// Программа заняла экран целиком, как vim или btop.
    pub fn full_screen(&self) -> bool {
        self.parser.lock().unwrap().screen().alternate_screen()
    }

    pub fn is_blank(&self) -> bool {
        let mut p = self.parser.lock().unwrap();
        textsel::top(&mut p) == 0 && p.screen().contents().trim().is_empty()
    }

    /// Код завершения, если он уже известен.
    pub fn exit_code(&mut self) -> Option<u32> {
        for _ in 0..10 {
            if let Ok(Some(s)) = self.child.try_wait() {
                return Some(s.exit_code());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    pub fn keep_after_exit(&self) -> bool {
        !self.is_shell
    }

    #[cfg(unix)]
    fn shell_in_front(&self) -> bool {
        self.master.process_group_leader().map(|p| p as u32) == self.child.process_id()
    }
    #[cfg(not(unix))]
    fn shell_in_front(&self) -> bool {
        false // узнать это через ConPTY нельзя, а печатать вслепую опасно
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        if self.is_alive() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn encode(k: Key, app_cursor: bool) -> Vec<u8> {
    let m = 1 + k.shift as u8 + 2 * k.alt as u8 + 4 * k.ctrl as u8;
    let csi = |c: char| {
        if m > 1 {
            format!("\x1b[1;{m}{c}")
        } else if app_cursor {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let tilde = |n: u8| if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") };
    let s = match k.code {
        Code::Char(c) => {
            let mut v = Vec::new();
            if k.alt {
                v.push(0x1b);
            }
            if k.ctrl {
                match c {
                    'a'..='z' => v.push(c as u8 - b'a' + 1),
                    ' ' | '2' | '@' => v.push(0),
                    '[' | '3' => v.push(0x1b),
                    '\\' | '4' => v.push(0x1c),
                    ']' => v.push(0x1d),
                    '6' | '^' => v.push(0x1e),
                    '7' | '/' | '_' => v.push(0x1f),
                    _ => return vec![],
                }
            } else {
                v.extend(c.to_string().bytes());
            }
            return v;
        }
        Code::Enter => "\r".into(),
        Code::Esc => "\x1b".into(),
        Code::Tab if k.shift => "\x1b[Z".into(),
        Code::Tab => "\t".into(),
        Code::Backspace => if k.alt { "\x1b\x7f" } else { "\x7f" }.into(),
        Code::Up => csi('A'),
        Code::Down => csi('B'),
        Code::Right => csi('C'),
        Code::Left => csi('D'),
        Code::Home => csi('H'),
        Code::End => csi('F'),
        Code::Insert => tilde(2),
        Code::Delete => tilde(3),
        Code::PageUp => tilde(5),
        Code::PageDown => tilde(6),
        Code::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            if m > 1 { format!("\x1b[1;{m}{c}") } else { format!("\x1bO{c}") }
        }
        Code::F(n) => match [15, 17, 18, 19, 20, 21, 23, 24].get(n as usize - 5) {
            Some(x) => tilde(*x),
            None => String::new(),
        },
    };
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    #[test]
    fn keys() {
        let e = |s: &str| String::from_utf8(encode(Key::parse(s).unwrap(), false)).unwrap();
        assert_eq!(e("ctrl+c"), "\x03");
        assert_eq!(e("up"), "\x1b[A");
        assert_eq!(e("ctrl+up"), "\x1b[1;5A");
        assert_eq!(e("shift+tab"), "\x1b[Z");
        assert_eq!(e("f5"), "\x1b[15~");
        assert_eq!(encode(Key::parse("up").unwrap(), true), b"\x1bOA");
    }

    #[cfg(unix)]
    #[test]
    fn shell_session() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().canonicalize().unwrap().join("it's здесь");
        std::fs::create_dir(&dir).unwrap();
        let mut r = Runner::spawn(&["/bin/sh".into()], Path::new("/"), (10, 200), true, || {}).unwrap();
        let until = |r: &Runner, s: &str| {
            let t = Instant::now();
            while !r.parser.lock().unwrap().screen().contents().contains(s) {
                assert!(t.elapsed() < Duration::from_secs(10), "нет «{s}»: {}", r.parser.lock().unwrap().screen().contents());
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        r.write("echo $((40+2))ok\r");
        until(&r, "42ok");
        r.sync_cwd(&dir);
        r.write("pwd; echo end$((1+1))\r");
        until(&r, "end2");
        assert!(r.parser.lock().unwrap().screen().contents().contains(dir.to_str().unwrap()), "без кавычек путь печатает только pwd");
        r.write("exit\r");
        let t = Instant::now();
        while r.is_alive() {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
