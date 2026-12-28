//! Отрисовка окон из `tools.rs`.
use crate::app::App;
use crate::markdown::fit;
use crate::preview::clean;
#[cfg(unix)]
use crate::tools::{Perms, COL, LABEL};
use crate::tools::{dupe_rows, Tool, What};
use crate::theme::{lerp, Palette};
#[cfg(unix)]
use crate::ui::edit_line;
use crate::ui::{popup, put, row, short_path, window, SPIN};
use easy_tui_core::dupes::Progress;
use easy_tui_core::entry::human_size;
use easy_tui_core::sync::Why;
use easy_tui_core::{tr, trf};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use unicode_width::UnicodeWidthStr;

fn percent(p: &Progress) -> String {
    match p.total.load(Relaxed) {
        0 => String::new(),
        t => format!("{}%", (p.done.load(Relaxed) * 100 / t).min(100)),
    }
}

fn short(p: &Path, w: usize) -> String {
    short_path(&p.display().to_string(), w)
}

/// Строка из частей: левая ужимается, правая видна целиком.
fn split(left: Vec<(String, Color)>, right: Vec<(String, Color)>, on: bool, w: usize, p: &Palette) -> Line<'static> {
    let bg = Style::new().bg(if on { p.cursor } else { p.panel });
    let r: usize = right.iter().map(|x| x.0.width()).sum();
    let mut room = w.saturating_sub(r + 2);
    let mut v = vec![Span::styled(if on { "> " } else { "  " }, bg.fg(p.orange))];
    for (s, c) in left {
        let s = if s.width() > room { fit(&s, room) } else { s };
        room -= s.width().min(room);
        v.push(Span::styled(s, bg.fg(c)));
    }
    v.push(Span::styled(" ".repeat(room), bg));
    v.extend(right.into_iter().map(|(s, c)| Span::styled(s, bg.fg(c))));
    Line::from(v)
}

