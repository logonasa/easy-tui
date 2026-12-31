//! Окно преобразования (`i v`): что сделать с видео, фото или звуком и сколько это займёт.
use crate::app::{App, Modal, Msg};
use crate::icons::Icons;
use crate::markdown::fit;
use crate::preview::clean;
use crate::theme::lerp;
use crate::ui::{popup, put, short_path, SPIN};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::convert::{self, Goal, Info, Media, Options};
use easy_tui_core::entry::human_size;
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::tasks::Job;
use easy_tui_core::{tr, trf, CancellationToken};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::PathBuf;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

pub struct Convert {
    pub gen: u64,
    kind: Media,
    files: Vec<(PathBuf, Info)>,
    /// Не того вида или не читаются.
    skipped: usize,
    pub busy: bool,
    opt: Options,
    field: usize,
    guess: Option<Result<u64, String>>,
    /// Номер расчёта: ответ на прежние настройки не нужен.
    turn: u64,
    all: CancellationToken,
    now: CancellationToken,
    error: Option<String>,
    body: Rect,
}

impl Drop for Convert {
    fn drop(&mut self) {
        self.all.cancel();
    }
}

pub enum Load {
    Files(Vec<(PathBuf, Info)>, Option<String>),
    Guess(u64, Result<u64, String>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Field {
    Goal,
    Quality,
    Size,
    Keep,
}

fn goals(k: Media) -> &'static [Goal] {
    match k {
        Media::Video => &[Goal::Shrink, Goal::Mp3, Goal::Track],
        Media::Photo => &[Goal::Jpg, Goal::Png],
        Media::Sound => &[Goal::Mp3],
    }
}

fn fields(g: Goal) -> &'static [Field] {
    match g {
        Goal::Shrink | Goal::Jpg => &[Field::Goal, Field::Quality, Field::Size, Field::Keep],
        Goal::Png => &[Field::Goal, Field::Size, Field::Keep],
        Goal::Mp3 => &[Field::Goal, Field::Quality],
        Goal::Track => &[Field::Goal],
    }
}

/// Размеры кадра на выбор: увеличивать нечего, поэтому только меньшие.
fn sizes(g: Goal, files: &[(PathBuf, Info)]) -> Vec<u32> {
    let (all, side): (&[u32], fn(&Info) -> u32) = match g {
        Goal::Shrink => (&[2160, 1440, 1080, 720, 480], |i| i.width.min(i.height)),
        _ => (&[4000, 2560, 1920, 1280], |i| i.width.max(i.height)),
    };
    let most = files.iter().map(|f| side(&f.1)).max().unwrap_or(0);
    // у HEIC размер заранее не известен
    let unknown = files.iter().any(|f| side(&f.1) == 0);
    std::iter::once(0).chain(all.iter().copied().filter(|n| unknown || *n < most)).collect()
}

fn lasts(secs: f64) -> String {
    crate::tasks_ui::lasts(Duration::from_secs_f64(secs.max(0.0)))
}

impl Convert {
    fn field(&self) -> Field {
        let f = fields(self.opt.goal);
        f[self.field.min(f.len() - 1)]
    }

