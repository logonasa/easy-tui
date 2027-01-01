mod app;
mod arc;
#[cfg(any(target_os = "macos", windows, test))]
#[allow(dead_code)] // у каждой системы своя часть
mod bundle;
#[cfg(any(windows, test))]
mod burst;
mod commands;
mod convert;
#[cfg(unix)]
mod dnd;
mod diff;
mod docs;
mod drag;
mod drives;
mod edit;
mod editor;
mod grep;
mod icons;
mod live;
mod markdown;
mod notify;
mod opener;
mod panel;
mod paste;
mod places;
mod player;
mod preview;
mod renames;
mod replace;
mod runner;
mod search;
mod seek;
mod stores;
mod sysclip;
mod textsel;
mod trash;
mod tasks_ui;
mod tools;
mod tools_ui;
#[cfg(unix)]
mod term_input;
mod theme;
mod ui;
mod versions;
#[cfg(windows)]
mod wincon;

use easy_tui_core::undo::Step;
use easy_tui_core::{lang, tr, trf};
use anyhow::{bail, Context, Result};
use app::{App, Msg, Suspend};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute, style};
use easy_tui_core::config;
use easy_tui_core::{archive, proc, rename, CancellationToken};
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::cap_parser::QueryStdioOptions;
use ratatui_image::picker::{Picker, ProtocolType};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

type Term = ratatui::Terminal<CrosstermBackend<io::Stdout>>;

fn usage() -> &'static str {
    tr!(
        "easy-tui — терминальный файловый менеджер

Использование: easy-tui [параметры] [каталог]

  --cwd-file=<файл>    записать при выходе последний каталог
  --config-dir=<путь>  другой каталог конфигурации
  --check              проверить терминал и внешние утилиты
  --print-keymap       вывести keymap.toml по умолчанию
  -h, --help           эта справка
  -V, --version        версия",
        "easy-tui, a terminal file manager

Usage: easy-tui [options] [folder]

  --cwd-file=<file>    write the last folder to this file on exit
  --config-dir=<path>  use another configuration folder
  --check              check the terminal and external tools
  --print-keymap       print the default keymap.toml
  -h, --help           this help
  -V, --version        version"
    )
}

struct Args {
    dir: Option<PathBuf>,
    cwd_file: Option<PathBuf>,
    config_dir: PathBuf,
    check: bool,
}

fn parse_args() -> Result<Option<Args>> {
    let mut a = Args { dir: None, cwd_file: None, config_dir: config::default_dir(), check: false };
    let mut it = std::env::args_os().skip(1);
    let mut only_paths = false;
    while let Some(x) = it.next() {
        let s = x.to_string_lossy().into_owned();
        if only_paths || !s.starts_with('-') {
            if a.dir.replace(x.into()).is_some() {
                bail!("{}", tr!("каталог указан дважды", "the folder is given twice"));
            }
            continue;
        }
        let (name, val) = match s.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(PathBuf::from(v))),
            None => (s.clone(), None),
        };
        match name.as_str() {
            "--" => only_paths = true,
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("easy-tui {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--check" => a.check = true,
            "--print-keymap" => {
                print!("{}", easy_tui_core::keymap::default_toml());
                return Ok(None);
            }
            // служебный: предпросмотр для fzf
            "--preview-file" => {
                preview::print_head(Path::new(&it.next().context(tr!("нужен путь", "a path is required"))?))?;
                return Ok(None);
            }
            "--cwd-file" | "--config-dir" => {
                let v = val.or_else(|| it.next().map(PathBuf::from)).with_context(|| trf!("{name}: нужен путь", "{name}: a path is required"))?;
                if name == "--cwd-file" {
                    a.cwd_file = Some(v);
                } else {
                    a.config_dir = v;
                }
            }
            _ => bail!("{}\n\n{}", trf!("неизвестный параметр {s}", "unknown option {s}"), usage()),
        }
    }
    Ok(Some(a))
}

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        bundle::start_windows();
        let graphics = || picker("auto").is_some_and(|p| p.protocol_type() != ProtocolType::Halfblocks);
        match wincon::start(graphics) {
            wincon::Start::Moved => return ExitCode::SUCCESS,
            wincon::Start::Stay(note) => *START_NOTE.lock().unwrap() = note,
        }
    }
    #[cfg(target_os = "macos")]
    match bundle::start() {
        Ok(true) => return ExitCode::SUCCESS,
        Ok(false) => {}
        Err(e) => {
            eprintln!("easy-tui: {e}");
            return ExitCode::FAILURE;
        }
    }
    lang::set(lang::system());
    let r = parse_args().and_then(|a| match a {
        Some(a) if a.check => check(&a),
        Some(a) => run(a),
        None => Ok(()),
    });
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("easy-tui: {e:#}");
            ExitCode::FAILURE
        }
    }
}

