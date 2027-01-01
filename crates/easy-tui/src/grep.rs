//! Окно поиска текста внутри файлов (`g r`): слева файлы и места в них, справа само место.
use crate::app::{App, Modal, Msg};
use crate::docs::Spot;
use crate::edit::Edit;
use crate::markdown::fit;
use crate::preview::clean;
use crate::search::{Found, Hit};
use crate::theme::Palette;
use crate::ui::{edit_line, popup, put, row, short_path, window, SPIN};
use crossterm::event::{MouseButton, MouseEventKind};
use easy_tui_core::keymap::{Code, Key};
use easy_tui_core::{tr, trf, CancellationToken};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// С какой ширины справа помещается найденное место.
const WIDE: u16 = 84;

pub struct Grep {
    pub edit: Edit,
    base: PathBuf,
    found: Vec<Found>,
    /// Файл и место в нём.
    sel: (usize, usize),
    /// Поиск ещё идёт.
    pub busy: bool,
    note: Option<String>,
    files: Arc<AtomicUsize>,
    /// Показаны ещё прежние строки: новый запрос пока ничего не дал.
    old: bool,
    /// Строки вокруг выбранной: файл, её номер и сами строки.
    near: Option<Near>,
    asking: bool,
    body: Rect,
    top: usize,
    cancel: CancellationToken,
    gen: u64,
}

pub type Near = (String, usize, Vec<(usize, String)>);

impl Drop for Grep {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Grep {
    fn hit(&self) -> Option<(&str, &Hit)> {
        let f = self.found.get(self.sel.0)?;
        Some((&f.path, f.hits.get(self.sel.1)?))
    }

    /// Строки списка: файл, а под выбранным файлом и места в нём.
    fn rows(&self) -> Vec<(usize, Option<usize>)> {
        let mut v = Vec::with_capacity(self.found.len());
        for (i, f) in self.found.iter().enumerate() {
            v.push((i, None));
            if i == self.sel.0 {
                v.extend((0..f.hits.len()).map(|h| (i, Some(h))));
            }
        }
        v
    }

    /// На `d` найденных мест вперёд или назад, через границы файлов.
    fn by(&mut self, d: isize) {
        for _ in 0..d.unsigned_abs() {
            let (f, h) = self.sel;
            self.sel = match d > 0 {
                true if self.found.get(f).is_some_and(|x| h + 1 < x.hits.len()) => (f, h + 1),
                true if f + 1 < self.found.len() => (f + 1, 0),
                false if h > 0 => (f, h - 1),
                false if f > 0 => (f - 1, self.found[f - 1].hits.len() - 1),
                _ => return,
            };
        }
    }

    fn file(&mut self, back: bool) {
        self.sel = match back {
            true if self.sel.1 > 0 => (self.sel.0, 0),
            true => (self.sel.0.saturating_sub(1), 0),
            false if self.sel.0 + 1 < self.found.len() => (self.sel.0 + 1, 0),
            false => self.sel,
        };
    }
}

impl App {
    /// Прошлый запрос подставлен и выделен: можно продолжить или сразу печатать новый.
    pub fn open_grep(&mut self) {
        let n = self.last_grep.chars().count();
        self.modal = Some(Modal::Grep(Box::new(Grep {
            edit: Edit::selected(&self.last_grep, n),
            base: self.cwd(),
            found: vec![],
            sel: (0, 0),
            busy: false,
            note: None,
            files: Default::default(),
            old: false,
            near: None,
            asking: false,
            body: Rect::default(),
            top: 0,
            cancel: CancellationToken::new(),
            gen: 0,
        })));
        self.start_grep(Duration::ZERO);
    }

    /// Начинает поиск заново. Пауза нужна, чтобы не искать на каждую букву.
    pub fn start_grep(&mut self, pause: Duration) {
        self.gen += 1;
        let gen = self.gen;
        let Some(Modal::Grep(g)) = &mut self.modal else { return };
        g.cancel.cancel();
        g.gen = gen;
        g.note = None;
        g.old = true;
        let q = g.edit.get();
        self.last_grep = q.clone();
        g.busy = !q.is_empty();
        if q.is_empty() {
            g.found.clear();
            g.sel = (0, 0);
            return;
        }
        g.cancel = CancellationToken::new();
        g.files = Default::default();
        let (base, cancel, files, tx) = (g.base.clone(), g.cancel.clone(), g.files.clone(), self.tx.clone());
        let (rt, docs) = (self.rt.clone(), self.docs.clone());
        self.rt.spawn(async move {
            tokio::time::sleep(pause).await;
            if cancel.is_cancelled() {
                return;
            }
            rt.spawn_blocking(move || {
                let note = crate::search::run(&base, &q, &cancel, &files, &docs, &|f| {
                    let _ = tx.send(Msg::Found(gen, f));
                });
                let _ = tx.send(Msg::FoundAll(gen, note));
            });
        });
    }

