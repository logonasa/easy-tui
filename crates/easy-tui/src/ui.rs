//! Отрисовка. Рисуются только видимые строки, поэтому размер каталога на скорость не влияет.
use easy_tui_core::{lang, tr, trashcan, trf};
use crate::app::{Grep, App, Finder, Focus, Modal, Purpose, RunnerView, Section};
use crate::commands::Help;
use crate::drag::{Origin, Place};
use crate::edit::Edit;
use crate::search::Hit;
use crate::icons::Icons;
use crate::markdown::fit;
use crate::places::Frequent;
use crate::preview::{clean, fmt_time, mode_string};
use crate::stores::{Stores, View};
use crate::theme::{lerp, Palette};
use easy_tui_core::archive::{ExtractTo, FORMATS};
use easy_tui_core::entry::human_size;
use easy_tui_core::arcfs;
use easy_tui_core::keymap::Action;
use easy_tui_core::places::{self, Space};
use easy_tui_core::storage::{self, How, KINDS};
use easy_tui_core::tasks::{Kind, Status};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use ratatui::Frame;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

pub const SPIN: [&str; 8] = ["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"];

/// Рамка со скруглениями; у активной — градиент слева направо.
fn frame(f: &mut Frame, r: Rect, title: Line<'static>, bottom: Option<Line<'static>>, on: bool, p: &Palette) -> Rect {
    if r.width < 2 || r.height < 2 {
        return Rect::default();
    }
    let color = if on { p.yellow } else { p.border };
    let mut b = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .style(Style::new().bg(p.panel).fg(p.fg));
    if title.width() > 0 {
        b = b.title_top(title);
    }
    if let Some(t) = bottom {
        b = b.title_bottom(t.right_aligned());
    }
    let inner = b.inner(r);
    f.render_widget(b, r);
    if let (true, Some(g)) = (on, p.border_grad) {
        let buf = f.buffer_mut();
        for y in r.top()..r.bottom() {
            for x in r.left()..r.right() {
                if y == r.top() || y + 1 == r.bottom() || x == r.left() || x + 1 == r.right() {
                    let c = &mut buf[(x, y)];
                    if c.fg == color {
                        c.fg = lerp(g, (x - r.left()) as f32 / r.width.max(2) as f32);
                    }
                }
            }
        }
    }
    inner
}

fn title(icon: &str, s: &str, on: bool, p: &Palette) -> Line<'static> {
    let c = if on { p.yellow } else { p.muted };
    let icon = if icon.is_empty() { String::new() } else { format!("{icon} ") };
    Line::styled(format!(" {icon}{s} "), Style::new().fg(c).add_modifier(Modifier::BOLD))
}

pub fn put(f: &mut Frame, r: Rect, row: usize, l: Line<'static>) {
    if (row as u16) < r.height {
        f.render_widget(l, Rect { y: r.y + row as u16, height: 1, ..r });
    }
}

/// Первая видимая строка, чтобы `sel` попал в окно `h`.
pub fn window(sel: usize, h: usize, n: usize) -> usize {
    sel.saturating_sub(h / 2).min(n.saturating_sub(h))
}

pub fn draw(f: &mut Frame, a: &mut App) {
    let full = f.area();
    f.render_widget(Block::new().style(Style::new().bg(a.pal.bg).fg(a.pal.fg)), full);
    a.areas = Default::default();
    a.areas.screen = full;
    if full.width < 20 || full.height < 6 {
        f.render_widget(tr!("окно слишком мало", "the window is too small"), full);
        return;
    }
    let [main, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(full);
    a.preview_big &= a.focus == Focus::Files;
    if a.runner_view == RunnerView::Full && a.runner.is_some() {
        a.areas.runner = main;
        runner(f, a, main);
    } else if a.preview_big {
        a.areas.preview = main;
        preview(f, a, main);
    } else {
        layout(f, a, main);
    }
    footer(f, a, foot);
    chords(f, a, foot);
    modal(f, a, main);
    drag(f, a);
}

/// Ширина превью; `part` — выбранная пользователем доля в тысячных.
pub fn preview_width(total: u16, part: Option<u16>) -> u16 {
    match part {
        _ if total < 60 => 0,
        None => (total / 3).max(28),
        Some(p) => ((total as u32 * p.min(1000) as u32 / 1000) as u16).clamp(16, total - 24),
    }
}

fn layout(f: &mut Frame, a: &mut App, main: Rect) {
    let side_w = if main.width >= 64 { 22 } else { 0 };
    let [side, rest] = Layout::horizontal([Constraint::Length(side_w), Constraint::Min(1)]).areas(main);
    if side_w > 0 {
        a.areas.sidebar = side;
        sidebar(f, a, side);
    } else if a.focus == Focus::Sidebar {
        // на узком экране боковая панель временно занимает всё место
        a.areas.sidebar = main;
        return sidebar(f, a, main);
    }
    let split = a.runner_view == RunnerView::Split && a.runner.is_some();
    let bottom_h = match rest.height {
        _ if a.processes_big => rest.height / 2,
        0..=15 => 0,
        16..=27 => 6,
        _ => 8,
    };
    let bottom_h = if split && rest.height < 36 && !a.processes_big { 0 } else { bottom_h };
    let run_h = if split { rest.height * 2 / 5 } else { 0 };
    let [top, run, bottom] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(run_h), Constraint::Length(bottom_h)]).areas(rest);
    let prev_w = preview_width(top.width, a.set.layout.preview);
    a.areas.top = top;
    let [files, prev] = Layout::horizontal([Constraint::Min(1), Constraint::Length(prev_w)]).areas(top);
    a.areas.preview = prev;
    panels(f, a, files);
    preview(f, a, prev);
    if split {
        a.areas.runner = run;
        runner(f, a, run);
    }
    if bottom_h > 0 {
        let clip_w = if a.clip_open { (bottom.width / 3).max(24).min(bottom.width / 2) } else { 0 };
        let [proc, clip] = Layout::horizontal([Constraint::Min(1), Constraint::Length(clip_w)]).areas(bottom);
        a.areas.processes = proc;
        a.areas.clipboard = clip;
        processes(f, a, proc);
        clipboard(f, a, clip);
    }
}

/// Вторая строка диска: полоска и «занято/всего».
fn disk_space(pl: &places::Place, w: usize, sel: bool, ic: Icons, p: &Palette) -> Line<'static> {
    let bg = Style::new().bg(if sel { p.cursor } else { p.panel });
    let words = match pl.space {
        Space::Known { used, total, .. } => {
            let size = format!("{}/{}", human_size(used), human_size(total));
            let part = used as f64 / total.max(1) as f64;
            let color = match part {
                x if x >= 0.9 => p.red,
                x if x >= 0.75 => p.yellow,
                _ => p.green,
            };
            let long = w.saturating_sub(4 + size.width().max(10)).min(40);
            // занятое видно, даже если его совсем мало
            let full = ((part * long as f64).round() as usize).max((used > 0) as usize).min(long);
            return Line::from(vec![
                Span::styled("   ", bg),
                Span::styled(ic.pick("━", "━", "=").repeat(full), bg.fg(color)),
                Span::styled(ic.pick("╌", "╌", "-").repeat(long - full), bg.fg(p.border)),
                Span::styled(format!("{size:>n$}", n = w.saturating_sub(3 + long)), bg.fg(p.muted)),
            ]);
        }
        Space::Used(n) => trf!("занято {}", "{} used", human_size(n)),
        Space::NoLimit => tr!("без лимита", "no limit").into(),
        Space::Wait => "…".into(),
        Space::Unknown => tr!("размер неизвестен", "size unknown").into(),
    };
    Line::styled(fit(&format!("   {words}"), w), bg.fg(p.muted))
}

