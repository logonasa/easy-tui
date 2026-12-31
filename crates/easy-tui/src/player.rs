//! Музыка: играет `ffplay` без окна, полоска плеера над нижней строкой.
//! Управлять запущенным `ffplay` нельзя, поэтому пауза его закрывает, а продолжение, перемотка
//! и громкость запускают заново с нужной секунды.
use crate::app::{App, Focus, Msg};
use crate::markdown::fit;
use crate::preview::clean;
use crate::theme::lerp;
use easy_tui_core::keymap::Action;
use easy_tui_core::{proc, tr, trf, CancellationToken};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;
use ratatui::Frame;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use unicode_width::UnicodeWidthStr;

const SOUNDS: &[&str] = &["mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wma", "aif", "aiff", "ape", "wv", "mka", "ac3", "amr"];
/// Пока клавишу держат, `ffplay` не перезапускается.
const SETTLE: Duration = Duration::from_millis(250);

pub fn is_music(p: &Path) -> bool {
    p.extension().is_some_and(|e| SOUNDS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Folder,
    Song,
    Off,
}

impl Repeat {
    fn next(self) -> Repeat {
        match self {
            Repeat::Folder => Repeat::Song,
            Repeat::Song => Repeat::Off,
            Repeat::Off => Repeat::Folder,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Repeat::Folder => "folder",
            Repeat::Song => "song",
            Repeat::Off => "off",
        }
    }

    pub fn from_key(s: &str) -> Repeat {
        [Repeat::Song, Repeat::Off].into_iter().find(|r| r.key() == s).unwrap_or_default()
    }

    fn label(self) -> &'static str {
        match self {
            Repeat::Folder => tr!("повтор: папка", "repeat: folder"),
            Repeat::Song => tr!("повтор: песня", "repeat: song"),
            Repeat::Off => tr!("без повтора", "no repeat"),
        }
    }
}

/// Сведения из самого файла.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub secs: f64,
}

fn tags(p: &Path) -> Option<Tags> {
    let mut c = Command::new(proc::which("ffprobe")?);
    c.args(["-v", "error", "-print_format", "json", "-show_entries", "format=duration:format_tags:stream_tags"]).arg(p);
    let out = proc::output(&mut c, &CancellationToken::new(), Duration::from_secs(20), 4 << 20).ok()?;
    Some(read_tags(&serde_json::from_slice(&out).ok()?))
}

fn read_tags(j: &serde_json::Value) -> Tags {
    // у ogg и opus подписи лежат в дорожке, а у flac имена большими буквами
    let sets = std::iter::once(&j["format"]["tags"]).chain(j["streams"].as_array().into_iter().flatten().map(|s| &s["tags"]));
    let all: Vec<(String, String)> = sets
        .filter_map(|t| t.as_object())
        .flatten()
        .filter_map(|(k, v)| Some((k.to_lowercase(), v.as_str()?.trim().to_string())))
        .collect();
    let get = |k: &str| all.iter().find(|x| x.0 == k && !x.1.is_empty()).map(|x| clean(&x.1)).unwrap_or_default();
    Tags { title: get("title"), artist: get("artist"), secs: j["format"]["duration"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0) }
}

/// Секунда из строки состояния `ffplay`: `  12.34 M-A:  0.000 fd=   0 aq=…`. До первого звука там `nan`.
fn status(line: &str) -> Option<Option<f64>> {
    line.contains(" fd=").then(|| line.split_whitespace().next()?.parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0))
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub struct Player {
    bin: PathBuf,
    tx: UnboundedSender<Msg>,
    pub list: Vec<PathBuf>,
    pub at: usize,
    pub paused: bool,
    pub volume: u8,
    pub repeat: Repeat,
    kid: Option<Child>,
    gen: u64,
    /// Позиция в миллисекундах, пишет поток, читающий вывод `ffplay`.
    pos: Arc<AtomicU64>,
    /// Когда запустить заново: песню перематывают или меняют громкость.
    restart: Option<Instant>,
    /// Сколько файлов подряд не заиграло.
    failed: usize,
    tags: HashMap<PathBuf, Tags>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.halt();
    }
}