// ---- терминал ----

/// Что показать в строке состояния сразу после запуска.
#[cfg(windows)]
static START_NOTE: Mutex<Option<String>> = Mutex::new(None);
static KITTY_KEYS: AtomicBool = AtomicBool::new(false);
/// Кадр и сообщения фоновых потоков не должны перемешаться в выводе.
pub static TTY: Mutex<()> = Mutex::new(());
#[cfg(unix)]
static DND: AtomicBool = AtomicBool::new(false);
static ENTERED: AtomicBool = AtomicBool::new(false);
static MOUSE: AtomicBool = AtomicBool::new(false);
/// Имя компьютера, если его нужно показывать.
pub static HOST: OnceLock<String> = OnceLock::new();
/// Терминал просят сообщать, активно ли окно. Не раньше, чем он ответит на вопросы о картинках.
static WATCH_FOCUS: AtomicBool = AtomicBool::new(false);

fn enter() -> io::Result<()> {
    ENTERED.store(true, Ordering::Relaxed);
    terminal::enable_raw_mode()?;
    let mut o = io::stdout();
    // прежний заголовок окна запоминает терминал (22;0t) и возвращает при выходе (23;0t)
    execute!(o, style::Print("\x1b[22;0t"), terminal::SetTitle(HOST.get().map_or("easy-tui".into(), |h| format!("{h} · easy-tui"))), EnterAlternateScreen, EnableBracketedPaste)?;
    if MOUSE.load(Ordering::Relaxed) {
        execute!(o, EnableMouseCapture)?;
    }
    if WATCH_FOCUS.load(Ordering::Relaxed) {
        execute!(o, EnableFocusChange)?;
    }
    if KITTY_KEYS.load(Ordering::Relaxed) {
        execute!(o, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
    }
    #[cfg(unix)]
    if DND.load(Ordering::Relaxed) {
        dnd::enable();
    }
    Ok(())
}

/// Каждый шаг выполняется независимо от остальных: терминал нужно вернуть при любой ошибке.
fn leave() {
    // после паники сюда приходят дважды; второй раз трогать терминал нельзя
    if !ENTERED.swap(false, Ordering::Relaxed) {
        let _ = terminal::disable_raw_mode();
        return;
    }
    #[cfg(unix)]
    if DND.load(Ordering::Relaxed) {
        dnd::disable();
    }
    let mut o = io::stdout();
    if KITTY_KEYS.load(Ordering::Relaxed) {
        let _ = execute!(o, PopKeyboardEnhancementFlags);
    }
    if MOUSE.load(Ordering::Relaxed) {
        let _ = execute!(o, DisableMouseCapture);
    }
    if WATCH_FOCUS.load(Ordering::Relaxed) {
        let _ = execute!(o, DisableFocusChange);
    }
    let _ = execute!(o, DisableBracketedPaste, LeaveAlternateScreen, cursor::Show, style::Print("\x1b[23;0t"));
    let _ = terminal::disable_raw_mode();
}

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        leave();
    }
}