fn sidebar(f: &mut Frame, a: &mut App, r: Rect) {
    let (p, on, ic) = (a.pal.clone(), a.focus == Focus::Sidebar, a.icons);
    let badge = if a.set.config.pixel_badge && ic != Icons::Ascii { "▟▀▙" } else { ic.pick("\u{f07c}", "▣", "#") };
    let inner = frame(f, r, title(badge, "easy-tui", true, &p), None, on, &p);
    let (items, rows) = (a.side_items(), a.side_rows());
    let sel_row = rows.iter().position(|x| *x == Some(a.side)).unwrap_or(0);
    let off = if on { window(sel_row, inner.height as usize, rows.len()) } else { 0 };
    a.areas.side_offset = off;
    let cwd = &a.panel().path;
    let w = inner.width as usize;
    let mut heads = 0;
    for (n, row) in rows.iter().enumerate() {
        let l = match row {
            None => {
                heads += 1;
                if heads == 3 {
                    if n >= off {
                        put(f, inner, n - off, Line::styled("─".repeat(w), Style::new().fg(p.border)));
                    }
                    continue;
                }
                let (i, t) = if heads == 1 {
                    (ic.pick("\u{f08d}", "◆", "*"), "Pinned")
                } else {
                    (ic.pick("\u{f02ca}", "▤", "="), "Disks")
                };
                let s = format!("─ {i} {t} ");
                let line = "─".repeat(w.saturating_sub(s.width()));
                Line::from(vec![
                    Span::styled(s, Style::new().fg(p.orange).add_modifier(Modifier::BOLD)),
                    Span::styled(line, Style::new().fg(p.border)),
                ])
            }
            Some(i) => {
                let (sec, pl) = &items[*i];
                let sel = on && *i == a.side;
                if n > 0 && rows[n - 1] == *row {
                    if n >= off {
                        put(f, inner, n - off, disk_space(pl, w, sel, ic, &p));
                    }
                    continue;
                }
                let icon = match sec {
                    Section::Standard => ic.place(&pl.name),
                    Section::Pinned => ic.pick("\u{f07b}", "▸", "/"),
                    Section::Disks if storage::is_remote(&pl.path) => ic.pick("\u{f0c2}", "☁", "~"),
                    Section::Trash => ic.trash(),
                    Section::Disks => ic.pick("\u{f0a0}", "◉", "o"),
                };
                let here = pl.path == *cwd;
                let kind = if pl.kind.is_empty() { String::new() } else { format!(" {}", clean(&pl.kind).chars().take(9).collect::<String>()) };
                let name = w.saturating_sub(2 + icon.width() + kind.width());
                let c = match () {
                    _ if pl.problem.is_some() => p.red,
                    _ if here => p.yellow,
                    _ => p.fg,
                };
                let st = Style::new().fg(c).bg(if sel { p.cursor } else { p.panel });
                Line::from(vec![
                    Span::styled(if sel || here { ">" } else { " " }, st.fg(p.orange)),
                    Span::styled(format!("{icon} "), st.fg(p.blue)),
                    Span::styled(fit(&clean(&pl.name), name), st),
                    Span::styled(kind, st.fg(p.muted)),
                ])
            }
        };
        if n >= off {
            put(f, inner, n - off, l);
        }
    }
}

fn panels(f: &mut Frame, a: &mut App, r: Rect) {
    let n = a.panels.len();
    let c = &a.set.config;
    let cols = (r.width / c.min_panel_width.max(10)).clamp(1, c.max_columns.max(1)) as usize;
    // панель ниже 6 строк бесполезна: лишние ряды прокручиваются за активной
    let max_rows = (r.height / 6).max(1) as usize;
    let rows = n.div_ceil(cols);
    let shown = rows.min(max_rows);
    let first = (a.active / cols + 1).saturating_sub(shown);
    for (y, rr) in Layout::vertical(vec![Constraint::Fill(1); shown]).split(r).iter().enumerate() {
        let from = (first + y) * cols;
        let count = n.saturating_sub(from).min(cols);
        for (x, cell) in Layout::horizontal(vec![Constraint::Fill(1); count]).split(*rr).iter().enumerate() {
            a.areas.panels.push((from + x, *cell));
            panel(f, a, from + x, *cell);
        }
    }
}

fn panel(f: &mut Frame, a: &mut App, i: usize, r: Rect) {
    let p = a.pal.clone();
    let active = i == a.active;
    let on = active && a.focus == Focus::Files;
    let mode = match &a.modal {
        Some(Modal::Input { purpose: Purpose::Filter, .. }) if active => "Filter",
        Some(Modal::Input { purpose: Purpose::Search(_), .. }) if active => "Search",
        _ if !a.panels[i].filter.is_empty() => "Filter",
        _ if !a.panels[i].search.is_empty() => "Search",
        _ => "Browser",
    };
    let pn = &mut a.panels[i];
    let total = pn.view.len();
    let pos = if total == 0 { 0 } else { pn.cursor + 1 };
    let bottom = Line::from(vec![
        Span::styled(format!(" {mode} "), Style::new().fg(if mode == "Browser" { p.muted } else { p.orange })),
        Span::styled(format!("{} ", pn.sort.label()), Style::new().fg(p.aqua)),
        Span::styled(format!("{pos}/{total} "), Style::new().fg(p.fg)),
    ]);
    let git = pn.git.as_ref().map(|g| branch(g, a.icons, r.width as usize / 3));
    let used = 8 + git.as_ref().map_or(0, |g| g.width());
    let head = short_path(&crate::trash::shown(&pn.path), (r.width as usize).saturating_sub(used));
    let icon = if trashcan::holds(&pn.path) { a.icons.trash() } else if arcfs::holds(&pn.path) { a.icons.pick("\u{f1c6}", "▥", "") } else { a.icons.pick("\u{f07c}", "", "") };
    let mut top = title(icon, &head, active, &p);
    if let Some(g) = git {
        top.push_span(Span::styled(g, Style::new().fg(p.aqua)));
    }
    let inner = frame(f, r, top, Some(bottom), on, &p);
    let h = inner.height as usize;
    if h == 0 {
        return;
    }
    pn.scroll(h);
    let pn = &a.panels[i];
    if total == 0 {
        let s = match (pn.loading, pn.entries.is_empty()) {
            (true, _) => tr!("загрузка…", "loading…"),
            (_, true) => tr!("пусто", "empty"),
            _ => tr!("ничего не подходит", "nothing matches"),
        };
        put(f, inner, 0, Line::styled(format!(" {s}"), Style::new().fg(p.muted)));
        return;
    }
    let w = inner.width as usize;
    for (row, idx) in pn.view.iter().skip(pn.offset).take(h).enumerate() {
        let e = &pn.entries[*idx];
        let cur = pn.offset + row == pn.cursor;
        let sel = pn.sel.contains(&e.path);
        let cut = a.is_cut(&e.path);
        let (icon, tint) = a.icons.file(e);
        let icon = if cut { a.icons.pick("\u{f0c4}", "✂", "x") } else { icon };
        let bg = match (cur && active, sel) {
            (true, _) => p.cursor,
            (_, true) => p.panel_alt,
            _ => p.panel,
        };
        let base = Style::new().bg(bg);
        let name_st = if cut {
            base.fg(p.muted).add_modifier(Modifier::DIM | Modifier::ITALIC)
        } else if sel {
            base.fg(p.yellow).add_modifier(Modifier::BOLD)
        } else if e.is_dir {
            base.fg(p.blue).add_modifier(Modifier::BOLD)
        } else {
            base.fg(if e.broken { p.red } else { p.fg })
        };
        // колонки справа появляются, когда для имени остаётся место
        let mut right = String::new();
        if w >= 34 {
            right = format!(" {:>5}", e.size.map_or(String::new(), human_size));
        }
        if w >= 58 {
            let t = if pn.sort.by == easy_tui_core::entry::SortBy::Ctime { e.btime } else { e.mtime };
            right += &format!("  {}", fmt_time(t));
        }
        if w >= 76 {
            right += &format!("  {}", e.mode.map_or(String::new(), mode_string));
        }
        let mut name = clean(&e.name);
        if let Some(t) = &e.link_target {
            name += &format!(" → {}", clean(&t.display().to_string()));
        }
        let mark = if cur && active { ">" } else if sel { "▌" } else { " " };
        let git = pn.git.as_ref().map(|g| g.mark(&e.name));
        let name_w = w.saturating_sub(1 + icon.width() + 1 + right.width() + if git.is_some() { 2 } else { 0 });
        let mut spans = vec![
            Span::styled(mark, base.fg(p.orange)),
            Span::styled(format!("{icon} "), base.fg(if cut { p.muted } else { p.tint(tint) })),
        ];
        let q = if !pn.search.is_empty() { &pn.search } else { &pn.filter };
        spans.extend(highlight(&fit(&name, name_w), q, name_st, p.orange));
        if let Some(m) = git {
            let c = match m {
                Some('?' | 'A') => p.green,
                Some('U' | 'D') => p.red,
                _ => p.orange,
            };
            spans.push(Span::styled(format!(" {}", m.unwrap_or(' ')), base.fg(c).add_modifier(Modifier::BOLD)));
        }
        spans.push(Span::styled(right, base.fg(p.muted)));
        put(f, inner, row, Line::from(spans));
    }
}