pub fn draw(f: &mut Frame, a: &App, area: Rect, t: &mut Tool) {
    let p = &a.pal;
    #[cfg(unix)]
    if let What::Perms(x) = &t.what {
        let h = if x.has_dirs { 12 } else { 11 };
        let title = match x.items.as_slice() {
            [i] => trf!("Права: {}", "Permissions: {}", clean(&i.file_name().unwrap_or_default().to_string_lossy())),
            v => trf!("Права, объектов: {}", "Permissions, items: {}", v.len()),
        };
        let r = popup(f, area, 56, h, &title, tr!("Space или мышь — галочка, Enter — применить", "Space or mouse to toggle, Enter to apply"), p);
        t.body = r;
        return perms(f, r, x, &t.note, p);
    }
    if let What::Clash(_) = &t.what {
        return crate::paste::draw(f, area, t, p);
    }
    let spin = if t.busy { format!(" {}", SPIN[a.anim % 8]) } else { String::new() };
    let half = (area.width as usize).min(110) / 2;
    let base = short(&t.base, half);
    let (title, keys) = match &t.what {
        What::Usage { dir, map, .. } => (
            trf!("Что занимает место: {} — {}", "Disk usage: {} — {}", short(dir, half), human_size(map.total(dir))),
            tr!("Enter — войти, ← — назад, d — в корзину, D — удалить, r — заново", "Enter to open, ← back, d trash, D delete, r rescan"),
        ),
        What::Sums { check: true, .. } => (trf!("Проверка SHA-256: {base}", "SHA-256 check: {base}"), tr!("Enter — перейти к файлу, Esc — закрыть", "Enter to go to the file, Esc to close")),
        What::Sums { .. } => (trf!("SHA-256: {base}", "SHA-256: {base}"), tr!("y — скопировать, s — в SHA256SUMS.txt, вставьте сумму для сверки", "y to copy, s to save SHA256SUMS.txt, paste a checksum to compare")),
        What::Dupes { .. } => (trf!("Одинаковые файлы: {base}", "Duplicate files: {base}"), tr!("Space — отметить, a — все лишние, d — в корзину, Enter — к файлу", "Space to mark, a all extras, d trash, Enter to go to the file")),
        What::Sync { dst, .. } => (
            trf!("Скопировать новое: {} → {}", "Copy new files: {} → {}", short(&t.base, half.saturating_sub(14)), short(dst, half.saturating_sub(14))),
            if a.panels.len() > 2 {
                tr!("Enter — начать, Space — отметить, a — все, Tab — обратно, o — другая панель", "Enter to start, Space to mark, a all, Tab to swap, o other panel")
            } else {
                tr!("Enter — начать, Space — отметить, a — все, Tab — поменять местами", "Enter to start, Space to mark, a all, Tab to swap")
            },
        ),
        What::Clash(_) => return,
        #[cfg(unix)]
        What::Perms(_) => return,
    };
    let r = popup(f, area, 110, area.height * 3 / 4, &title, keys, p);
    let (head, c) = match (&t.ask, &t.note) {
        (Some((s, ..)), _) => (trf!("{s}  Enter или y — да, Esc — нет", "{s}  Enter or y for yes, Esc for no"), p.orange),
        (_, Some((s, bad))) => (clean(s), if *bad { p.red } else { p.green }),
        _ => (summary(t) + &spin, p.muted),
    };
    f.render_widget(Line::styled(fit(&head, r.width as usize), Style::new().fg(c)), row(r, 0));
    t.body = Rect { y: r.y + 1, height: r.height.saturating_sub(1), ..r };
    let (h, w) = (t.body.height as usize, t.body.width as usize);
    t.top = window(t.sel, h, t.len());
    if let What::Dupes { groups, .. } = &t.what {
        let rows = dupe_rows(groups);
        for (n, (g, i)) in rows.iter().enumerate().skip(t.top).take(h) {
            put(f, t.body, n - t.top, dupe_line(t, *g, *i, n == t.sel, w, p));
        }
        return;
    }
    for n in t.top..(t.top + h).min(t.len()) {
        put(f, t.body, n - t.top, line(t, n, w, p));
    }
}

fn summary(t: &Tool) -> String {
    match &t.what {
        What::Usage { map, .. } => trf!("просмотрено файлов: {}", "files scanned: {}", map.files.load(Relaxed)),
        What::Sums { rows, check, expect, progress } => {
            let pct = if t.busy { percent(progress) } else { String::new() };
            if *check {
                let good = rows.iter().filter(|r| matches!((&r.got, &r.want), (Some(Ok(g)), Some(w)) if g == w)).count();
                let done = rows.iter().filter(|r| r.got.is_some()).count();
                return match (t.busy, good == rows.len()) {
                    (true, _) => trf!("проверено {done} из {} {pct}", "checked {done} of {} {pct}", rows.len()),
                    (_, true) => trf!("всё совпало, файлов: {good}", "all match, files: {good}"),
                    _ => trf!("совпало {good} из {}", "{good} of {} match", rows.len()),
                };
            }
            if !expect.text.is_empty() && !t.busy {
                let h = expect.get();
                return match rows.iter().find(|r| matches!(&r.got, Some(Ok(g)) if *g == h)) {
                    Some(r) => trf!("✓ совпадает: {}", "✓ matches: {}", clean(&r.name)),
                    None => tr!("✗ вставленная сумма не совпала ни с одним файлом", "✗ the pasted checksum does not match any file").into(),
                };
            }
            trf!("файлов: {} {pct}", "files: {} {pct}", rows.len())
        }
        What::Dupes { groups, marks, progress } => {
            if t.busy {
                return trf!("просмотрено файлов: {} {}", "files scanned: {} {}", progress.files.load(Relaxed), percent(progress));
            }
            if groups.is_empty() {
                return tr!("одинаковых файлов нет", "no duplicate files").into();
            }
            let waste: u64 = groups.iter().map(|g| g.size * (g.files.len() as u64 - 1)).sum();
            let on: u64 = groups.iter().map(|g| g.size * g.files.iter().filter(|f| marks.contains(&f.path)).count() as u64).sum();
            trf!("групп: {}, лишнего: {}, отмечено {} ({})", "groups: {}, extra: {}, marked {} ({})", groups.len(), human_size(waste), marks.len(), human_size(on))
        }
        What::Sync { rows, report, files, .. } => {
            if t.busy {
                return trf!("сравниваю, файлов: {}", "comparing, files: {}", files.load(Relaxed));
            }
            let on = rows.iter().filter(|r| r.1);
            let (n, size) = on.fold((0, 0), |(n, s), r| (n + 1, s + r.0.size));
            let extra = if report.extra > 0 { trf!(" · только в приёмнике: {}, останутся", " · only in the destination: {}, will stay", report.extra) } else { String::new() };
            if rows.is_empty() {
                return trf!("копировать нечего, одинаковых: {}{extra}", "nothing to copy, identical: {}{extra}", report.same);
            }
            trf!("будет скопировано {n} ({}) · одинаковых: {}{extra}", "to copy: {n} ({}) · identical: {}{extra}", human_size(size), report.same)
        }
        What::Clash(_) => String::new(),
        #[cfg(unix)]
        What::Perms(_) => String::new(),
    }
}