fn picker(cfg: &str) -> Option<Picker> {
    if cfg == "off" {
        return None;
    }
    #[cfg(windows)]
    let _replies = wincon::Replies::on();
    let mut p = Picker::from_query_stdio_with_options(QueryStdioOptions { timeout_ms: 700, ..Default::default() }).unwrap_or_else(|_| Picker::halfblocks());
    match cfg {
        "kitty" => p.set_protocol_type(ProtocolType::Kitty),
        "iterm2" => p.set_protocol_type(ProtocolType::Iterm2),
        "sixel" => p.set_protocol_type(ProtocolType::Sixel),
        "halfblocks" => p.set_protocol_type(ProtocolType::Halfblocks),
        _ => {}
    }
    Some(p)
}

/// Поток чтения клавиатуры. На время внешней программы он останавливается,
/// иначе забирал бы её ввод.
#[derive(Default)]
struct Gate {
    state: Mutex<(bool, bool)>, // (просят остановиться, остановился)
    cv: Condvar,
}

impl Gate {
    fn pause(&self) {
        let mut s = self.state.lock().unwrap();
        s.0 = true;
        while !s.1 {
            s = self.cv.wait(s).unwrap();
        }
    }
    fn resume(&self) {
        self.state.lock().unwrap().0 = false;
        self.cv.notify_all();
    }
}

/// Чтение ввода в терминалах с перетаскиванием файлов, вместо crossterm.
#[cfg(unix)]
#[derive(Default)]
struct Reader {
    buf: Vec<u8>,
    size: Option<(u16, u16)>,
}

#[cfg(unix)]
impl Reader {
    /// `false` — терминал закрыт.
    fn step(&mut self, tx: &tokio::sync::mpsc::UnboundedSender<Msg>) -> bool {
        // незавершённый ESC ждёт продолжения недолго, иначе клавиша Esc запаздывала бы
        let ready = dnd::wait_input(if self.buf.is_empty() { 80 } else { 25 });
        if ready && dnd::read_input(&mut self.buf) == 0 {
            return false;
        }
        for i in term_input::drain(&mut self.buf, !ready) {
            let m = match i {
                term_input::Input::Event(e) => Msg::Input(e),
                term_input::Input::Dnd(p) => Msg::Dnd(p),
            };
            if tx.send(m).is_err() {
                return false;
            }
        }
        let size = terminal::size().ok();
        if size != self.size {
            self.size = size;
            if let Some((w, h)) = size {
                return tx.send(Msg::Input(event::Event::Resize(w, h))).is_ok();
            }
        }
        true
    }
}