impl Player {
    pub fn new(bin: PathBuf, tx: UnboundedSender<Msg>, list: Vec<PathBuf>, at: usize, volume: u8, repeat: Repeat) -> Player {
        Player { bin, tx, list, at, paused: false, volume, repeat, kid: None, gen: 0, pos: Arc::default(), restart: None, failed: 0, tags: HashMap::new() }
    }

    pub fn song(&self) -> &Path {
        &self.list[self.at]
    }

    pub fn secs(&self) -> f64 {
        self.pos.load(Relaxed) as f64 / 1000.0
    }

    fn total(&self) -> f64 {
        self.tags.get(self.song()).map_or(0.0, |t| t.secs)
    }

    /// Идёт ли время.
    pub fn running(&self) -> bool {
        !self.paused
    }

    /// Скоро перезапуск: ждать секунду до следующего кадра нельзя.
    pub fn settling(&self) -> bool {
        self.restart.is_some()
    }

    fn halt(&mut self) {
        self.gen += 1;
        // опоздавшая строка старого процесса не должна сдвинуть новую позицию
        self.pos = Arc::new(AtomicU64::new(self.pos.load(Relaxed)));
        if let Some(mut k) = self.kid.take() {
            let _ = k.kill();
            let _ = k.wait();
        }
    }

    fn go_to(&mut self, secs: f64) {
        self.pos.store((secs.max(0.0) * 1000.0) as u64, Relaxed);
    }

    /// Запускает текущую песню с текущей секунды.
    pub fn start(&mut self) {
        self.halt();
        self.restart = None;
        self.paused = false;
        let mut c = Command::new(&self.bin);
        c.args(["-v", "error", "-stats", "-nodisp", "-autoexit", "-vn", "-sn", "-volume"]).arg(self.volume.to_string());
        let from = self.secs();
        if from > 0.0 {
            c.arg("-ss").arg(format!("{from:.3}"));
        }
        c.arg(self.song()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        // Ctrl+C во внешней программе музыку не касается
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x200); // CREATE_NEW_PROCESS_GROUP
        let (gen, tx, pos) = (self.gen, self.tx.clone(), self.pos.clone());
        let mut kid = match c.spawn() {
            Ok(k) => k,
            Err(e) => {
                let _ = tx.send(Msg::SongEnd { gen, played: false, why: e.to_string() });
                return;
            }
        };
        let mut out = kid.stderr.take().expect("stderr is piped");
        self.kid = Some(kid);
        std::thread::spawn(move || {
            // играл ли звук: код завершения у ffplay и при ошибке нулевой
            let (mut played, mut why, mut line, mut buf) = (from > 0.0, String::new(), vec![], [0u8; 4096]);
            while let Ok(n @ 1..) = out.read(&mut buf) {
                for b in &buf[..n] {
                    if !matches!(b, b'\r' | b'\n') {
                        if line.len() < 1000 {
                            line.push(*b);
                        }
                        continue;
                    }
                    let s = String::from_utf8_lossy(&line).trim().to_string();
                    line.clear();
                    match status(&s) {
                        Some(Some(t)) => {
                            played = true;
                            pos.store((t * 1000.0) as u64, Relaxed);
                        }
                        Some(None) => {}
                        None if !s.is_empty() => why = s,
                        None => {}
                    }
                }
            }
            let _ = tx.send(Msg::SongEnd { gen, played, why });
        });
    }

    pub fn pause(&mut self) {
        if self.paused {
            self.start();
        } else {
            self.halt();
            self.restart = None;
            self.paused = true;
        }
    }

    pub fn seek_to(&mut self, secs: f64) {
        let max = if self.total() > 0.0 { (self.total() - 1.0).max(0.0) } else { f64::MAX };
        self.halt();
        self.go_to(secs.min(max));
        if !self.paused {
            self.restart = Some(Instant::now() + SETTLE);
        }
    }

    fn louder(&mut self, by: i16) {
        self.volume = (self.volume as i16 + by).clamp(0, 100) as u8;
        if !self.paused {
            self.restart = Some(Instant::now() + SETTLE);
        }
    }