/// Ветка git и расхождение с сервером.
fn branch(g: &easy_tui_core::git::Status, ic: Icons, w: usize) -> String {
    let mut s = format!("{} {}", ic.pick("\u{e0a0}", "⎇", "git:"), clean(&g.branch));
    for (n, up) in [(g.ahead, "↑"), (g.behind, "↓")] {
        if n > 0 {
            s += &format!(" {up}{n}");
        }
    }
    if s.width() > w { fit(&s, w) + " " } else { s + " " }
}

/// Подчёркивает совпадение с запросом.
fn highlight(s: &str, q: &str, st: Style, c: Color) -> Vec<Span<'static>> {
    let low = s.to_lowercase();
    // у некоторых букв длина в байтах меняется вместе с регистром — тогда не подсвечиваем
    if !q.is_empty() && low.len() == s.len() {
        let q = q.to_lowercase();
        if let Some(i) = low.find(&q) {
            if let (Some(a), Some(b), Some(d)) = (s.get(..i), s.get(i..i + q.len()), s.get(i + q.len()..)) {
                return vec![
                    Span::styled(a.to_string(), st),
                    Span::styled(b.to_string(), st.fg(c).add_modifier(Modifier::UNDERLINED)),
                    Span::styled(d.to_string(), st),
                ];
            }
        }
    }
    vec![Span::styled(s.to_string(), st)]
}