fn spawn_input(tx: tokio::sync::mpsc::UnboundedSender<Msg>) -> Arc<Gate> {
    let g = Arc::new(Gate::default());
    let gate = g.clone();
    std::thread::spawn(move || {
        /// Даже если поток завершится, `pause` не должен ждать его вечно.
        struct Parked(Arc<Gate>);
        impl Drop for Parked {
            fn drop(&mut self) {
                if let Ok(mut s) = self.0.state.lock() {
                    s.1 = true;
                }
                self.0.cv.notify_all();
            }
        }
        let _parked = Parked(gate.clone());
        #[cfg(unix)]
        let mut reader = DND.load(Ordering::Relaxed).then(Reader::default);
        loop {
            {
                let mut s = gate.state.lock().unwrap();
                while s.0 {
                    s.1 = true;
                    gate.cv.notify_all();
                    s = gate.cv.wait(s).unwrap();
                }
                s.1 = false;
            }
            #[cfg(unix)]
            if let Some(r) = &mut reader {
                if r.step(&tx) {
                    continue;
                }
                return;
            }
            match event::poll(Duration::from_millis(80)) {
                Ok(true) => match event::read() {
                    Ok(e) => {
                        #[cfg(windows)]
                        let all = burst::collect(e, |d| if event::poll(d).unwrap_or(false) { event::read().ok() } else { None });
                        #[cfg(not(windows))]
                        let all = [e];
                        for e in all {
                            if tx.send(Msg::Input(e)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                },
                Ok(false) => {}
                Err(_) => return, // терминал закрыт
            }
        }
    });
    g
}

fn run(args: Args) -> Result<()> {
    let set = config::load(&args.config_dir)?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("{}", tr!("нужен интерактивный терминал", "an interactive terminal is required"));
    }
    let start = match &args.dir {
        Some(d) => std::path::absolute(d)?,
        None => std::env::current_dir().unwrap_or_else(|_| easy_tui_core::places::home()),
    };
    if !start.is_dir() {
        bail!("{}", trf!("нет такого каталога: {}", "no such folder: {}", start.display()));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(24).enable_all().build()?;

    let hook = std::panic::take_hook();
    let main_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |i| {
        // паника фоновой задачи перехвачена и показана в интерфейсе, экран не трогаем
        if std::thread::current().id() == main_thread {
            leave();
            hook(i);
        }
    }));

    MOUSE.store(set.config.mouse, Ordering::Relaxed);
    if let Some(h) = easy_tui_core::places::host().filter(|_| set.config.show_host) {
        let _ = HOST.set(h);
    }
    let guard = Guard;
    terminal::enable_raw_mode()?;
    #[cfg(unix)]
    DND.store(set.config.mouse && set.config.drag_and_drop && dnd::detect(), Ordering::Relaxed);
    KITTY_KEYS.store(terminal::supports_keyboard_enhancement().unwrap_or(false), Ordering::Relaxed);
    enter()?;
    let env = preview::Env {
        pal: theme::Palette::new(&set.theme),
        icons: icons::Icons::detect(&set.config.icons),
        picker: picker(&set.config.graphics),
        cfg: set.config.clone(),
    };
    WATCH_FOCUS.store(true, Ordering::Relaxed);
    execute!(io::stdout(), EnableFocusChange)?;
    let mut term = ratatui::Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let gate = spawn_input(tx.clone());
    // названная папка важнее прошлых панелей и не заменяет их
    let restore = set.config.restore_panels && args.dir.is_none();
    let last = if restore { places::last_panels() } else { Default::default() };
    let mut app = App::new(set, env, tx, rt.handle().clone(), start, last);
    app.keep_session = restore;
    rt.spawn_blocking(easy_tui_core::arcfs::sweep);
    app.find_unfinished();
    #[cfg(windows)]
    if let Some(note) = START_NOTE.lock().unwrap().take() {
        app.say(note);
    }

    let result = rt.block_on(main_loop(&mut app, &mut term, &mut rx, &gate));
    let cwd = app.real_cwd();
    app.shutdown();
    drop(guard);
    rt.shutdown_background(); // не ждём чтение зависшего сетевого диска
    result?;
    if let Some(f) = args.cwd_file {
        #[cfg(unix)]
        let bytes = std::os::unix::ffi::OsStrExt::as_bytes(cwd.as_os_str()).to_vec();
        #[cfg(not(unix))]
        let bytes = cwd.display().to_string().into_bytes();
        std::fs::write(&f, bytes).with_context(|| trf!("не записан {}", "could not write {}", f.display()))?;
    }
    Ok(())
}

/// Вкладку закрыли или программу попросили завершиться: выходим как обычно, убирая временные файлы.
async fn closed() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let (Ok(mut hup), Ok(mut term)) = (signal(SignalKind::hangup()), signal(SignalKind::terminate())) {
            tokio::select! { _ = hup.recv() => {}, _ = term.recv() => {} }
            return;
        }
    }
    // окно закрыли крестиком: Windows даёт программе несколько секунд на уборку
    #[cfg(windows)]
    if let Ok(mut close) = tokio::signal::windows::ctrl_close() {
        close.recv().await;
        return;
    }
    std::future::pending().await
}