    /// Найденное в очередном файле или, если `f` пусто, конец поиска.
    pub fn on_found(&mut self, gen: u64, f: Option<Found>, note: Option<String>) {
        let Some(Modal::Grep(g)) = &mut self.modal else { return };
        if g.gen != gen {
            return;
        }
        if std::mem::take(&mut g.old) {
            g.found.clear();
            g.sel = (0, 0);
        }
        match f {
            Some(f) => g.found.push(f),
            None => (g.busy, g.note) = (false, note),
        }
        self.look_near();
    }

    /// Читает строки вокруг выбранной. При быстрой прокрутке промежуточные места пропускаются.
    fn look_near(&mut self) {
        let Some(Modal::Grep(g)) = &mut self.modal else { return };
        let Some((path, Spot::Line(n))) = g.hit().map(|(p, h)| (p.to_string(), h.place)) else { return };
        if g.asking || g.near.as_ref().is_some_and(|x| x.0 == path && x.1 == n) {
            return;
        }
        g.asking = true;
        let (gen, full, cancel) = (g.gen, g.base.join(&path), g.cancel.clone());
        self.bg(move |tx| {
            let v = crate::search::lines_near(&full, n, &cancel);
            let _ = tx.send(Msg::Near(gen, (path, n, v)));
        });
    }

    pub fn on_near(&mut self, gen: u64, n: Near) {
        if let Some(Modal::Grep(g)) = &mut self.modal {
            g.asking = false;
            // поиск начат заново: чтение могло оборваться на середине
            if g.gen == gen {
                g.near = Some(n);
            }
            self.look_near();
        }
    }

    /// `false` — окно закрыть.
    pub fn grep_key(&mut self, g: &mut Grep, raw: Key, k: Key) -> bool {
        match k.code {
            Code::Esc => return false,
            Code::Down => g.by(1),
            Code::Up => g.by(-1),
            Code::PageDown => g.by(10),
            Code::PageUp => g.by(-10),
            Code::Tab => g.file(k.shift),
            Code::Enter => return !self.go_to_hit(g),
            Code::Char('r') if k.ctrl => {
                self.open_replace(&g.edit.get());
                return false;
            }
            _ => {
                g.edit.key(raw);
            }
        }
        true
    }

    /// После клавиши: запрос изменился или выбрано другое место.
    pub fn grep_moved(&mut self, was: &str) {
        let Some(Modal::Grep(g)) = &self.modal else { return };
        if g.edit.get() != was {
            self.start_grep(Duration::from_millis(150));
        } else {
            self.look_near();
        }
    }

    fn go_to_hit(&mut self, g: &Grep) -> bool {
        // пока новый запрос ничего не нашёл, под курсором строка от прежнего
        let Some((path, h)) = g.hit().filter(|_| !g.old) else { return false };
        let p = g.base.join(path);
        if let Spot::Page(n) = h.place {
            self.page = (p.clone(), n - 1);
        }
        self.reveal = Some((p.clone(), h.place, false));
        self.jump(p);
        true
    }

    pub fn grep_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Grep(mut g)) = self.modal.take_if(|m| matches!(m, Modal::Grep(_))) else { return };
        match k {
            MouseEventKind::ScrollUp => g.by(-3),
            MouseEventKind::ScrollDown => g.by(3),
            MouseEventKind::Down(MouseButton::Left) if g.body.contains(at) => {
                if let Some((f, h)) = g.rows().get(g.top + (at.y - g.body.y) as usize).copied() {
                    let to = (f, h.unwrap_or(0));
                    // второй щелчок по тому же месту открывает его
                    if h.is_some() && g.sel == to && self.go_to_hit(&g) {
                        return;
                    }
                    g.sel = to;
                }
            }
            _ => {}
        }
        self.modal = Some(Modal::Grep(g));
        self.look_near();
    }
}