    fn label(&self, f: Field) -> &'static str {
        match f {
            Field::Goal if self.kind == Media::Photo => tr!("Формат", "Format"),
            Field::Goal => tr!("Что сделать", "Action"),
            Field::Quality => tr!("Качество", "Quality"),
            Field::Size if self.kind == Media::Photo => tr!("Размер", "Size"),
            Field::Size => tr!("Размер кадра", "Frame size"),
            Field::Keep if self.kind == Media::Photo => tr!("Дата и место", "Date and place"),
            Field::Keep => tr!("Звук", "Sound"),
        }
    }

    fn value(&self, f: Field) -> String {
        match f {
            Field::Goal => match self.opt.goal {
                Goal::Shrink => tr!("Сжать видео (MP4)", "Shrink video (MP4)"),
                Goal::Mp3 if self.kind == Media::Sound => "MP3",
                Goal::Mp3 => tr!("Вытащить звук в MP3", "Extract sound to MP3"),
                Goal::Track => tr!("Вытащить звук без потерь", "Extract sound losslessly"),
                Goal::Jpg => "JPG",
                Goal::Png => tr!("PNG, без потерь", "PNG, lossless"),
            }
            .into(),
            Field::Quality => [tr!("Отличное", "Best"), tr!("Хорошее", "Good"), tr!("Поменьше размер", "Smaller file")][self.opt.quality.min(2)].into(),
            Field::Size if self.opt.size == 0 => tr!("Как есть", "Same as now").into(),
            Field::Size if self.opt.goal == Goal::Shrink => format!("{}p", self.opt.size),
            Field::Size => trf!("до {} точек", "up to {} px", self.opt.size),
            Field::Keep if self.opt.keep => tr!("Оставить", "Keep").into(),
            Field::Keep => tr!("Убрать", "Remove").into(),
        }
    }

    fn change(&mut self, back: bool) {
        fn next<T: Copy + PartialEq>(v: &[T], now: T, back: bool) -> T {
            let i = v.iter().position(|x| *x == now).unwrap_or(0);
            v[if back { i + v.len() - 1 } else { i + 1 } % v.len()]
        }
        match self.field() {
            Field::Goal => {
                self.opt.goal = next(goals(self.kind), self.opt.goal, back);
                self.opt.keep = true;
            }
            Field::Quality => self.opt.quality = next(&[0, 1, 2], self.opt.quality, back),
            Field::Size => self.opt.size = next(&sizes(self.opt.goal, &self.files), self.opt.size, back),
            Field::Keep => self.opt.keep = !self.opt.keep,
        }
    }

    fn total(&self) -> u64 {
        self.files.iter().map(|f| f.1.size).sum()
    }

    fn about(&self) -> String {
        let secs: f64 = self.files.iter().map(|f| f.1.secs).sum();
        let mut v = vec![];
        match self.files.as_slice() {
            [(_, i)] if i.width > 0 => v.push(format!("{}×{}", i.width, i.height)),
            [_] => {}
            f => v.push(trf!("файлов: {}", "files: {}", f.len())),
        }
        if secs > 0.0 {
            v.push(lasts(secs));
        }
        v.push(human_size(self.total()));
        trf!("сейчас: {}", "now: {}", v.join(", "))
    }
}

impl App {
    pub fn open_convert(&mut self) {
        let mut v: Vec<PathBuf> = self.panel().targets();
        // среди разных файлов берём те, которых больше
        let count = |k| v.iter().filter(|p| convert::media(p) == Some(k) && p.is_file()).count();
        let kind = [Media::Sound, Media::Photo, Media::Video].into_iter().max_by_key(|k| count(*k)).filter(|k| count(*k) > 0);
        let Some(kind) = kind else {
            return self.err(tr!("здесь нечего преобразовать: выберите видео, фото или звук", "nothing to convert here: select video, photos or audio"));
        };
        let before = v.len();
        v.retain(|p| convert::media(p) == Some(kind) && p.is_file());
        self.gen += 1;
        let (gen, all) = (self.gen, CancellationToken::new());
        let goal = goals(kind)[0];
        self.modal = Some(Modal::Convert(Box::new(Convert {
            gen,
            kind,
            files: vec![],
            skipped: before - v.len(),
            busy: true,
            opt: Options { goal, quality: 1, size: 0, keep: true },
            field: 0,
            guess: None,
            turn: 0,
            now: all.child_token(),
            all: all.clone(),
            error: None,
            body: Rect::default(),
        })));
        self.bg(move |tx| {
            let (mut out, mut bad) = (vec![], None);
            for p in v {
                match convert::probe(&p, &all) {
                    Ok(i) => out.push((p, i)),
                    Err(e) => bad = Some(format!("{e:#}")),
                }
                if all.is_cancelled() {
                    return;
                }
            }
            let _ = tx.send(Msg::Convert(gen, Load::Files(out, bad)));
        });
    }

    pub fn on_convert(&mut self, gen: u64, l: Load) {
        let Some(Modal::Convert(c)) = &mut self.modal else { return };
        if c.gen != gen {
            return;
        }
        match l {
            Load::Files(v, bad) => {
                c.files = v;
                if c.files.is_empty() {
                    c.busy = false;
                    c.error = bad;
                    return;
                }
                c.skipped += usize::from(bad.is_some());
                // большое видео по умолчанию уменьшаем до 1080p
                if c.opt.goal == Goal::Shrink && sizes(Goal::Shrink, &c.files).contains(&1080) {
                    c.opt.size = 1080;
                }
                let mut c = match self.modal.take() {
                    Some(Modal::Convert(c)) => c,
                    _ => return,
                };
                self.guess(&mut c);
                self.modal = Some(Modal::Convert(c));
            }
            Load::Guess(turn, r) if turn == c.turn => {
                c.busy = false;
                c.guess = Some(r);
            }
            Load::Guess(..) => {}
        }
    }