/// Путь с `~`, обрезанный слева: конец важнее начала.
pub fn short_path(s: &str, w: usize) -> String {
    let home = easy_tui_core::places::home().display().to_string();
    let s = match s.strip_prefix(&home) {
        Some(r) if home.len() > 1 && (r.is_empty() || r.starts_with(['/', '\\'])) => format!("~{r}"),
        _ => s.to_string(),
    };
    let s = clean(&s);
    if s.width() <= w {
        return s;
    }
    let mut out: Vec<char> = Vec::new();
    let mut n = 1;
    for c in s.chars().rev() {
        n += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if n > w {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out.iter().rev().collect()
}

fn preview(f: &mut Frame, a: &mut App, r: Rect) {
    if r.width == 0 {
        return;
    }
    let p = a.pal.clone();
    if let Some(mut e) = a.editor.take() {
        let (head, bottom) = crate::editor::titles(&e, r.width.saturating_sub(6) as usize);
        let bottom = Line::styled(format!(" {bottom} "), Style::new().fg(p.muted));
        let inner = frame(f, r, title(a.icons.pick("\u{f044}", "✎", ""), &head, true, &p), Some(bottom), true, &p);
        crate::editor::draw(f, inner, &mut e, a.modal.is_none(), &p);
        a.editor = Some(e);
        return;
    }
    let name = a.preview_key.as_ref().map_or(String::new(), |k| match trashcan::is_root(&k.path) {
        true => crate::trash::shown(&k.path),
        _ => clean(&crate::trash::name_of(&k.path)),
    });
    let live = a.is_live();
    let mark = match (live, a.follows()) {
        (true, true) => tr!(" · живой", " · live"),
        (true, _) => tr!(" · пауза", " · paused"),
        _ => "",
    };
    let head = if name.is_empty() { "Preview".into() } else { fit(&name, (r.width as usize).saturating_sub(8 + mark.width())).trim_end().to_string() + mark };
    let on = a.preview_big || a.resizing;
    let hint = a.preview_big.then(|| Line::styled(tr!(" Esc — назад, ↑↓ — прокрутка, ←→ — другой файл ", " Esc to go back, ↑↓ to scroll, ←→ for another file "), Style::new().fg(p.muted)));
    let fresh = Some(a.live.fresh).filter(|n| live && *n > 0);
    let hint = fresh.map(|n| Line::styled(trf!(" новых строк: {n} ", " new lines: {n} "), Style::new().fg(p.yellow))).or(hint);
    let inner = frame(f, r, title(a.icons.pick("\u{f06e}", "", ""), &head, on, &p), hint, on, &p);
    let Some(v) = a.preview.clone() else { return };
    if a.preview_key.is_some() && a.preview_since.elapsed() > Duration::from_millis(250) && !a.preview_ready() && !a.preview_kept {
        put(f, inner, 0, Line::styled(tr!(" загрузка…", " loading…"), Style::new().fg(p.muted)));
        return;
    }
    let h = inner.height as usize;
    let found = reveal(a, &v, h);
    let sel = a.preview_sel.range.map(crate::textsel::ordered);
    for (i, l) in v.lines.iter().skip(a.preview_scroll).take(h).enumerate() {
        let n = a.preview_scroll + i;
        put(f, inner, i, l.clone());
        let line = Rect { y: inner.y + i as u16, height: 1, ..inner };
        if found.as_ref().is_some_and(|r| r.contains(&n)) {
            f.buffer_mut().set_style(line, Style::new().bg(p.cursor));
        }
        if let Some(c) = sel.and_then(|s| v.marked(n, s)) {
            let area = Rect { x: inner.x.saturating_add(c.start), width: c.end - c.start, ..line }.intersection(inner);
            f.buffer_mut().set_style(area, Style::new().fg(p.panel).bg(p.yellow));
        }
    }
    if let Some(img) = &v.image {
        // картинку нельзя перекрыть текстом, поэтому под диалогом её не рисуем
        let top = v.lines.len() as u16 + 1;
        if a.modal.is_none() && inner.height > top {
            let s = img.proto.size();
            let area = Rect { y: inner.y + top, height: inner.height - top, ..inner };
            if s.width <= area.width && s.height <= area.height {
                let x = area.x + (area.width - s.width) / 2;
                f.render_widget(ratatui_image::Image::new(&img.proto), Rect { x, width: s.width, height: s.height, ..area });
            }
        }
    }
}

/// Прокручивает превью к строке, найденной поиском, и возвращает её место для подсветки.
/// Там, где нет номеров строк (Markdown, документы), превью остаётся в начале.
fn reveal(a: &mut App, v: &crate::preview::Preview, h: usize) -> Option<std::ops::Range<usize>> {
    let here = a.preview_ready() && a.preview_key.as_ref().map(|k| &k.path) == a.reveal.as_ref().map(|r| &r.0);
    let r = a.reveal.as_mut()?;
    if !here {
        if r.2 {
            a.reveal = None; // ушли на другой файл
        }
        return None;
    }
    let num = r.1.to_string();
    let is_it = |i: &usize| v.rows[*i].skip > 0 && v.lines[*i].spans.first().is_some_and(|s| s.content.trim() == num);
    let at = (0..v.rows.len()).find(is_it).map(|i| v.span(v.rows[i].line));
    if let Some(at) = at.as_ref().filter(|_| !r.2) {
        a.preview_scroll = at.start.saturating_sub(h / 3).min(v.lines.len().saturating_sub(h));
    }
    r.2 = true;
    at
}

fn processes(f: &mut Frame, a: &mut App, r: Rect) {
    let (p, on) = (a.pal.clone(), a.focus == Focus::Processes);
    let ts = &a.tasks.tasks;
    let bottom = Line::styled(format!(" {}/{} ", a.tasks.active(), ts.len()), Style::new().fg(p.fg));
    let inner = frame(f, r, title(a.icons.pick("\u{f085}", "", ""), "Processes", on, &p), Some(bottom), on, &p);
    if ts.is_empty() {
        put(f, inner, 0, Line::styled(tr!(" нет операций", " no operations"), Style::new().fg(p.muted)));
        return;
    }
    let fits = (inner.height as usize / 2).max(1);
    let off = window(a.task_sel, fits, ts.len());
    let w = inner.width as usize;
    for (k, t) in ts.iter().enumerate().skip(off).take(fits) {
        let row = (k - off) * 2;
        let sel = k == a.task_sel;
        let st = t.status();
        let ascii = a.icons == Icons::Ascii;
        let (mark, mc) = match &st {
            Status::Queued => (if ascii { "." } else { "○" }, p.muted),
            Status::Running => (if ascii { ["|", "/", "-", "\\"][a.anim % 4] } else { SPIN[a.anim % 8] }, p.blue),
            Status::Done => (if ascii { "+" } else { "✓" }, p.green),
            Status::Failed(_) => (if ascii { "x" } else { "✗" }, p.red),
            Status::Cancelled => (if ascii { "-" } else { "⊘" }, p.orange),
        };
        let mut info = match &st {
            Status::Failed(e) => clean(e.lines().next().unwrap_or("")),
            Status::Cancelled => tr!("отменено", "cancelled").into(),
            Status::Queued => tr!("в очереди", "queued").into(),
            Status::Running => {
                let sp = t.speed().map_or(String::new(), |s| trf!("{}/с", "{}/s", human_size(s as u64)));
                let eta = t.eta().map_or(String::new(), |d| trf!(" ещё {} с", " {} s left", d.as_secs()));
                sp + &eta
            }
            Status::Done => String::new(),
        };
        let icon = a.icons.task(t.kind);
        let ratio = t.ratio();
        let pct = format!("{:>4.0}%", ratio * 100.0);
        let bar = if sel { "▌" } else { " " };
        let name = clean(&t.title);
        let room = w.saturating_sub(3 + icon.width() + 2 + pct.width() + 2);
        let name = if name.width() > room { fit(&name, room) } else { name };
        let left = room.saturating_sub(name.width() + 1);
        info = if left > 6 { fit(&info, info.width().min(left)) } else { String::new() };
        let used = 1 + icon.width() + 1 + name.width() + 1 + mark.width() + 1 + info.width();
        let ic = match t.kind {
            Kind::Trash | Kind::Delete => p.red,
            Kind::Move => p.orange,
            Kind::Copy => p.blue,
            _ => p.purple,
        };
        put(f, inner, row, Line::from(vec![
            Span::styled(bar, Style::new().fg(p.fg)),
            Span::styled(format!("{icon} "), Style::new().fg(ic)),
            Span::styled(name, Style::new().fg(p.fg)),
            Span::styled(format!(" {mark} "), Style::new().fg(mc)),
            Span::styled(info, Style::new().fg(if matches!(st, Status::Failed(_)) { p.red } else { p.muted })),
            Span::raw(" ".repeat(w.saturating_sub(used + pct.width()))),
            Span::styled(pct, Style::new().fg(p.fg)),
        ]));
        let bw = w.saturating_sub(4);
        let full = (ratio * bw as f64).round() as usize;
        let (on_c, off_c) = if ascii { ("#", ".") } else { ("█", "░") };
        let mut s = vec![Span::styled(format!("{bar}["), Style::new().fg(p.fg))];
        for x in 0..bw {
            s.push(if x < full {
                let c = if matches!(st, Status::Failed(_) | Status::Cancelled) { p.muted } else { lerp(p.progress_grad, x as f32 / bw as f32) };
                Span::styled(on_c, Style::new().fg(c))
            } else {
                Span::styled(off_c, Style::new().fg(p.border))
            });
        }
        s.push(Span::raw("]"));
        put(f, inner, row + 1, Line::from(s));
    }
}

fn clipboard(f: &mut Frame, a: &mut App, r: Rect) {
    if r.width == 0 {
        return;
    }
    let (p, on) = (a.pal.clone(), a.focus == Focus::Clipboard);
    let bottom = a.clip.as_ref().map(|c| {
        let size = c.size.map_or("…".into(), human_size);
        Line::styled(format!(" {} • {size} ", c.items.len()), Style::new().fg(p.fg))
    });
    let inner = frame(f, r, title(a.icons.pick("\u{f0ea}", "", ""), "Clipboard", on, &p), bottom, on, &p);
    let Some(c) = &a.clip else {
        put(f, inner, 0, Line::styled(tr!(" пусто", " empty"), Style::new().fg(p.muted)));
        return;
    };
    let (tag, col) = if c.cut { ("[CUT] ", p.orange) } else { ("[COPY]", p.green) };
    let h = inner.height as usize;
    let off = if on { window(a.clip_sel, h, c.items.len()) } else { 0 };
    for (i, x) in c.items.iter().enumerate().skip(off).take(h) {
        let bg = if on && i == a.clip_sel { p.cursor } else { p.panel };
        let n = clean(&x.file_name().unwrap_or(x.as_os_str()).to_string_lossy());
        put(f, inner, i - off, Line::from(vec![
            Span::styled(format!("{tag} "), Style::new().fg(col).bg(bg)),
            Span::styled(fit(&n, (inner.width as usize).saturating_sub(7)), Style::new().fg(p.fg).bg(bg)),
        ]));
    }
}

fn runner(f: &mut Frame, a: &mut App, r: Rect) {
    let (p, on) = (a.pal.clone(), a.focus == Focus::Runner);
    let back = a.set.keymap.keys_for(Action::LeaveRunner).join(tr!(" или ", " or "));
    let hint = on.then(|| Line::styled(trf!(" {back} — вернуться ", " {back} to go back "), Style::new().fg(p.muted)));
    let Some(rn) = &mut a.runner else { return };
    let head = fit(&clean(&rn.title), (r.width as usize).saturating_sub(16)).trim_end().to_string();
    let inner = frame(f, r, title(a.icons.pick("\u{f489}", "", ""), &format!("Runner: {head}"), on, &p), hint, on, &p);
    rn.resize((inner.height, inner.width));
    let mut parser = rn.parser.lock().unwrap();
    rn.sel.check(&mut *parser);
    let top = crate::textsel::top(&mut parser);
    let marked = rn.sel.range.map(crate::textsel::ordered);
    let s = parser.screen();
    let col = |c: vt100::Color, d: Color| match c {
        vt100::Color::Default => d,
        vt100::Color::Idx(i) => match i {
            0 => p.panel_alt,
            1 | 9 => p.red,
            2 | 10 => p.green,
            3 | 11 => p.yellow,
            4 | 12 => p.blue,
            5 | 13 => p.purple,
            6 | 14 => p.aqua,
            7 | 15 => p.fg,
            8 => p.muted,
            i => Color::Indexed(i),
        },
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    };
    let buf = f.buffer_mut();
    for y in 0..inner.height {
        for x in 0..inner.width {
            let Some(c) = s.cell(y, x) else { continue };
            if c.is_wide_continuation() {
                continue;
            }
            let (mut fg, mut bg) = (col(c.fgcolor(), p.fg), col(c.bgcolor(), p.panel));
            if c.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            // выделение инвертируется целиком, широкий символ — по любой из половин
            let at = |x: u16| marked.is_some_and(|(a, b)| (a..=b).contains(&(top + y as usize, x)));
            if at(x) || c.is_wide() && at(x + 1) {
                (fg, bg) = (p.panel, p.yellow);
            }
            let mut m = Modifier::empty();
            for (on, x) in [
                (c.bold(), Modifier::BOLD),
                (c.dim(), Modifier::DIM),
                (c.italic(), Modifier::ITALIC),
                (c.underline(), Modifier::UNDERLINED),
            ] {
                if on {
                    m |= x;
                }
            }
            let cell = &mut buf[(inner.x + x, inner.y + y)];
            cell.set_symbol(if c.has_contents() { c.contents() } else { " " });
            cell.set_style(Style::new().fg(fg).bg(bg).add_modifier(m));
        }
    }
    if on && a.modal.is_none() && !s.hide_cursor() && s.scrollback() == 0 {
        let (y, x) = s.cursor_position();
        if y < inner.height && x < inner.width {
            f.set_cursor_position(Position::new(inner.x + x, inner.y + y));
        }
    }
}

/// Поле ввода с курсором и выделением; длинный текст прокручивается.
pub fn edit_line(f: &mut Frame, r: Rect, label: &str, e: &Edit, focus: bool, secret: bool, p: &Palette) {
    let lw = label.width() as u16;
    let room = r.width.saturating_sub(lw + 1) as usize;
    let text: Vec<char> = if secret { vec!['•'; e.text.len()] } else { e.text.clone() };
    let width = |c: &[char]| c.iter().map(|c| unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0)).sum::<usize>();
    let mut off = 0;
    while width(&text[off..e.cursor]) > room && off < e.cursor {
        off += 1;
    }
    let mut s = vec![Span::styled(label.to_string(), Style::new().fg(if focus { p.yellow } else { p.muted }))];
    let mut used = 0;
    for (i, c) in text.iter().enumerate().skip(off) {
        used += width(&[*c]);
        if used > room {
            break;
        }
        let sel = focus && e.sel.is_some_and(|(a, b)| (a..b).contains(&i));
        let st = Style::new().fg(if sel { p.bg } else { p.fg });
        s.push(Span::styled(c.to_string(), if sel { st.bg(p.yellow) } else { st }));
    }
    f.render_widget(Line::from(s), r);
    if focus {
        f.set_cursor_position(Position::new((r.x + lw + width(&text[off..e.cursor]) as u16).min(r.right().saturating_sub(1)), r.y));
    }
}

fn footer(f: &mut Frame, a: &App, r: Rect) {
    let p = &a.pal;
    f.render_widget(Block::new().style(Style::new().bg(p.panel_alt)), r);
    if let Some(Modal::Input { edit, purpose, .. }) = &a.modal {
        let l = match purpose {
            Purpose::Filter => tr!(" Фильтр: ", " Filter: "),
            Purpose::Search(_) => " / ",
            _ => "",
        };
        if !l.is_empty() {
            return edit_line(f, r, l, edit, true, false, p);
        }
    }
    let pn = a.panel();
    let mut s = vec![];
    if a.status.is_none() && a.editor.is_some() {
        let keys = tr!(" Ctrl+S сохранить · Esc выйти · Ctrl+Z отменить · Ctrl+Y повторить · Shift+стрелки выделить · Ctrl+C / Ctrl+V", " Ctrl+S save · Esc leave · Ctrl+Z undo · Ctrl+Y redo · Shift+arrows select · Ctrl+C / Ctrl+V");
        return f.render_widget(Line::styled(keys, Style::new().fg(p.muted)), r);
    }
    if let Some((m, bad, _)) = &a.status {
        s.push(Span::styled(format!(" {} ", clean(m)), Style::new().fg(if *bad { p.red } else { p.green })));
    } else {
        let mut path = crate::trash::shown(&pn.path);
        if a.focus == Focus::Sidebar {
            if let Some((_, x)) = a.side_items().get(a.side) {
                path = x.problem.clone().unwrap_or_else(|| crate::trash::shown(&x.path));
                if let Space::Known { free, total, .. } = x.space {
                    path += &trf!("  свободно {} из {}", "  {} free of {}", human_size(free), human_size(total));
                }
            }
        }
        s.push(Span::styled(format!(" {} ", clean(&path)), Style::new().fg(p.fg)));
        let hint = match a.focus {
            Focus::Files if arcfs::holds(&pn.path) => tr!("внутри архива · Ctrl+C копировать · E распаковать всё", "inside an archive · Ctrl+C copy · E extract all"),
            Focus::Files if trashcan::is_root(&pn.path) => tr!("Enter вернуть · → заглянуть в папку · D удалить · C очистить всё", "Enter restore · → look into a folder · D delete · C empty"),
            Focus::Files if trashcan::holds(&pn.path) => tr!("папка в корзине · Ctrl+C копировать · ← назад", "a folder in the trash · Ctrl+C copy · ← back"),
            Focus::Files => "",
            Focus::Sidebar => tr!("Enter перейти · F2 извлечь · d открепить · J/K переставить · Esc назад", "Enter open · F2 eject · d unpin · J/K reorder · Esc back"),
            Focus::Processes => tr!("Enter подробности · d отменить/убрать · D очистить · P развернуть · Esc назад", "Enter details · d cancel/remove · D clear · P expand · Esc back"),
            Focus::Clipboard => tr!("d убрать · D очистить · c скрыть · Esc назад", "d remove · D clear · c hide · Esc back"),
            Focus::Runner => tr!("клавиши уходят в терминал", "keys go to the terminal"),
        };
        s.push(Span::styled(hint, Style::new().fg(p.muted)));
    }
    let mut right = vec![];
    if !pn.sel.is_empty() {
        let n: u64 = pn.entries.iter().filter(|e| pn.sel.contains(&e.path)).filter_map(|e| e.size).sum();
        right.push(Span::styled(trf!(" выделено {} ({}) ", " selected {} ({}) ", pn.sel.len(), human_size(n)), Style::new().fg(p.yellow)));
    }
    right.push(Span::styled(format!(" {} ", pn.sort.label()), Style::new().fg(p.aqua)));
    right.push(Span::styled(tr!(" F1 справка ", " F1 help ").to_string(), Style::new().fg(p.muted)));
    let right = Line::from(right);
    let w = (right.width() as u16).min(r.width / 2);
    let [l, rr] = Layout::horizontal([Constraint::Min(1), Constraint::Length(w)]).areas(r);
    f.render_widget(Line::from(s), l);
    f.render_widget(right, rr);
}

/// Подсказка продолжений после `s` или `g`.
fn chords(f: &mut Frame, a: &App, foot: Rect) {
    if a.chord.is_empty() {
        return;
    }
    let p = &a.pal;
    let v = a.set.keymap.continuations(&a.chord);
    let h = v.len() as u16 + 2;
    let w = 46.min(foot.width);
    let r = Rect { x: foot.right() - w, y: foot.y.saturating_sub(h), width: w, height: h.min(foot.y) };
    f.render_widget(Clear, r);
    let head: String = a.chord.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" ");
    let inner = frame(f, r, title("", &head, true, p), None, true, p);
    for (i, (k, act)) in v.iter().enumerate() {
        put(f, inner, i, Line::from(vec![
            Span::styled(format!(" {k:<7}"), Style::new().fg(p.orange).add_modifier(Modifier::BOLD)),
            Span::styled(clean(act), Style::new().fg(p.fg)),
        ]));
    }
}