    /// Переход к песне `at`; на паузе тоже начинает играть.
    fn jump(&mut self, at: usize) {
        self.halt();
        self.at = at;
        self.go_to(0.0);
        self.start();
    }

    /// Следующая песня. `false` — список закончился.
    pub fn next(&mut self, by_itself: bool) -> bool {
        let to = match self.repeat {
            Repeat::Song if by_itself => self.at,
            _ if self.at + 1 < self.list.len() => self.at + 1,
            Repeat::Off if by_itself => return false,
            _ => 0,
        };
        self.jump(to);
        true
    }

    pub fn prev(&mut self) {
        let to = if self.secs() > 3.0 { self.at } else { self.at.checked_sub(1).unwrap_or(self.list.len() - 1) };
        self.jump(to);
    }

    /// Какая песня будет следующей сама.
    fn upcoming(&self) -> Option<usize> {
        match self.repeat {
            Repeat::Song => Some(self.at),
            _ if self.at + 1 < self.list.len() => Some(self.at + 1),
            Repeat::Folder => Some(0),
            Repeat::Off => None,
        }
    }

    fn name(&self, i: usize) -> String {
        let p = &self.list[i];
        match self.tags.get(p) {
            Some(t) if !t.title.is_empty() && !t.artist.is_empty() => format!("{} — {}", t.artist, t.title),
            Some(t) if !t.title.is_empty() => t.title.clone(),
            _ => clean(&p.file_name().unwrap_or_default().to_string_lossy()),
        }
    }

    /// Песня закончилась или не заиграла. `Err` — почему пора остановиться.
    fn ended(&mut self, played: bool, why: &str) -> Result<bool, String> {
        self.halt();
        self.failed = if played { 0 } else { self.failed + 1 };
        // одна испорченная песня не мешает остальным, а если не играет ничего, дело в звуке
        if self.failed >= self.list.len().min(3) {
            return Err(why.to_string());
        }
        if !played && self.repeat == Repeat::Song {
            return Err(why.to_string());
        }
        Ok(self.next(true))
    }
}

/// Места полоски, по которым щёлкают.
#[derive(Default, Clone)]
pub struct Spots {
    pub all: Rect,
    line: Rect,
    volume: Rect,
    buttons: Vec<(Rect, Do)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    Prev,
    Pause,
    Next,
    Repeat,
    Song,
}

impl App {
    /// `Enter` на песне. `false` — пусть откроет внешняя программа.
    pub fn play(&mut self, p: &Path) -> bool {
        if !self.set.config.play_music || !is_music(p) {
            return false;
        }
        // своё правило в open.toml важнее
        let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let mime = mime_guess::from_path(p).first_raw().unwrap_or("");
        if self.set.open.rules.iter().any(|r| r.matches(&ext, mime)) {
            return false;
        }
        if self.player.as_ref().is_some_and(|x| x.song() == p) {
            self.player_do(Do::Pause);
            return true;
        }
        let Some(bin) = proc::which("ffplay") else {
            self.say(tr!("чтобы играть музыку прямо здесь, установите ffmpeg вместе с ffplay", "to play music right here, install ffmpeg with ffplay"));
            return false;
        };
        let pn = self.panel();
        let list: Vec<PathBuf> = pn.view.iter().map(|i| &pn.entries[*i]).filter(|e| !e.is_dir && !e.broken && is_music(&e.path)).map(|e| e.path.clone()).collect();
        let (list, at) = match list.iter().position(|x| x == p) {
            Some(i) => (list, i),
            None => (vec![p.to_path_buf()], 0),
        };
        let l = &self.set.layout;
        let mut x = Player::new(bin, self.tx.clone(), list, at, l.volume.unwrap_or(80).min(100), Repeat::from_key(&l.repeat));
        if let Some(old) = self.player.take() {
            x.tags = old.tags.clone();
        }
        x.start();
        self.player = Some(x);
        self.read_songs();
        if ["SSH_CONNECTION", "SSH_TTY"].iter().any(|k| std::env::var_os(k).is_some()) {
            self.say(trf!("звук идёт на том компьютере, где запущен easy-tui: {}", "the sound comes from the computer easy-tui runs on: {}", crate::HOST.get().map_or("ssh", |h| h.as_str())));
        }
        true
    }