async fn main_loop(app: &mut App, term: &mut Term, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>, gate: &Gate) -> Result<()> {
    let mut last_poll = Instant::now();
    let mut polls = 0u32;
    let mut image: Option<u64> = None;
    let mut closed = std::pin::pin!(closed());
    #[cfg(target_os = "macos")]
    let only_256 = theme::only_256();
    loop {
        app.take_dirty();
        app.sample_speed();
        app.poll_music();
        // Sixel и iTerm2 рисуют поверх ячеек: сменившуюся картинку стирает только полная очистка
        let now = app.visible_image();
        if image != now && image.is_some() && app.image_needs_clear() {
            term.clear()?;
        }
        image = now;
        {
            let _g = TTY.lock();
            term.draw(|f| {
                ui::draw(f, app);
                #[cfg(target_os = "macos")]
                if only_256 {
                    theme::to_256(f.buffer_mut());
                }
            })?;
        }
        app.refresh_preview();
        if !app.raw_out.is_empty() {
            let _g = TTY.lock();
            let mut o = io::stdout();
            o.write_all(&std::mem::take(&mut app.raw_out))?;
            o.flush()?;
        }

        // ждём событие; без фоновой работы просыпаемся раз в секунду и зря не рисуем
        let painting = app.editor.as_ref().is_some_and(|e| e.painting);
        let nap = Duration::from_millis(if painting { 5 } else if app.player.as_ref().is_some_and(|p| p.settling()) { 50 } else if app.animating() { 100 } else if app.player.as_ref().is_some_and(|p| p.running()) { 500 } else { 1000 });
        let next = tokio::select! {
            _ = &mut closed => return Ok(()),
            m = tokio::time::timeout(nap, rx.recv()) => m,
        };
        match next {
            Ok(Some(m)) => {
                app.on_msg(m);
                // накопившееся обрабатываем одним кадром
                for _ in 0..256 {
                    if app.suspend.is_some() || app.quit {
                        break;
                    }
                    match rx.try_recv() {
                        Ok(m) => app.on_msg(m),
                        Err(_) => break,
                    }
                }
            }
            Ok(None) => return Ok(()),
            Err(_) => app.anim += 1,
        }
        if app.quit {
            return Ok(());
        }
        if let Some(s) = app.suspend.take() {
            gate.pause();
            leave();
            let mut undo = vec![];
            let r = suspended(s, &mut undo);
            app.remember(undo, 0);
            enter()?;
            term.clear()?;
            gate.resume();
            app.after_suspend(r.map_err(|e| format!("{e:#}")));
            app.after_stores_command();
        }
        if app.status.as_ref().is_some_and(|s| s.2.elapsed() > Duration::from_secs(6)) {
            app.status = None;
        }
        if last_poll.elapsed() >= Duration::from_secs(1) {
            last_poll = Instant::now();
            polls += 1;
            app.poll_stores();
            app.watch_uploads();
            app.poll_log();
            let disks = std::mem::take(&mut app.want_disks) || polls.is_multiple_of(10);
            app.poll(disks);
        }
    }
}

/// Терминал сейчас обычный, TUI свёрнут. Возвращает путь, на который нужно перейти.
fn suspended(s: Suspend, undo: &mut Vec<Step>) -> Result<Option<PathBuf>> {
    match s {
        Suspend::Command(v, cwd) => {
            let st = Command::new(&v[0]).args(&v[1..]).current_dir(cwd).status().with_context(|| v[0].clone())?;
            if !st.success() {
                // иначе сообщение программы мелькнёт и исчезнет
                println!("{}", trf!("\n[{st}] Enter — вернуться в easy-tui", "\n[{st}] Press Enter to return to easy-tui"));
                let _ = io::stdin().read_line(&mut String::new());
            }
            Ok(None)
        }
        Suspend::Shell(v, cwd) => {
            let t = Instant::now();
            let st = Command::new(&v[0]).args(&v[1..]).current_dir(cwd).status().with_context(|| v[0].clone())?;
            if !st.success() || t.elapsed() < Duration::from_secs(2) {
                let why = if st.success() { String::new() } else { format!("[{st}] ") };
                println!("{}", trf!("\n{why}Enter — вернуться в easy-tui", "\n{why}Press Enter to return to easy-tui"));
                let _ = io::stdin().read_line(&mut String::new());
            }
            Ok(None)
        }
        Suspend::Fzf(bin, base) => fzf(&bin, base),
        Suspend::BulkRename(files, mut editor) => {
            let names: Vec<String> = files
                .iter()
                .map(|p| p.file_name().and_then(|n| n.to_str()).filter(|n| !n.contains('\n')).map(String::from))
                .collect::<Option<_>>()
                .context(tr!("среди файлов есть имя с переводом строки или не в UTF-8", "a file name contains a line break or is not UTF-8"))?;
            let name = format!("rename-{}.txt", std::process::id());
            let tmp = easy_tui_core::naming::reserve(&std::env::temp_dir(), name.as_ref(), false)?;
            let r = (|| {
                std::fs::write(&tmp, names.join("\n") + "\n")?;
                editor.push(tmp.display().to_string());
                let st = Command::new(&editor[0]).args(&editor[1..]).status().with_context(|| editor[0].clone())?;
                if !st.success() {
                    bail!("{}", tr!("редактор завершился с ошибкой, файлы не переименованы", "the editor failed, nothing was renamed"));
                }
                let text = std::fs::read_to_string(&tmp)?;
                let new: Vec<String> = text.lines().map(String::from).collect();
                rename::bulk_rename(&files, &new)?;
                let pairs: Vec<_> = files.iter().zip(&new).map(|(f, n)| (f.with_file_name(n), f.clone())).filter(|(a, b)| a != b).collect();
                if !pairs.is_empty() {
                    undo.push(Step::Renamed(pairs));
                }
                Ok(())
            })();
            let _ = std::fs::remove_file(&tmp);
            r?;
            Ok(None)
        }
    }
}