pub fn popup(f: &mut Frame, area: Rect, w: u16, h: u16, t: &str, bottom: &str, p: &Palette) -> Rect {
    let (w, h) = (w.min(area.width), h.min(area.height));
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 3, width: w, height: h };
    f.render_widget(Clear, r);
    let b = (!bottom.is_empty()).then(|| Line::styled(format!(" {bottom} "), Style::new().fg(p.muted)));
    let i = frame(f, r, title("", t, true, p), b, true, p);
    Rect { x: i.x + 1, width: i.width.saturating_sub(2), ..i }
}

pub fn row(r: Rect, n: u16) -> Rect {
    Rect { y: r.y + n.min(r.height.saturating_sub(1)), height: r.height.min(1), ..r }
}

fn list(f: &mut Frame, r: Rect, items: &[String], sel: Option<usize>, p: &Palette) {
    let h = r.height as usize;
    let off = window(sel.unwrap_or(0), h, items.len());
    for (i, s) in items.iter().enumerate().skip(off).take(h) {
        let on = sel == Some(i);
        let st = Style::new().fg(if on { p.yellow } else { p.fg }).bg(if on { p.cursor } else { p.panel });
        put(f, r, i - off, Line::styled(fit(&format!("{} {}", if on { ">" } else { " " }, clean(s)), r.width as usize), st));
    }
}