    /// Подписи текущей и следующей песни.
    fn read_songs(&mut self) {
        let Some(x) = &mut self.player else { return };
        let want: Vec<PathBuf> = [Some(x.at), x.upcoming()].into_iter().flatten().map(|i| x.list[i].clone()).filter(|p| !x.tags.contains_key(p)).collect();
        x.tags.extend(want.iter().map(|p| (p.clone(), Tags::default())));
        for p in want {
            self.bg(move |tx| {
                if let Some(t) = tags(&p) {
                    let _ = tx.send(Msg::Song(p, t));
                }
            });
        }
    }

    pub fn on_song(&mut self, p: PathBuf, t: Tags) {
        if let Some(x) = &mut self.player {
            x.tags.insert(p, t);
        }
    }

    pub fn on_song_end(&mut self, gen: u64, played: bool, why: &str) {
        let Some(x) = self.player.as_mut().filter(|x| x.gen == gen) else { return };
        let name = x.name(x.at);
        match x.ended(played, why) {
            Ok(true) => {
                if !played {
                    self.err(trf!("не играется: {name}", "cannot play: {name}"));
                }
                self.read_songs();
            }
            Ok(false) => self.stop_music(),
            Err(e) => {
                self.stop_music();
                let e = if e.contains("audio open failed") { tr!("на этом компьютере нет звукового устройства", "this computer has no sound device").into() } else { clean(&e) };
                self.err(trf!("не играется: {name}. {e}", "cannot play: {name}. {e}"));
            }
        }
    }

    pub fn stop_music(&mut self) {
        let Some(x) = self.player.take() else { return };
        self.keep_sound(x.volume, x.repeat);
        if self.focus == Focus::Player {
            self.focus = Focus::Files;
        }
    }

    /// Музыку с извлекаемого диска надо остановить, иначе он занят.
    pub fn stop_music_on(&mut self, mounts: &[PathBuf]) {
        if self.player.as_ref().is_some_and(|x| mounts.iter().any(|m| x.song().starts_with(m))) {
            self.stop_music();
        }
    }

    fn keep_sound(&mut self, volume: u8, repeat: Repeat) {
        let l = &mut self.set.layout;
        if l.volume != Some(volume) || l.repeat != repeat.key() {
            (l.volume, l.repeat) = (Some(volume), repeat.key().into());
            // громкость не так важна, чтобы из-за неё показывать ошибку
            let _ = easy_tui_core::config::save_layout(&self.set.dir, &self.set.layout);
        }
    }

    /// Каждый кадр: пора ли перезапустить после перемотки.
    pub fn poll_music(&mut self) {
        let Some(x) = &mut self.player else { return };
        if x.restart.is_some_and(|t| t <= Instant::now()) {
            x.start();
            let (v, r) = (x.volume, x.repeat);
            self.keep_sound(v, r);
        }
    }

    fn player_do(&mut self, d: Do) {
        let Some(x) = &mut self.player else { return };
        match d {
            Do::Prev => x.prev(),
            Do::Next => _ = x.next(false),
            Do::Pause => x.pause(),
            Do::Repeat => x.repeat = x.repeat.next(),
            Do::Song => {
                let p = x.song().to_path_buf();
                self.focus = Focus::Files;
                if let Some(d) = p.parent() {
                    self.cd(d.to_path_buf(), Some(p.clone()));
                }
                return;
            }
        }
        self.read_songs();
    }

    /// Клавиши, которые действуют из любого окна.
    pub fn music_action(&mut self, a: Action) {
        if self.player.is_none() {
            return self.say(tr!("музыка не играет: нажмите Enter на песне", "nothing is playing: press Enter on a song"));
        }
        match a {
            Action::PlayPause => self.player_do(Do::Pause),
            Action::NextSong => self.player_do(Do::Next),
            Action::PrevSong => self.player_do(Do::Prev),
            _ if self.focus == Focus::Player => self.focus = Focus::Files,
            _ => self.focus = Focus::Player,
        }
    }