fn fzf(bin: &Path, base: PathBuf) -> Result<Option<PathBuf>> {
    let exe = std::env::current_exe()?.display().to_string();
    let exe = if cfg!(windows) { format!("\"{exe}\"") } else { runner::quote(&exe) };
    let mut k = Command::new(bin)
        .current_dir(&base)
        // Ctrl+Z остановил бы вместе с fzf и сам easy-tui
        .args(["--read0", "--print0", "--layout=reverse", "--bind=ctrl-z:ignore", "--preview"])
        .arg(format!("{exe} --preview-file {{}}"))
        .env("EASY_TUI_LANG", if lang::russian() { "ru" } else { "en" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("fzf")?;
    let mut to = io::BufWriter::new(k.stdin.take().context(tr!("нет stdin", "no stdin"))?);
    let cancel = CancellationToken::new();
    let (c, b) = (cancel.clone(), base.clone());
    // запись прекратится сама, когда fzf закроет трубу
    let w = std::thread::spawn(move || {
        app::walk(&b, &c, |p| to.write_all(p.as_bytes()).and_then(|_| to.write_all(b"\0")).is_ok());
        let _ = to.flush();
    });
    let o = k.wait_with_output()?;
    cancel.cancel();
    let _ = w.join();
    match o.status.code() {
        Some(0) => {
            let s = String::from_utf8_lossy(&o.stdout);
            Ok(s.split('\0').next().filter(|s| !s.is_empty()).map(|s| base.join(s)))
        }
        Some(1) | Some(130) => Ok(None), // ничего не найдено или Esc
        _ => bail!("{}", tr!("fzf завершился с ошибкой", "fzf failed")),
    }
}

// ---- --check ----

fn check(args: &Args) -> Result<()> {
    println!("easy-tui {}  ({} {})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let set = match config::load(&args.config_dir) {
        Ok(config::Settings { keymap_error: Some(e), .. }) => bail!("{}", trf!("конфигурация: {e}", "configuration: {e}")),
        Ok(s) => {
            println!("{}", trf!("Конфигурация: {} — в порядке", "Configuration: {} is OK", args.config_dir.display()));
            s
        }
        Err(e) => bail!("{}", trf!("конфигурация: {e:#}", "configuration: {e:#}")),
    };
    let c = &set.config;
    let show = |name: &str, p: Option<PathBuf>, why: &str| match p {
        Some(p) => println!("  ✓ {name:<18} {}", p.display()),
        None => println!("{}", trf!("  ✗ {name:<18} нет — {why}", "  ✗ {name:<18} missing: {why}")),
    };
    for y in &set.keymap.yielded {
        println!("{}", trf!("  клавиша занята вами: {y}", "  key taken by you: {y}"));
    }
    println!("{}", tr!("\nУтилиты:", "\nTools:"));
    let ed = opener::editor(&set.open);
    show(tr!("редактор", "editor"), ed.map(|v| v[0].clone().into()), tr!("текстовые файлы не откроются", "text files will not open"));
    show("nvim", proc::which("nvim"), tr!("необязателен", "optional"));
    show("fzf", proc::first(&c.tools.fzf, &["fzf"]), tr!("f работает через встроенный поиск", "f uses the built-in search"));
    show("7-Zip", archive::find_7z(&c.tools.seven_zip), tr!("нет сжатия и распаковки (A, E)", "no compressing or extracting (A, E)"));
    show("pdftoppm", proc::which("pdftoppm"), tr!("PDF без картинок (poppler)", "no PDF pages (poppler)"));
    show("pdftotext", proc::which("pdftotext"), tr!("PDF без текста (poppler)", "no PDF text (poppler)"));
    show("rclone", proc::first(&c.tools.rclone, &["rclone"]), tr!("нет сетевых и облачных хранилищ (g s)", "no network and cloud storage (g s)"));
    show("libreoffice", opener::libreoffice(c), tr!("документы откроет системная программа", "documents open in the system app"));
    show("ffprobe", proc::which("ffprobe"), tr!("нет сведений об аудио и видео (ffmpeg)", "no audio and video details (ffmpeg)"));
    show("ffplay", proc::which("ffplay"), tr!("музыку откроет системная программа (ffmpeg)", "music opens in the system app (ffmpeg)"));
    show("ffmpegthumbnailer", proc::first("", &["ffmpegthumbnailer", "ffmpeg"]), tr!("нет кадров из видео", "no video thumbnails"));
    println!("{}", tr!("\nТерминал:", "\nTerminal:"));
    println!("  TERM={}", std::env::var("TERM").unwrap_or_default());
    #[cfg(windows)]
    println!("  Windows Terminal: {}", wincon::found().map_or(tr!("не найден", "not found").into(), |p| p.display().to_string()));
    println!("{}", trf!("  иконки: {:?} (настройка «{}»)", "  icons: {:?} (setting: {})", icons::Icons::detect(&c.icons), c.icons));
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        terminal::enable_raw_mode()?;
        #[cfg(unix)]
        let drop = dnd::detect();
        #[cfg(not(unix))]
        let drop = false;
        let keys = terminal::supports_keyboard_enhancement();
        let p = picker(&c.graphics);
        terminal::disable_raw_mode()?;
        let yes = matches!(keys, Ok(true));
        println!("{}", trf!("  расширенная клавиатура (Kitty): {}", "  extended keyboard (Kitty): {}", if yes { tr!("да", "yes") } else { tr!("нет, используются обычные последовательности", "no, using standard sequences") }));
        println!("{}", trf!("  файлы из других окон и в них: {}", "  drag and drop with other windows: {}", if drop { tr!("да", "yes") } else { tr!("нет, перетаскивание только внутри easy-tui", "no, only inside easy-tui") }));
        match p {
            Some(p) => {
                let f = p.font_size();
                println!("{}", trf!("  графика: {:?}, ячейка {}×{} px, tmux: {}", "  graphics: {:?}, cell {}×{} px, tmux: {}", p.protocol_type(), f.width, f.height, p.tmux_detected()));
                if cfg!(windows) && p.protocol_type() == ProtocolType::Halfblocks {
                    println!("{}", tr!("  чёткие картинки и страницы PDF покажет Windows Terminal 1.22 или новее", "  Windows Terminal 1.22 or newer shows sharp images and PDF pages"));
                }
            }
            None => println!("{}", tr!("  графика: выключена", "  graphics: off")),
        }
    } else {
        println!("{}", tr!("  не интерактивный — графика и клавиатура не проверены", "  not interactive: graphics and keyboard were not checked"));
    }
    Ok(())
}