fn check(on: bool) -> &'static str {
    if on { "[x] " } else { "[ ] " }
}

fn dupe_line(t: &Tool, g: usize, i: Option<usize>, on: bool, w: usize, p: &Palette) -> Line<'static> {
    let What::Dupes { groups, marks, .. } = &t.what else { return Line::default() };
    let x = &groups[g];
    let Some(f) = i.map(|i| &x.files[i]) else {
        return Line::styled(trf!("{} × {}", "{} × {}", x.files.len(), human_size(x.size)), Style::new().fg(p.aqua).add_modifier(Modifier::BOLD));
    };
    let m = marks.contains(&f.path);
    let name = clean(&f.path.strip_prefix(&t.base).unwrap_or(&f.path).display().to_string());
    split(vec![(check(m).into(), p.orange), (name, if m { p.muted } else { p.fg })], vec![(format!("  {}", crate::preview::fmt_time(f.mtime)), p.muted)], on, w, p)
}

fn line(t: &Tool, n: usize, w: usize, p: &Palette) -> Line<'static> {
    let on = n == t.sel;
    match &t.what {
        What::Usage { rows, map, dir, .. } => {
            let r = &rows[n];
            let name = clean(&r.path.file_name().unwrap_or_default().to_string_lossy()) + if r.is_dir { "/" } else { "" };
            let c = if r.is_dir { p.blue } else { p.fg };
            if r.foreign {
                return split(vec![(name, c)], vec![(tr!("другой диск ", "another disk ").into(), p.muted)], on, w, p);
            }
            let bw = (w / 4).clamp(8, 24);
            // полоса — доля от самого большого, процент — от всей папки
            let full = (r.size * bw as u64).div_ceil(rows[0].size.max(1)) as usize;
            let pct = r.size * 100 / map.total(dir).max(1);
            let mut right: Vec<(String, Color)> = (0..bw)
                .map(|x| if x < full { ("█".to_string(), lerp(p.progress_grad, x as f32 / bw as f32)) } else { ("░".to_string(), p.border) })
                .collect();
            right.push((format!(" {pct:>3}% {:>6} ", human_size(r.size)), p.yellow));
            split(vec![(name, c)], right, on, w, p)
        }
        What::Sums { rows, expect, .. } => {
            let r = &rows[n];
            let name = clean(&r.name);
            let (s, c) = match (&r.got, &r.want) {
                (None, _) => ("…".to_string(), p.muted),
                (Some(Err(e)), _) => (clean(e), p.red),
                (Some(Ok(g)), Some(x)) if g == x => (tr!("совпадает", "OK").into(), p.green),
                (Some(Ok(_)), Some(_)) => (tr!("НЕ СОВПАДАЕТ", "DOES NOT MATCH").into(), p.red),
                (Some(Ok(g)), None) => (g.clone(), if *g == expect.get() { p.green } else { p.muted }),
            };
            // сумму целиком показываем, если рядом остаётся место для имени
            let s = if s.width() + 20 > w { fit(&s, w.saturating_sub(20)) } else { s };
            split(vec![(name, p.fg)], vec![(format!("  {s} "), c)], on, w, p)
        }
        What::Sync { rows, .. } => {
            let (d, m) = &rows[n];
            let (s, c) = match d.why {
                Why::New => (tr!("новый", "new"), p.green),
                Why::Changed => (tr!("изменён", "changed"), p.yellow),
                Why::Older => (tr!("там новее", "newer there"), p.red),
            };
            let name = clean(&d.rel.display().to_string()) + if d.is_dir { "/" } else { "" };
            split(vec![(check(*m).into(), p.orange), (name, if *m { p.fg } else { p.muted })], vec![(format!("  {s}"), c), (format!(" {:>6} ", human_size(d.size)), p.muted)], on, w, p)
        }
        _ => Line::default(),
    }
}