    /// Клавиши, когда выбрана полоска плеера. `false` — действие не отсюда.
    pub fn player_action(&mut self, a: Action) -> bool {
        let Some(x) = &mut self.player else {
            self.focus = Focus::Files;
            return false;
        };
        match a {
            Action::Toggle => self.player_do(Do::Pause),
            Action::Parent => x.seek_to(x.secs() - 10.0),
            Action::EnterDir => x.seek_to(x.secs() + 10.0),
            Action::PageUp => x.seek_to(x.secs() - 60.0),
            Action::PageDown => x.seek_to(x.secs() + 60.0),
            Action::Top => x.seek_to(0.0),
            Action::Up => x.louder(5),
            Action::Down => x.louder(-5),
            Action::SearchNext => self.player_do(Do::Next),
            Action::SearchPrev => self.player_do(Do::Prev),
            Action::Rename => self.player_do(Do::Repeat),
            Action::Open => self.player_do(Do::Song),
            Action::Trash | Action::Delete => self.stop_music(),
            Action::Cancel => self.focus = Focus::Files,
            _ => return false,
        }
        true
    }

    pub fn press_player(&mut self, at: Position) {
        let s = self.areas.player.clone();
        self.focus = Focus::Player;
        if s.line.contains(at) {
            let Some(x) = self.player.as_mut().filter(|x| x.total() > 0.0) else { return };
            let part = (at.x - s.line.x) as f64 / s.line.width.saturating_sub(1).max(1) as f64;
            x.seek_to(x.total() * part);
        } else if let Some((_, d)) = s.buttons.iter().find(|b| b.0.contains(at)) {
            self.player_do(*d);
        }
    }

    /// Колесо мыши: над линией — перемотка, над остальным — громкость.
    pub fn wheel_player(&mut self, at: Position, down: bool) {
        let line = self.areas.player.line.contains(at);
        let Some(x) = &mut self.player else { return };
        match (line, down) {
            (true, _) => x.seek_to(x.secs() + if down { -5.0 } else { 5.0 }),
            (_, true) => x.louder(-5),
            _ => x.louder(5),
        }
    }
}

/// Сколько строк занимает полоска.
pub fn height(a: &App, full: Rect) -> u16 {
    match &a.player {
        None => 0,
        _ if full.height < 8 => 0,
        _ if full.width < 80 || full.height < 20 => 1,
        _ => 2,
    }
}