fn spot(p: Spot) -> String {
    match p {
        Spot::Line(n) => n.to_string(),
        Spot::Page(n) => trf!("стр. {n}", "p. {n}"),
        Spot::Slide(n, _) => trf!("слайд {n}", "slide {n}"),
        Spot::Para(n) => trf!("абз. {n}", "par. {n}"),
    }
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, x: &mut Grep) {
    let p = &a.pal;
    let w = area.width.saturating_sub(6).max(100);
    let n = x.files.load(Relaxed);
    let total: usize = x.found.iter().map(|f| f.hits.len()).sum();
    let found = trf!("найдено: {total} · файлов: {} из {n}", "found: {total} · files: {} of {n}", x.found.len());
    let bottom = match (x.edit.text.is_empty(), x.busy) {
        (true, _) => tr!("Esc — закрыть", "Esc to close").into(),
        (_, true) => trf!("{found} · ищу {}", "{found} · searching {}", SPIN[a.anim % 8]),
        _ if x.found.is_empty() => found,
        _ if area.width < WIDE => found,
        _ => trf!("{found} · Enter — перейти, Tab — другой файл, Ctrl+R — заменить", "{found} · Enter to go there, Tab for the next file, Ctrl+R to replace"),
    };
    let dir = short_path(&x.base.display().to_string(), (w as usize).min(area.width as usize) / 2);
    let r = popup(f, area, w, area.height * 3 / 4, &trf!("Поиск текста в файлах из {dir}", "Search inside files in {dir}"), &bottom, p);
    edit_line(f, row(r, 0), tr!("Найти: ", "Find: "), &x.edit, true, false, p);
    if x.edit.text.is_empty() {
        for (i, s) in [
            tr!("Печатайте — места с этим текстом появятся здесь сами.", "Start typing: matching places appear here as you type."),
            tr!("Поиск идёт внутри всех файлов этой папки и вложенных в неё, а также в PDF, Word, PowerPoint и LibreOffice.", "Searches inside every file in this folder and its subfolders, including PDF, Word, PowerPoint and LibreOffice."),
            tr!("Строчными буквами — без учёта регистра. Можно регулярное выражение: error|warning", "Lowercase ignores case. Regular expressions work: error|warning"),
        ]
        .iter()
        .enumerate()
        {
            put(f, r, i + 2, Line::styled(s.to_string(), Style::new().fg(p.muted)));
        }
        return;
    }
    let note = x.note.as_deref().or((x.busy && x.found.is_empty()).then_some(tr!("ищу…", "searching…")));
    if let Some(s) = note {
        f.render_widget(Line::styled(s.to_string(), Style::new().fg(p.orange)), row(r, 1));
    }
    let body = Rect { y: r.y + 2, height: r.height.saturating_sub(2), ..r };
    let wide = r.width >= WIDE && !x.found.is_empty();
    x.body = Rect { width: if wide { r.width * 9 / 20 } else { r.width }, ..body };
    let rows = x.rows();
    let h = x.body.height as usize;
    let at = rows.iter().position(|r| *r == (x.sel.0, Some(x.sel.1))).unwrap_or(0);
    x.top = window(at, h, rows.len());
    let labels = x.found.get(x.sel.0).map_or(0, |f| f.hits.iter().map(|h| spot(h.place).width()).max().unwrap_or(0));
    for (y, (i, hit)) in rows.iter().skip(x.top).take(h).enumerate() {
        let file = &x.found[*i];
        put(f, x.body, y, match hit {
            Some(n) => hit_line(&file.hits[*n], *n == x.sel.1, labels, x.body.width as usize, p),
            None => file_line(a, file, *i == x.sel.0, x.body.width as usize),
        });
    }
    if !wide {
        return;
    }
    let right = Rect { x: x.body.right() + 2, width: body.right().saturating_sub(x.body.right() + 2), ..body };
    for y in 0..body.height as usize {
        put(f, Rect { x: x.body.right(), width: 1, ..body }, y, Line::styled("│", Style::new().fg(p.border)));
    }
    if let Some((path, h)) = x.hit() {
        let label = spot(h.place);
        let name = short_path(&clean(path), (right.width as usize).saturating_sub(label.width() + 3));
        put(f, right, 0, Line::from(vec![Span::styled(name, Style::new().fg(p.aqua)), Span::styled(format!("  {label}"), Style::new().fg(p.muted))]));
        let r = Rect { y: right.y + 1, height: right.height.saturating_sub(1), ..right };
        match x.near.as_ref().filter(|n| n.0 == path && Spot::Line(n.1) == h.place && !n.2.is_empty()) {
            Some(n) => lines(f, r, h, n, p),
            None => paragraphs(f, r, h, p),
        }
    }
}

fn file_line(a: &App, x: &Found, open: bool, w: usize) -> Line<'static> {
    let p = &a.pal;
    let n = format!(" {}", x.hits.len());
    let fold = if open { a.icons.pick("▾", "▾", "v") } else { a.icons.pick("▸", "▸", ">") };
    let room = w.saturating_sub(n.width() + 2);
    Line::from(vec![
        Span::styled(format!("{fold} "), Style::new().fg(p.muted)),
        Span::styled(fit(&short_path(&clean(&x.path), room), room), Style::new().fg(p.aqua)),
        Span::styled(n, Style::new().fg(p.yellow)),
    ])
}