fn option_line(label: &str, val: &str, on: bool, p: &Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled(label.to_string(), Style::new().fg(if on { p.yellow } else { p.muted })),
        Span::styled(format!("◂ {val} ▸"), Style::new().fg(if on { p.orange } else { p.fg })),
    ])
}

fn modal(f: &mut Frame, a: &mut App, area: Rect) {
    let p = a.pal.clone();
    let Some(mut m) = a.modal.take() else { return };
    match &mut m {
        Modal::Input { purpose: Purpose::Filter | Purpose::Search(_), .. } => {}
        Modal::Input { title, edit, purpose } => {
            let r = popup(f, area, 64, 3, title, tr!("Enter — готово, Esc — отмена", "Enter to confirm, Esc to cancel"), &p);
            edit_line(f, r, "", edit, true, matches!(purpose, Purpose::ArchivePassword { .. }), &p);
        }
        Modal::Help(h) => help(f, a, area, h),
        Modal::Frequent(x) => frequent(f, a, area, x),
        Modal::Diff(d) => crate::diff::draw(f, a, area, d),
        Modal::Archive { path, sel } => {
            let n = clean(&path.file_name().unwrap_or_default().to_string_lossy());
            let r = popup(f, area, 56, 5, &n, tr!("Enter — выбрать, Esc — отмена", "Enter to select, Esc to cancel"), &p);
            a.areas.menu = r;
            list(f, r, &crate::arc::CHOICES.map(|s| lang::label(s).to_string()), Some(*sel), &p);
        }
        Modal::Confirm { title, lines, .. } => {
            let h = (lines.len() as u16 + 4).min(area.height * 2 / 3).max(5);
            let r = popup(f, area, 64, h, title, tr!("Enter или y — да, Esc или n — нет", "Enter or y for yes, Esc or n for no"), &p);
            let room = r.height.saturating_sub(1) as usize;
            let mut v: Vec<String> = lines.iter().take(room).cloned().collect();
            if lines.len() > room && room > 0 {
                v[room - 1] = trf!("… и ещё {}", "… and {} more", lines.len() - room + 1);
            }
            list(f, r, &v, None, &p);
        }
        Modal::Text { title, text, scroll } => {
            let r = popup(f, area, 90, area.height * 2 / 3, title, tr!("↑↓ прокрутка, Esc — закрыть", "↑↓ to scroll, Esc to close"), &p);
            let v: Vec<Line> = text
                .lines()
                .flat_map(|l| crate::preview::wrap(Line::raw(clean(l)), r.width as usize, 0))
                .collect();
            *scroll = (*scroll).min(v.len().saturating_sub(r.height as usize));
            f.render_widget(Paragraph::new(v).scroll((*scroll as u16, 0)), r);
        }
        Modal::Drop { items, dest, sel, at } => {
            let to = short_path(&dest.display().to_string(), 40);
            let w = (to.width() as u16 + 8).clamp(30, 50).min(area.width);
            let r = Rect {
                x: at.x.min(area.right().saturating_sub(w)),
                y: at.y.min(area.bottom().saturating_sub(5)),
                width: w,
                height: 5.min(area.height),
            };
            f.render_widget(Clear, r);
            let t = title("", &trf!("В {to}", "To {to}"), true, &p);
            let b = Line::styled(trf!(" объектов: {} ", " items: {} ", items.len()), Style::new().fg(p.muted));
            let inner = frame(f, r, t, Some(b), true, &p);
            a.areas.menu = inner;
            list(f, inner, &crate::drag::DROP_CHOICES.map(|s| lang::label(s).to_string()), Some(*sel), &p);
        }
        Modal::Exec { path, sel } => {
            let n = clean(&path.file_name().unwrap_or_default().to_string_lossy());
            let r = popup(f, area, 56, 5, &trf!("Запустить {n}", "Run {n}"), tr!("Enter — выбрать, Esc — отмена", "Enter to select, Esc to cancel"), &p);
            let v = [tr!("Во встроенном терминале", "In the built-in terminal"), tr!("На весь экран, свернув easy-tui", "Full screen, hiding easy-tui"), tr!("Открыть в редакторе", "Open in the editor")].map(String::from);
            list(f, r, &v, Some(*sel), &p);
        }
        Modal::Compress { names, name, format, level, password, field } => {
            let r = popup(f, area, 64, 7, &trf!("Сжать, объектов: {}", "Compress, items: {}", names.len()), tr!("Tab — поле, ◂▸ — значение, Enter — сжать", "Tab for field, ◂▸ for value, Enter to compress"), &p);
            edit_line(f, row(r, 0), tr!("Имя       ", "Name      "), name, *field == 0, false, &p);
            f.render_widget(option_line(tr!("Формат    ", "Format    "), FORMATS[*format], *field == 1, &p), row(r, 1));
            let lv = match *level {
                0 => tr!("0 без сжатия", "0 store only").into(),
                1..=3 => trf!("{level} быстро", "{level} fast"),
                4..=6 => trf!("{level} обычно", "{level} normal"),
                _ => trf!("{level} плотно", "{level} best"),
            };
            f.render_widget(option_line(tr!("Уровень   ", "Level     "), &lv, *field == 2, &p), row(r, 2));
            if FORMATS[*format].starts_with("tar") {
                f.render_widget(Line::styled(tr!("Пароль    только для 7z и zip", "Password  7z and zip only"), Style::new().fg(p.muted)), row(r, 3));
            } else {
                edit_line(f, row(r, 3), tr!("Пароль    ", "Password  "), password, *field == 3, true, &p);
            }
        }
        Modal::Extract { archives, to, overwrite, password, field, note, .. } => {
            let t = match archives.as_slice() {
                [x] => trf!("Распаковать {}", "Extract {}", clean(&x.file_name().unwrap_or_default().to_string_lossy())),
                v => trf!("Распаковать, архивов: {}", "Extract, archives: {}", v.len()),
            };
            let r = popup(f, area, 64, 6, &t, tr!("Tab — поле, ◂▸ — значение, Enter — начать", "Tab for field, ◂▸ for value, Enter to start"), &p);
            let t = if *to == ExtractTo::Here { tr!("в текущую папку", "the current folder") } else { tr!("в подпапку с именем архива", "a subfolder named after the archive") };
            f.render_widget(option_line(tr!("Куда       ", "To         "), t, *field == 0, &p), row(r, 0));
            let c = if *overwrite { tr!("заменять", "replace") } else { tr!("добавлять _1", "add _1") };
            f.render_widget(option_line(tr!("Совпадения ", "Conflicts  "), c, *field == 1, &p), row(r, 1));
            edit_line(f, row(r, 2), tr!("Пароль     ", "Password   "), password, *field == 2, true, &p);
            f.render_widget(Line::styled(note.clone(), Style::new().fg(p.red)), row(r, 3));
        }
        Modal::GoTo { edit, items, sel, .. } => {
            let r = popup(f, area, 80, 16, tr!("Перейти", "Go to"), tr!("Tab — дополнить, ↑↓ — выбрать, Enter — перейти", "Tab to complete, ↑↓ to select, Enter to go"), &p);
            edit_line(f, row(r, 0), "cd ", edit, true, false, &p);
            list(f, Rect { y: r.y + 1, height: r.height.saturating_sub(1), ..r }, items, *sel, &p);
        }
        Modal::Find(x) => finder(f, a, area, x),
        Modal::Grep(x) => grep(f, a, area, x),
        Modal::Stores(x) => stores(f, a, area, x),
        Modal::Tool(x) => crate::tools_ui::draw(f, a, area, x),
    }
    a.modal = Some(m);
}