    /// Считает будущий размер заново.
    fn guess(&mut self, c: &mut Convert) {
        c.now.cancel();
        c.now = c.all.child_token();
        c.turn += 1;
        (c.busy, c.guess) = (true, None);
        let (gen, turn, files, opt, stop) = (c.gen, c.turn, c.files.clone(), c.opt, c.now.clone());
        self.bg(move |tx| {
            // пока листают настройки, считать рано
            std::thread::sleep(Duration::from_millis(250));
            if stop.is_cancelled() {
                return;
            }
            let r = convert::estimate(&files, &opt, &stop).map_err(|e| format!("{e:#}"));
            if !stop.is_cancelled() {
                let _ = tx.send(Msg::Convert(gen, Load::Guess(turn, r)));
            }
        });
    }

    /// `false` — окно закрыть.
    pub fn convert_key(&mut self, c: &mut Convert, k: Key) -> bool {
        let n = fields(c.opt.goal).len();
        match k.code {
            Code::Esc | Code::Char('q') => return false,
            _ if c.files.is_empty() => {}
            Code::Up | Code::Char('k') => c.field = (c.field + n - 1) % n,
            Code::Down | Code::Char('j') | Code::Tab => c.field = (c.field + 1) % n,
            Code::Left | Code::Right | Code::Char(' ' | 'h' | 'l') => {
                c.change(matches!(k.code, Code::Left | Code::Char('h')));
                self.guess(c);
            }
            Code::Enter => {
                let v: Vec<_> = c.files.iter().map(|f| f.0.clone()).collect();
                self.say(trf!("преобразую, файлов: {}. Ход — в Processes", "converting, files: {}. See Processes", v.len()));
                self.pm().sel.clear();
                self.submit(Job::Convert(v, c.opt));
                return false;
            }
            _ => {}
        }
        true
    }

    pub fn convert_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Convert(mut c)) = self.modal.take_if(|m| matches!(m, Modal::Convert(_))) else { return };
        if k == MouseEventKind::Down(MouseButton::Left) && c.body.contains(at) && !c.files.is_empty() {
            c.field = (at.y - c.body.y) as usize;
            // по стрелке слева — назад, по остальному — вперёд
            if at.x >= c.body.x + LABEL {
                c.change(at.x < c.body.x + LABEL + 2);
                self.guess(&mut c);
            }
        }
        self.modal = Some(Modal::Convert(c));
    }
}

const LABEL: u16 = 16;