#[cfg(unix)]
fn perms(f: &mut Frame, r: Rect, x: &Perms, note: &Option<(String, bool)>, p: &Palette) {
    let lab = |s: &str| fit(s, LABEL as usize);
    let col = |s: &str| fit(s, COL as usize);
    let head = [tr!("чтение", "read"), tr!("запись", "write"), tr!("запуск", "run")].map(col).concat();
    put(f, r, 0, Line::styled(format!("{}{head}", lab("")), Style::new().fg(p.muted)));
    for (y, s) in [tr!("Владелец", "Owner"), tr!("Группа", "Group"), tr!("Остальные", "Others")].iter().enumerate() {
        let mut v = vec![Span::styled(lab(s), Style::new().fg(p.fg))];
        for c in 0..3 {
            let i = y * 3 + c;
            let (m, color) = match x.bits[i] {
                Some(true) => ("[x]", p.green),
                Some(false) => ("[ ]", p.fg),
                None => ("[~]", p.orange),
            };
            let st = Style::new().fg(color);
            let st = if x.field == i { st.fg(p.yellow).bg(p.cursor).add_modifier(Modifier::BOLD) } else { st };
            v.push(Span::styled(m, st));
            v.push(Span::raw(" ".repeat(COL as usize - 3)));
        }
        put(f, r, y + 1, Line::from(v));
    }
    let last = row(r, 5);
    edit_line(f, last, &lab(tr!("Владелец", "Owner")), &x.owner, x.field == 9, false, p);
    edit_line(f, row(r, 6), &lab(tr!("Группа", "Group")), &x.group, x.field == 10, false, p);
    if x.has_dirs {
        let st = Style::new().fg(if x.field == 11 { p.yellow } else { p.fg });
        put(f, r, 7, Line::styled(format!("{}{}", check(x.recursive), tr!("вместе со всем содержимым", "and everything inside")), st));
    }
    let y = if x.has_dirs { 9 } else { 8 };
    let l = match note {
        Some((s, _)) => Line::styled(clean(s), Style::new().fg(p.red)),
        None if x.bits.contains(&None) => Line::styled(tr!("[~] — у файлов по-разному, останется как есть", "[~] differs between files and will be kept"), Style::new().fg(p.muted)),
        None => {
            let m = easy_tui_core::perms::apply(x.special, &x.bits);
            Line::styled(trf!("Итог: {m:03o}  {}", "Result: {m:03o}  {}", crate::preview::mode_string(m)), Style::new().fg(p.aqua))
        }
    };
    put(f, r, y, l);
}