/// Подсветка места, куда упадут файлы, и подпись у курсора.
fn drag(f: &mut Frame, a: &App) {
    let Some(d) = a.drag.as_ref().filter(|_| a.modal.is_none()) else { return };
    let p = &a.pal;
    let screen = f.area();
    let buf = f.buffer_mut();
    if let Some(t) = &d.target {
        let r = t.rect.intersection(screen);
        for y in r.top()..r.bottom() {
            for x in r.left()..r.right() {
                let edge = y == r.top() || y + 1 == r.bottom() || x == r.left() || x + 1 == r.right();
                if t.fill {
                    buf[(x, y)].set_style(Style::new().fg(p.bg).bg(p.aqua));
                } else if edge {
                    buf[(x, y)].set_fg(p.aqua);
                }
            }
        }
    }
    if d.origin == Origin::Outbound && d.target.is_none() {
        return; // курсор снаружи
    }
    let what = if d.origin == Origin::Foreign { tr!("файлы", "files").to_string() } else { crate::drag::title(&d.items) };
    let s = match d.target.as_ref().map(|t| &t.place) {
        Some(Place::Dir(to)) => format!(" {} → {} ", fit(&what, what.width().min(24)), short_path(&to.display().to_string(), 28)),
        Some(Place::Terminal) => trf!(" {} → в терминал ", " {} → terminal ", fit(&what, what.width().min(24))),
        None => format!(" {} ", fit(&what, what.width().min(40))),
    };
    let w = (s.width() as u16).min(screen.width);
    let y = if d.at.y + 1 < screen.height { d.at.y + 1 } else { d.at.y.saturating_sub(1) };
    let r = Rect { x: (d.at.x + 1).min(screen.width - w), y, width: w, height: 1 };
    let c = if d.target.is_some() { p.yellow } else { p.muted };
    f.render_widget(Line::styled(s, Style::new().fg(p.bg).bg(c).add_modifier(Modifier::BOLD)), r);
}

fn finder(f: &mut Frame, a: &App, area: Rect, x: &Finder) {
    let p = &a.pal;
    let n = x.items.try_lock().map_or(String::new(), |v| trf!(" из {}", " of {}", v.len()));
    let state = if x.walking { format!(" {}", SPIN[a.anim % 8]) } else { String::new() };
    let r = popup(f, area, 100, area.height * 3 / 4, &x.title, &format!("{}{n}{state}", x.total), p);
    edit_line(f, row(r, 0), "> ", &x.edit, true, false, p);
    let mut top = 1;
    if let Some(w) = &x.warn {
        f.render_widget(Line::styled(w.clone(), Style::new().fg(p.orange)), row(r, 1));
        top = 2;
    }
    list(f, Rect { y: r.y + top, height: r.height.saturating_sub(top), ..r }, &x.shown, Some(x.sel), p);
}

/// Поиск текста внутри файлов: запрос сверху, под ним найденные строки.
fn grep(f: &mut Frame, a: &App, area: Rect, x: &Grep) {
    let p = &a.pal;
    let w = area.width.saturating_sub(6).max(100);
    let n = x.files.load(std::sync::atomic::Ordering::Relaxed);
    let found = trf!("строк: {} · файлов просмотрено: {n}", "lines: {} · files searched: {n}", x.hits.len());
    let bottom = match (x.edit.text.is_empty(), x.busy) {
        (true, _) => tr!("Esc — закрыть", "Esc to close").into(),
        (_, true) => trf!("{found} · ищу {}", "{found} · searching {}", SPIN[a.anim % 8]),
        _ if x.hits.is_empty() => found,
        _ => trf!("{found} · ↑↓ и Enter — перейти к строке", "{found} · ↑↓ and Enter to go to a line"),
    };
    let place = short_path(&x.base.display().to_string(), (w as usize).min(area.width as usize) / 2);
    let r = popup(f, area, w, area.height * 3 / 4, &trf!("Поиск текста в файлах из {place}", "Search inside files in {place}"), &bottom, p);
    edit_line(f, row(r, 0), tr!("Найти: ", "Find: "), &x.edit, true, false, p);
    let muted = |s: &str| Line::styled(s.to_string(), Style::new().fg(p.muted));
    if x.edit.text.is_empty() {
        for (i, s) in [
            tr!("Печатайте — строки с этим текстом появятся здесь сами.", "Start typing: matching lines appear here as you type."),
            tr!("Поиск идёт внутри всех файлов этой папки и вложенных в неё.", "Searches inside every file in this folder and its subfolders."),
            tr!("Строчными буквами — без учёта регистра. Можно регулярное выражение: error|warning", "Lowercase ignores case. Regular expressions work: error|warning"),
        ]
        .iter()
        .enumerate()
        {
            put(f, r, i + 2, muted(s));
        }
        return;
    }
    let note = x.note.as_deref().or((x.busy && x.hits.is_empty()).then_some(tr!("ищу…", "searching…")));
    if let Some(s) = note {
        f.render_widget(Line::styled(s.to_string(), Style::new().fg(p.orange)), row(r, 1));
    }
    let body = Rect { y: r.y + 2, height: r.height.saturating_sub(2), ..r };
    let off = window(x.sel, body.height as usize, x.hits.len());
    for (i, h) in x.hits.iter().enumerate().skip(off).take(body.height as usize) {
        put(f, body, i - off, hit_line(h, i == x.sel, body.width as usize, p));
    }
}

/// `путь:строка текст` с подсветкой найденного.
fn hit_line(h: &Hit, on: bool, w: usize, p: &Palette) -> Line<'static> {
    let bg = Style::new().bg(if on { p.cursor } else { p.panel });
    let path = short_path(&clean(&h.path), (w / 3).max(16));
    let num = format!(":{} ", h.line);
    let room = w.saturating_sub(2 + path.width() + num.width());
    let (a, b) = h.mark;
    // найденное должно быть видно, даже если оно далеко в строке
    let from = if h.text.chars().take(b).collect::<String>().width() > room { a.saturating_sub(room / 3) } else { 0 };
    let text: Vec<char> = fit(&h.text.chars().skip(from).collect::<String>(), room).chars().collect();
    let (a, b) = (a.saturating_sub(from).min(text.len()), b.saturating_sub(from).min(text.len()));
    let part = |r: std::ops::Range<usize>| text[r].iter().collect::<String>();
    Line::from(vec![
        Span::styled(if on { "> " } else { "  " }, bg.fg(p.yellow)),
        Span::styled(path, bg.fg(p.aqua)),
        Span::styled(num, bg.fg(p.muted)),
        Span::styled(part(0..a), bg.fg(p.fg)),
        Span::styled(part(a..b), bg.fg(p.orange).add_modifier(Modifier::BOLD)),
        Span::styled(part(b..text.len()), bg.fg(p.fg)),
    ])
}

fn help(f: &mut Frame, a: &App, area: Rect, h: &mut Help) {
    let p = &a.pal;
    let hint = tr!("↑↓ и Enter — выполнить, Esc — закрыть", "↑↓ and Enter to run, Esc to close");
    let r = popup(f, area, 86, area.height.saturating_sub(2), tr!("Команды и клавиши", "Commands and keys"), hint, p);
    edit_line(f, row(r, 0), tr!("Найти: ", "Find: "), &h.filter, true, false, p);
    h.body = Rect { y: r.y + 2, height: r.height.saturating_sub(2), ..r };
    let (rows, w) = (h.body.height as usize, r.width as usize);
    h.scroll(rows);
    if h.lines.is_empty() {
        return put(f, h.body, 0, Line::styled(tr!("ничего не нашлось, попробуйте другое слово", "nothing found, try another word"), Style::new().fg(p.muted)));
    }
    for (y, i) in (h.top..h.lines.len()).take(rows).enumerate() {
        let Some(n) = h.lines[i] else {
            // название раздела стоит прямо над его первой командой
            if let Some(c) = h.lines.get(i + 1).copied().flatten().map(|n| h.rows[n].category) {
                put(f, h.body, y, Line::styled(c, Style::new().fg(p.orange).add_modifier(Modifier::BOLD)));
            }
            continue;
        };
        let (x, on) = (&h.rows[n], i == h.sel);
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        put(f, h.body, y, Line::from(vec![
            Span::styled(if on { "> " } else { "  " }, bg.fg(p.orange)),
            Span::styled(fit(&x.keys, 20), bg.fg(p.yellow)),
            Span::styled(fit(&format!(" {}", clean(&x.title)), w.saturating_sub(22)), bg.fg(if on { p.yellow } else { p.fg })),
        ]));
    }
}