/// Кусок текста шириной `w`, в котором видно найденное, даже если оно далеко от начала.
fn cut(text: &str, (a, b): (usize, usize), w: usize) -> [String; 3] {
    let from = if text.chars().take(b).collect::<String>().width() > w { a.saturating_sub(w / 3) } else { 0 };
    let t: Vec<char> = fit(&text.chars().skip(from).collect::<String>(), w).chars().collect();
    let (a, b) = (a.saturating_sub(from).min(t.len()), b.saturating_sub(from).min(t.len()));
    [t[..a].iter().collect(), t[a..b].iter().collect(), t[b..].iter().collect()]
}

fn hit_line(h: &Hit, on: bool, label: usize, w: usize, p: &Palette) -> Line<'static> {
    let bg = Style::new().bg(if on { p.cursor } else { p.panel });
    let [a, b, c] = cut(&h.text, h.mark, w.saturating_sub(label + 6));
    Line::from(vec![
        Span::styled(if on { "  > " } else { "    " }, bg.fg(p.yellow)),
        Span::styled(format!("{}  ", fit(&spot(h.place), label)), bg.fg(p.muted)),
        Span::styled(a, bg.fg(p.fg)),
        Span::styled(b, bg.fg(p.orange).add_modifier(Modifier::BOLD)),
        Span::styled(c, bg.fg(p.fg)),
    ])
}

/// Строки обычного файла вокруг найденной.
fn lines(f: &mut Frame, r: Rect, h: &Hit, n: &Near, p: &Palette) {
    let digits = n.2.last().map_or(1, |l| l.0.to_string().len());
    let room = (r.width as usize).saturating_sub(digits + 2);
    // найденная строка должна быть видна и в низком окне
    let skip = n.2.iter().position(|l| l.0 == n.1).unwrap_or(0).saturating_sub(r.height as usize / 3);
    for (y, (i, text)) in n.2.iter().skip(skip).take(r.height as usize).enumerate() {
        let on = *i == n.1;
        let st = Style::new().bg(if on { p.cursor } else { p.panel });
        let mut v = vec![Span::styled(format!("{i:>digits$}  "), st.fg(p.border))];
        if on {
            let what: String = h.text.chars().skip(h.mark.0).take(h.mark.1 - h.mark.0).collect();
            // в длинной строке показываем кусок, который уже вырезан вокруг найденного
            let (text, mark) = match text.find(&what).map(|b| text[..b].chars().count()) {
                Some(a) => (text.as_str(), (a, a + what.chars().count())),
                None => (h.text.as_str(), h.mark),
            };
            let [a, b, c] = cut(text, mark, room);
            v.extend([Span::styled(a, st.fg(p.fg)), Span::styled(b, st.fg(p.orange).add_modifier(Modifier::BOLD)), Span::styled(c, st.fg(p.fg))]);
        } else {
            v.push(Span::styled(fit(text, room), st.fg(p.muted)));
        }
        put(f, r, y, Line::from(v));
    }
}

/// Абзац документа и его соседи.
fn paragraphs(f: &mut Frame, r: Rect, h: &Hit, p: &Palette) {
    let part = |a: usize, b: usize| h.text.chars().skip(a).take(b - a).collect::<String>();
    let muted = |s: String| Line::styled(s, Style::new().fg(p.muted));
    let mut v = vec![Line::default()];
    let [before, after] = h.around.as_deref().cloned().unwrap_or_default();
    if !before.is_empty() {
        // длинный абзац сверху не должен вытеснить найденное
        let (n, max) = (before.chars().count(), r.width as usize * 3);
        let cut: String = before.chars().skip(n.saturating_sub(max)).collect();
        v.extend([muted(if n > max { format!("…{cut}") } else { cut }), Line::default()]);
    }
    v.push(Line::from(vec![
        Span::styled(part(0, h.mark.0), Style::new().fg(p.fg)),
        Span::styled(part(h.mark.0, h.mark.1), Style::new().fg(p.orange).add_modifier(Modifier::BOLD)),
        Span::styled(part(h.mark.1, h.text.chars().count()), Style::new().fg(p.fg)),
    ]));
    if !after.is_empty() {
        v.extend([Line::default(), muted(after)]);
    }
    f.render_widget(Paragraph::new(Text::from(v)).wrap(Wrap { trim: true }), r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_text_stays_visible() {
        let s = format!("{}ИГЛА{}", "а".repeat(200), "б".repeat(50));
        let [a, b, c] = cut(&s, (200, 204), 30);
        assert_eq!((b.as_str(), a.chars().count(), a.width() + b.width() + c.width()), ("ИГЛА", 10, 30));
        assert_eq!(cut("раз два", (4, 7), 10), ["раз ".to_string(), "два".into(), "   ".into()]);
        assert_eq!(cut("раз два", (0, 0), 0), ["", "", ""]);
    }
}