pub fn draw(f: &mut Frame, a: &mut App, r: Rect) {
    let Some(x) = &a.player else { return };
    let (p, ic, on) = (&a.pal, a.icons, a.focus == Focus::Player);
    let bg = if on { p.cursor } else { p.panel };
    f.render_widget(Block::new().style(Style::new().bg(bg).fg(p.fg)), r);
    let st = |c: Color| Style::new().fg(c).bg(bg);
    let two = r.height > 1;
    let mut s = Spots { all: r, ..Default::default() };
    let w = r.width as usize;
    // справа: значок, время, линия, длина, громкость
    let (now, total) = (x.secs(), x.total());
    let longest = clock(total.max(now)).width();
    let state = if x.paused { ic.pick("\u{f04c}", "‖", "=") } else { ic.pick("\u{f04b}", "▶", ">") };
    let time = format!("{:>longest$}", clock(now));
    let end = if total > 0.0 { format!("{:<longest$}", clock(total)) } else { " ".repeat(longest) };
    let sound = format!("{} {:>3}%", if x.volume == 0 { ic.pick("\u{f026}", "×", "x") } else { ic.pick("\u{f028}", "♫", "vol") }, x.volume);
    let fixed = state.width() + 1 + longest + 1 + 1 + longest + 2 + sound.width() + 1;
    let count = format!("{}/{}", x.at + 1, x.list.len());
    let extra = if two { 0 } else { count.width() + 2 };
    let line_w = if w > fixed + extra + 18 + 8 { ((w - fixed - extra) / 2).min(60) } else { 0 };
    let right = fixed + extra + line_w;
    let left = w.saturating_sub(right);
    let mark = ic.pick("\u{f001}", "♪", "~");
    let name = fit(&format!(" {mark} {}", x.name(x.at)), left.saturating_sub(1));
    let full = if total > 0.0 { ((now / total).clamp(0.0, 1.0) * line_w.saturating_sub(1) as f64).round() as usize } else { 0 };
    let (done, knob, rest) = (ic.pick("━", "━", "="), ic.pick("●", "●", "O"), ic.pick("─", "─", "-"));
    let mut top = vec![
        Span::styled(name, st(if on { p.yellow } else { p.fg }).add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {state} "), st(if x.paused { p.yellow } else { p.green })),
        Span::styled(format!("{time} "), st(p.fg)),
    ];
    for i in 0..line_w {
        let c = lerp(p.progress_grad, i as f32 / line_w.max(2) as f32);
        top.push(match i.cmp(&full) {
            std::cmp::Ordering::Less => Span::styled(done, st(c)),
            std::cmp::Ordering::Equal => Span::styled(knob, st(p.yellow)),
            _ => Span::styled(rest, st(p.border)),
        });
    }
    top.push(Span::styled(format!(" {end}"), st(p.muted)));
    top.push(Span::styled(format!("  {sound}"), st(p.aqua)));
    if !two {
        top.push(Span::styled(format!("  {count}"), st(p.muted)));
    }
    let cell = |x: usize, y: u16, w: usize| Rect { x: r.x + x as u16, y: r.y + y, width: w as u16, height: 1 }.intersection(r);
    let play = left + state.width() + 1;
    s.buttons = vec![(cell(0, 0, left), Do::Song), (cell(left, 0, state.width() + 1), Do::Pause)];
    s.line = cell(play + longest + 1, 0, line_w);
    s.volume = cell(play + longest + 1 + line_w + 1 + longest + 2, 0, sound.width());
    f.render_widget(Line::from(top), Rect { height: 1, ..r });
    if two {
        let next = match x.upcoming() {
            Some(i) if x.list.len() > 1 => trf!("   дальше: {}", "   next: {}", x.name(i)),
            _ => String::new(),
        };
        let mut low = vec![Span::styled(fit(&next, left), st(p.muted))];
        let mut at = left;
        let pause = if x.paused { ic.pick("\u{f04b}", "▶", ">") } else { ic.pick("\u{f04c}", "‖", "||") };
        for (icon, d) in [(ic.pick("\u{f048}", "«", "<<"), Do::Prev), (pause, Do::Pause), (ic.pick("\u{f051}", "»", ">>"), Do::Next)] {
            let t = format!(" {icon}  ");
            s.buttons.push((cell(at, 1, t.width() - 1), d));
            at += t.width();
            low.push(Span::styled(t, st(p.fg)));
        }
        let rep = x.repeat.label();
        s.buttons.push((cell(at + 1, 1, rep.width()), Do::Repeat));
        low.push(Span::styled(format!(" {rep}"), st(p.muted)));
        at += 1 + rep.width();
        low.push(Span::styled(format!("{count:>0$}", w.saturating_sub(at + 1)), st(p.muted)));
        f.render_widget(Line::from(low), Rect { y: r.y + 1, height: 1, ..r });
    }
    a.areas.player = s;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_status_lines() {
        assert_eq!(status("  12.34 M-A:  0.000 fd=   0 aq=   21KB vq=    0KB sq=    0B"), Some(Some(12.34)));
        assert_eq!(status("    nan    :    nan fd=   0 aq=    0KB vq=    0KB sq=    0B"), Some(None));
        assert_eq!(status("x.mp3: Invalid data found when processing input"), None);
        assert_eq!([clock(0.9), clock(65.0), clock(3725.0), clock(-1.0)], ["0:00", "1:05", "1:02:05", "0:00"]);
        assert!(is_music(Path::new("/a/Б.FLAC")) && !is_music(Path::new("/a/mp3")) && !is_music(Path::new("a.mp4")));
    }

    #[test]
    fn reads_tags_of_any_format() {
        let j = |s: &str| read_tags(&serde_json::from_str(s).unwrap());
        let mp3 = j(r#"{"streams":[{}],"format":{"duration":"250.5","tags":{"title":"T","artist":"A"}}}"#);
        assert_eq!(mp3, Tags { title: "T".into(), artist: "A".into(), secs: 250.5 });
        let opus = j(r#"{"streams":[{"tags":{"TITLE":" Песня ","ARTIST":""}}],"format":{"duration":"9"}}"#);
        assert_eq!(opus, Tags { title: "Песня".into(), artist: String::new(), secs: 9.0 });
        assert_eq!(j("{}"), Tags::default());
    }

    /// Вместо `ffplay` — сценарий, который печатает такие же строки и записывает, с чем его запустили.
    #[cfg(unix)]
    fn fake(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("ffplay");
        let log = dir.join("log");
        let body = format!(
            "#!/bin/sh\necho \"$*\" >>'{}'\nfor f; do :; done\nt=0; while [ $# -gt 1 ]; do [ \"$1\" = -ss ] && t=${{2%.*}}; shift; done\n\
             case $f in *bad*) echo 'bad: Invalid data' >&2; exit 0;; esac\n\
             printf '    nan    :    nan fd=   0 aq=    0KB\\r' >&2\nfor i in 1 2 3; do sleep 0.1; printf '%7.2f M-A:  0.000 fd=   0 aq=   21KB\\r' $((t + i)) >&2; done\n\
             case $f in *long*) exec sleep 30;; esac\n",
            log.display()
        );
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    fn wait(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) -> (u64, bool, String) {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            match rx.try_recv() {
                Ok(Msg::SongEnd { gen, played, why }) => return (gen, played, why),
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("ffplay did not finish");
    }

    #[cfg(unix)]
    #[test]
    fn plays_a_list_skips_bad_files_and_seeks() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let list: Vec<PathBuf> = ["a.mp3", "bad.mp3", "long.mp3"].iter().map(|n| d.path().join(n)).collect();
        let mut x = Player::new(fake(d.path()), tx, list, 0, 70, Repeat::Off);
        x.start();
        let (gen, played, _) = wait(&mut rx);
        assert!(gen == x.gen && played && x.secs() == 3.0);
        assert_eq!(x.ended(played, ""), Ok(true));
        assert_eq!((x.at, x.secs()), (1, 0.0));
        let (_, played, why) = wait(&mut rx);
        assert!(!played && why.contains("Invalid data"));
        assert_eq!(x.ended(played, &why), Ok(true), "испорченная песня пропускается");
        assert_eq!(x.at, 2);

        // пауза запоминает место, продолжение начинает с него
        let until = Instant::now() + Duration::from_secs(5);
        while x.secs() < 3.0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let old = x.gen;
        x.pause();
        assert!(x.paused && x.kid.is_none() && x.secs() == 3.0);
        let (gen, ..) = wait(&mut rx);
        assert!(gen == old && gen != x.gen, "конец остановленной песни не считается");
        x.seek_to(40.0);
        assert!(x.paused && x.restart.is_none() && x.secs() == 40.0);
        x.pause();
        assert!(!x.paused);
        x.louder(50);
        assert!(x.settling() && x.volume == 100);
        std::thread::sleep(Duration::from_millis(100));
        let log = std::fs::read_to_string(d.path().join("log")).unwrap();
        assert!(log.contains("-volume 70 ") && log.lines().last().unwrap().contains("-ss 40.000"), "{log}");
        assert!(!x.next(true), "без повтора список заканчивается");
        x.repeat = Repeat::Folder;
        assert!(x.next(true) && x.at == 0);
        x.halt();
    }

    #[cfg(unix)]
    #[test]
    fn gives_up_when_nothing_plays() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let list: Vec<PathBuf> = (0..9).map(|i| d.path().join(format!("bad{i}.mp3"))).collect();
        let mut x = Player::new(fake(d.path()), tx, list, 0, 70, Repeat::Folder);
        x.start();
        let mut tries = 0;
        let e = loop {
            let (_, played, why) = wait(&mut rx);
            tries += 1;
            if let Err(e) = x.ended(played, &why) {
                break e;
            }
        };
        assert!(tries == 3 && e.contains("Invalid data"), "{tries} {e}");
    }
}