/// Частые папки: сначала имя, следом весь путь.
fn frequent(f: &mut Frame, a: &App, area: Rect, x: &mut Frequent) {
    let p = &a.pal;
    let hint = tr!("Enter — перейти, Delete — забыть папку, Esc — закрыть", "Enter to go, Delete to forget a folder, Esc to close");
    let r = popup(f, area, 90, area.height * 2 / 3, tr!("Частые папки", "Frequent folders"), hint, p);
    edit_line(f, row(r, 0), "> ", &x.edit, true, false, p);
    x.body = Rect { y: r.y + 2, height: r.height.saturating_sub(2), ..r };
    let h = x.body.height as usize;
    x.top = window(x.sel, h, x.shown.len());
    if x.shown.is_empty() {
        let s = match (x.busy, x.edit.text.is_empty()) {
            (true, _) => tr!("загрузка…", "loading…"),
            (_, true) => tr!("Здесь появятся папки, в которых вы бываете.", "Folders you visit will appear here."),
            _ => tr!("ничего не нашлось", "nothing found"),
        };
        return put(f, x.body, 0, Line::styled(s, Style::new().fg(p.muted)));
    }
    let w = r.width as usize;
    let name = |d: &std::path::Path| clean(&d.file_name().unwrap_or(d.as_os_str()).to_string_lossy());
    let col = x.shown.iter().take(50).map(|d| name(d).width()).max().unwrap_or(0).clamp(8, w / 3) + 2;
    for (i, d) in x.shown.iter().enumerate().skip(x.top).take(h) {
        let on = i == x.sel;
        let bg = Style::new().bg(if on { p.cursor } else { p.panel });
        put(f, x.body, i - x.top, Line::from(vec![
            Span::styled(if on { "> " } else { "  " }, bg.fg(p.orange)),
            Span::styled(fit(&name(d), col), bg.fg(if on { p.yellow } else { p.blue }).add_modifier(Modifier::BOLD)),
            Span::styled(fit(&short_path(&d.display().to_string(), w.saturating_sub(col + 2)), w.saturating_sub(col + 2)), bg.fg(p.muted)),
        ]));
    }
}

/// Хранилища: список, выбор вида, форма подключения.
fn stores(f: &mut Frame, a: &App, area: Rect, w: &Stores) {
    let p = &a.pal;
    let mark = |on: bool, s: String, width: usize| {
        let st = Style::new().fg(if on { p.yellow } else { p.fg }).bg(if on { p.cursor } else { p.panel });
        Line::styled(fit(&format!("{} {s}", if on { ">" } else { " " }), width), st)
    };
    // внизу окна: чем заняты, ошибка или подсказка, с переносом по ширине
    let mut tail: Vec<Line> = vec![];
    let mut say = |s: &str, c, width: usize| tail.extend(wrap(s, width).into_iter().map(|l| Line::styled(l, Style::new().fg(c))));
    let width = 76.min(area.width).saturating_sub(4) as usize;
    if let Some(b) = &w.busy {
        say(&format!("{} {b}…", SPIN[a.anim % 8]), p.aqua, width);
        if let Some(l) = &w.link {
            say(tr!("Если браузер не открылся, перейдите по ссылке:", "If the browser did not open, follow this link:"), p.muted, width);
            say(l, p.blue, width);
        }
    } else if let Some((s, bad)) = &w.note {
        say(&clean(s), if *bad { p.red } else { p.green }, width);
    }
    let (title, bottom, rows) = match w.view {
        View::List => (tr!("Хранилища", "Storage").to_string(), tr!("Enter — открыть, n — новое, x — отключить, d — забыть", "Enter to open, n for new, x to disconnect, d to forget"), w.items.len() + 1),
        View::Kinds => (tr!("Новое подключение", "New connection").into(), tr!("Enter — выбрать, Esc — назад", "Enter to select, Esc to go back"), KINDS.len()),
        View::Form => {
            let k = &KINDS[w.kind];
            if w.busy.is_none() && w.note.is_none() {
                say(&k.hint(), p.muted, width);
            }
            (lang::label(k.title).into(), if w.busy.is_some() { tr!("Esc — прервать", "Esc to cancel") } else { tr!("Tab — поле, Enter — подключить, Esc — назад", "Tab for field, Enter to connect, Esc to go back") }, k.fields.len() + 1)
        }
    };
    let extra = if tail.is_empty() { 0 } else { tail.len() + 1 };
    let r = popup(f, area, 76, (rows + extra + 2) as u16, &title, bottom, p);
    let room = (r.height as usize).saturating_sub(extra).max(1);
    let body = Rect { height: (room as u16).min(r.height), ..r };
    match w.view {
        View::List => {
            let off = window(w.sel, room, rows);
            for i in off..rows.min(off + room) {
                let s = match w.items.get(i) {
                    Some(x) => {
                        let kind = KINDS.iter().find(|k| matches!(k.how, How::Rclone(t) if t == x.kind)).map_or(x.kind.as_str(), |k| lang::label(k.title));
                        let kind = if x.nfs { "NFS" } else { kind };
                        format!("{} {}  {}", if x.mounted { "●" } else { "○" }, fit(&clean(&x.name), 24), clean(kind))
                    }
                    None => tr!("+ Новое подключение", "+ New connection").into(),
                };
                put(f, body, i - off, mark(i == w.sel, s, r.width as usize));
            }
        }
        View::Kinds => {
            let off = window(w.kind, room, rows);
            for (i, k) in KINDS.iter().enumerate().skip(off).take(room) {
                put(f, body, i - off, mark(i == w.kind, lang::label(k.title).into(), r.width as usize));
            }
        }
        View::Form => {
            let off = window(w.field, room, rows);
            let fields = &KINDS[w.kind].fields;
            for i in off..rows.min(off + room) {
                let (label, secret) = match i.checked_sub(1) {
                    None => (tr!("Название *", "Name *").to_string(), false),
                    Some(n) => (format!("{}{}", lang::label(fields[n].label), if fields[n].required { " *" } else { "" }), fields[n].secret),
                };
                let label = format!("{} ", fit(&label, 16));
                let line = Rect { y: body.y + (i - off) as u16, height: 1, ..body };
                match i.checked_sub(1).map(|n| fields[n].choice).filter(|c| !c.is_empty()) {
                    Some(c) => f.render_widget(option_line(&label, lang::label(c[w.picks[i]].1), i == w.field, p), line),
                    None => edit_line(f, line, &label, &w.form[i], i == w.field, secret, p),
                }
            }
        }
    }
    for (i, l) in tail.into_iter().enumerate() {
        put(f, r, room + 1 + i, l);
    }
}

/// Перенос по словам; слишком длинное слово режется.
fn wrap(s: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out = vec![String::new()];
    for word in s.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while !word.is_empty() {
            let cur = out.last_mut().expect("not empty");
            let used = cur.width();
            let gap = usize::from(used > 0);
            let len: usize = word.iter().map(|c| unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0)).sum();
            if used + gap + len <= w {
                if gap > 0 {
                    cur.push(' ');
                }
                cur.extend(word.drain(..));
            } else if used > 0 {
                out.push(String::new());
            } else {
                cur.extend(word.drain(..w.min(word.len()) / 2 * 2));
                out.push(String::new());
            }
        }
    }
    out.retain(|l| !l.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn wraps_words_and_long_links() {
        assert_eq!(wrap("один два три", 9), ["один два", "три"]);
        let l = "x".repeat(25);
        assert_eq!(wrap(&format!("ссылка {l}"), 10).concat(), format!("ссылка{l}"));
        assert!(wrap("", 10).is_empty());
    }

    #[test]
    fn preview_width_keeps_room_for_files() {
        use super::preview_width;
        assert_eq!([preview_width(59, Some(500)), preview_width(120, None), preview_width(70, None)], [0, 40, 28]);
        assert_eq!([preview_width(100, Some(0)), preview_width(100, Some(1000)), preview_width(100, Some(500))], [16, 76, 50]);
    }
}