pub fn draw(f: &mut Frame, a: &App, area: Rect, c: &mut Convert) {
    let p = &a.pal;
    let ascii = a.icons == Icons::Ascii;
    let title = match c.files.as_slice() {
        [(x, _)] => trf!("Преобразовать: {}", "Convert: {}", clean(&x.file_name().unwrap_or_default().to_string_lossy())),
        _ => tr!("Преобразовать", "Convert").into(),
    };
    let keys = tr!("Enter начать · ↑↓ ←→ выбрать · Esc", "Enter to start · ↑↓ ←→ to choose · Esc");
    let r = popup(f, area, 66, 12, &title, keys, p);
    let (w, muted) = (r.width as usize, Style::new().fg(p.muted));
    let fields = fields(c.opt.goal);
    c.body = Rect { y: r.y + 2, height: fields.len() as u16, ..r }.intersection(r);
    if c.files.is_empty() {
        let (s, st) = match &c.error {
            Some(e) => (clean(e), Style::new().fg(p.red)),
            None => (format!("{} {}", tr!("смотрю, что внутри", "looking inside"), SPIN[a.anim % 8]), muted),
        };
        for (i, l) in crate::preview::wrap(Line::raw(s), w, 0).into_iter().enumerate() {
            put(f, r, i, l.style(st));
        }
        return;
    }
    let skipped = if c.skipped > 0 { trf!("   пропущу: {}", "   skipping: {}", c.skipped) } else { String::new() };
    put(f, r, 0, Line::from(vec![Span::raw(c.about()), Span::styled(skipped, Style::new().fg(p.orange))]));
    let (l, g) = if ascii { ("<", ">") } else { ("◂", "▸") };
    for (i, x) in fields.iter().enumerate() {
        let on = i == c.field.min(fields.len() - 1);
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        put(f, r, 2 + i, Line::from(vec![
            Span::styled(fit(c.label(*x), LABEL as usize), bg.fg(if on { p.yellow } else { p.muted })),
            Span::styled(format!("{l} "), bg.fg(p.orange)),
            Span::styled(c.value(*x), bg.fg(p.fg).add_modifier(if on { Modifier::BOLD } else { Modifier::empty() })),
            Span::styled(format!(" {g}"), bg.fg(p.orange)),
        ]));
    }
    let line = match &c.guess {
        None => Line::styled(trf!("прикидываю размер {}", "estimating the size {}", SPIN[a.anim % 8]), muted),
        Some(Err(e)) => {
            let v = crate::preview::wrap(Line::raw(clean(e.lines().next().unwrap_or(""))), w, 0);
            for (i, l) in v.into_iter().enumerate() {
                put(f, r, 7 + i, l.style(Style::new().fg(p.red)));
            }
            return;
        }
        // у звука без указанного битрейта размер заранее не узнать
        Some(Ok(0)) => Line::styled(tr!("размер заранее не известен", "the size is not known in advance"), muted),
        Some(Ok(n)) => {
            let pct = *n as f64 * 100.0 / c.total().max(1) as f64;
            let head = trf!("станет примерно {}  ", "will be about {}  ", human_size(*n));
            let tail = format!("  {pct:.0}%");
            let bw = w.saturating_sub(head.width() + tail.width() + 2).min(22);
            let full = ((pct / 100.0 * bw as f64).ceil() as usize).min(bw);
            let (on, off) = if ascii { ("#", ".") } else { ("█", "░") };
            let mut v = vec![Span::raw(head), Span::raw("[")];
            v.extend((0..bw).map(|x| if x < full { Span::styled(on, Style::new().fg(lerp(p.progress_grad, x as f32 / bw as f32))) } else { Span::styled(off, Style::new().fg(p.border)) }));
            v.push(Span::raw("]"));
            // стало больше, чем было: сжимать незачем
            v.push(Span::styled(tail, Style::new().fg(if pct >= 100.0 { p.orange } else { p.green })));
            Line::from(v)
        }
    };
    put(f, r, 7, line);
    let (x, i) = &c.files[0];
    let (dir, name) = convert::target(x, c.files.len() > 1, &c.opt, i);
    let place = if dir != x.parent().unwrap_or(&dir) {
        trf!("положу в папку: {}/", "into the folder: {}/", dir.file_name().unwrap_or_default().to_string_lossy())
    } else if c.files.len() > 1 {
        trf!("положу рядом: {} и другие", "next to the originals: {} and others", clean(&name))
    } else {
        trf!("положу рядом: {}", "next to the original: {}", clean(&name))
    };
    put(f, r, 8, Line::styled(short_path(&place, w), muted));
    put(f, r, 9, Line::styled(if c.files.len() > 1 { tr!("оригиналы останутся", "the originals stay") } else { tr!("оригинал останется", "the original stays") }, muted));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(width: u32, height: u32) -> (PathBuf, Info) {
        (PathBuf::from("a"), Info { size: 1000, width, height, ..Default::default() })
    }

    #[test]
    fn offers_only_smaller_sizes() {
        assert_eq!(sizes(Goal::Shrink, &[info(2160, 3840)]), [0, 1440, 1080, 720, 480]);
        assert_eq!(sizes(Goal::Shrink, &[info(640, 360)]), [0]);
        assert_eq!(sizes(Goal::Jpg, &[info(3000, 2000), info(100, 100)]), [0, 2560, 1920, 1280]);
        assert_eq!(sizes(Goal::Jpg, &[info(0, 0)]).len(), 5);
    }

    #[test]
    fn walks_options() {
        let c = CancellationToken::new();
        let mut c = Convert { gen: 0, kind: Media::Video, files: vec![info(3840, 2160)], skipped: 0, busy: false, opt: Options { goal: Goal::Shrink, quality: 1, size: 0, keep: true },
            field: 2, guess: None, turn: 0, now: c.clone(), all: c, error: None, body: Rect::default() };
        c.change(true);
        assert_eq!(c.opt.size, 480);
        c.change(false);
        assert_eq!(c.opt.size, 0);
        c.field = 0;
        c.change(false);
        c.change(false);
        assert_eq!(c.opt.goal, Goal::Track);
        c.field = 3; // такого поля у этой цели нет
        assert_eq!(c.field(), Field::Goal);
    }
}
