//! Окна инструментов: что занимает место, контрольные суммы, дубликаты, синхронизация папок, права.
use crate::app::{App, Modal, Msg};
use crate::edit::Edit;
use crate::paste::Pending;
use easy_tui_core::dupes::{self, Group};
use easy_tui_core::entry::human_size;
use easy_tui_core::keymap::{Code, Key};
#[cfg(unix)]
use easy_tui_core::perms;
use easy_tui_core::storage;
use easy_tui_core::sums;
use easy_tui_core::sync::{self, Diff, Report, Why};
use easy_tui_core::tasks::{Job, Task};
use easy_tui_core::usage::{self, Usage};
use easy_tui_core::{tr, trf, CancellationToken};
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

/// Файлы и их размеры.
pub type Items = Vec<(PathBuf, u64)>;

pub struct Tool {
    pub gen: u64,
    pub base: PathBuf,
    pub sel: usize,
    pub busy: bool,
    pub note: Option<(String, bool)>,
    /// Вопрос перед удалением: текст, корзина ли это и что удаляется.
    pub ask: Option<(String, bool, Items)>,
    /// Начатые удаления: номер операции и её файлы.
    removing: Vec<(u64, Items)>,
    pub what: What,
    /// Где на экране строки списка и какая из них первая.
    pub body: Rect,
    pub top: usize,
    cancel: CancellationToken,
}

impl Drop for Tool {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub enum What {
    Usage { map: Arc<Usage>, dir: PathBuf, rows: Vec<usage::Item>, focus: Option<PathBuf> },
    Sums { rows: Vec<Sum>, check: bool, expect: Edit, progress: Arc<dupes::Progress> },
    Dupes { groups: Vec<Group>, marks: HashSet<PathBuf>, progress: Arc<dupes::Progress> },
    Sync { dst: PathBuf, panels: (u64, u64), rows: Vec<(Diff, bool)>, report: Report, files: Arc<AtomicU64> },
    Clash(Pending),
    #[cfg(unix)]
    Perms(Box<Perms>),
}

pub struct Sum {
    pub name: String,
    pub path: PathBuf,
    /// Ожидаемая сумма из списка.
    pub want: Option<String>,
    pub got: Option<Result<String, String>>,
}

#[cfg(unix)]
pub struct Perms {
    pub items: Vec<PathBuf>,
    pub bits: perms::Bits,
    /// setuid, setgid и sticky: здесь не меняются, но показываются.
    pub special: u32,
    pub owner: Edit,
    pub group: Edit,
    was: (String, String),
    pub has_dirs: bool,
    pub recursive: bool,
    /// 0–8 галочки, 9 владелец, 10 группа, 11 «вместе с содержимым».
    pub field: usize,
    digits: String,
}

pub enum Done {
    Tick,
    Items(PathBuf, Result<Vec<usage::Item>, String>),
    Finished,
    Sums(Vec<Sum>),
    Sum(usize, Result<String, String>),
    Dupes(Vec<Group>),
    Gone(Vec<PathBuf>),
    Sync(Result<Report, String>),
    Remove(bool, Items),
    Note(String, bool),
}

/// Ширина подписи и столбца в таблице прав.
#[cfg(unix)]
pub const LABEL: u16 = 13;
#[cfg(unix)]
pub const COL: u16 = 9;

fn rel(p: &Path, base: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).display().to_string()
}

/// Первая похожая на SHA-256 последовательность в тексте.
fn find_hash(s: &str) -> Option<String> {
    s.split(|c: char| !c.is_ascii_hexdigit()).find(|x| x.len() == 64).map(str::to_lowercase)
}

/// Строки окна дубликатов: группа и файл в ней, `None` — заголовок группы.
pub fn dupe_rows(groups: &[Group]) -> Vec<(usize, Option<usize>)> {
    groups.iter().enumerate().flat_map(|(g, x)| std::iter::once((g, None)).chain((0..x.files.len()).map(move |i| (g, Some(i))))).collect()
}

impl Tool {
    pub fn len(&self) -> usize {
        match &self.what {
            What::Usage { rows, .. } => rows.len(),
            What::Sums { rows, .. } => rows.len(),
            What::Dupes { groups, .. } => groups.iter().map(|g| g.files.len() + 1).sum(),
            What::Sync { rows, .. } => rows.len(),
            What::Clash(p) => p.rows.len(),
            #[cfg(unix)]
            What::Perms(_) => 0,
        }
    }

    fn by(&mut self, d: isize) {
        let last = self.len().saturating_sub(1) as isize;
        self.sel = (self.sel as isize + d).clamp(0, last) as usize;
        if let What::Dupes { groups, .. } = &self.what {
            // заголовки групп не выбираются
            if dupe_rows(groups).get(self.sel).is_some_and(|r| r.1.is_none()) {
                self.sel = if d < 0 && self.sel > 0 { self.sel - 1 } else { self.sel + 1 };
            }
        }
    }

    /// Файл под курсором и его размер.
    fn current(&self) -> Option<(PathBuf, u64)> {
        match &self.what {
            What::Usage { rows, .. } => rows.get(self.sel).map(|r| (r.path.clone(), r.size)),
            What::Sums { rows, .. } => rows.get(self.sel).map(|r| (r.path.clone(), 0)),
            What::Dupes { groups, .. } => {
                let (g, i) = *dupe_rows(groups).get(self.sel)?;
                Some((groups[g].files[i?].path.clone(), groups[g].size))
            }
            What::Sync { rows, .. } => rows.get(self.sel).map(|r| (self.base.join(&r.0.rel), r.0.size)),
            What::Clash(_) => None,
            #[cfg(unix)]
            What::Perms(_) => None,
        }
    }

    fn change(&mut self, back: bool) {
        if let What::Clash(p) = &mut self.what {
            if let Some(r) = p.rows.get_mut(self.sel) {
                r.next(back);
            }
        }
    }

    fn toggle(&mut self) {
        let cur = self.current();
        match &mut self.what {
            What::Dupes { marks, .. } => {
                if let Some((p, _)) = cur {
                    if !marks.remove(&p) {
                        marks.insert(p);
                    }
                }
            }
            What::Sync { rows, .. } => {
                if let Some(r) = rows.get_mut(self.sel) {
                    r.1 = !r.1;
                }
            }
            _ => {}
        }
    }

    fn toggle_all(&mut self) {
        if let What::Clash(p) = &mut self.what {
            return p.same_for_all(self.sel);
        }
        match &mut self.what {
            What::Dupes { groups, marks, .. } => {
                if marks.is_empty() {
                    // самый старый файл — скорее всего, оригинал
                    marks.extend(groups.iter().flat_map(|g| g.files.iter().skip(1)).map(|f| f.path.clone()));
                } else {
                    marks.clear();
                }
            }
            What::Sync { rows, .. } => {
                let on = !rows.iter().any(|r| r.1);
                rows.iter_mut().filter(|r| r.0.why != Why::Older).for_each(|r| r.1 = on);
                if !on {
                    rows.iter_mut().for_each(|r| r.1 = false);
                }
            }
            _ => {}
        }
    }
}

impl App {
    pub fn open_tool(&mut self, base: PathBuf, busy: bool, what: What) -> (u64, CancellationToken) {
        self.gen += 1;
        let cancel = CancellationToken::new();
        self.modal = Some(Modal::Tool(Box::new(Tool {
            gen: self.gen,
            base,
            sel: 0,
            busy,
            note: None,
            ask: None,
            removing: vec![],
            what,
            body: Rect::default(),
            top: 0,
            cancel: cancel.clone(),
        })));
        (self.gen, cancel)
    }

    // ---- что занимает место ----

    pub fn open_usage(&mut self, root: PathBuf, focus: Option<PathBuf>) {
        let map = Arc::new(Usage::new(root.clone()));
        let what = What::Usage { map: map.clone(), dir: root.clone(), rows: vec![], focus };
        let (gen, cancel) = self.open_tool(root, true, what);
        self.bg(move |tx| {
            let _ = tx.send(Msg::Tool(gen, Done::Tick));
            map.scan(&cancel, || {
                let _ = tx.send(Msg::Tool(gen, Done::Tick));
            });
            let _ = tx.send(Msg::Tool(gen, Done::Finished));
        });
    }

    fn list_usage(&self, gen: u64, map: Arc<Usage>, dir: PathBuf) {
        self.bg(move |tx| {
            let r = map.list(&dir).map_err(|e| e.to_string());
            let _ = tx.send(Msg::Tool(gen, Done::Items(dir, r)));
        });
    }

    // ---- контрольные суммы ----

    pub fn open_sums(&mut self) {
        let items = self.panel().targets();
        let list = match items.as_slice() {
            [] => return,
            [p] if sums::is_list(&p.file_name().unwrap_or_default().to_string_lossy()) => Some(p.clone()),
            _ => None,
        };
        let base = self.cwd();
        let progress = Arc::new(dupes::Progress::default());
        let what = What::Sums { rows: vec![], check: list.is_some(), expect: Edit::default(), progress: progress.clone() };
        let (gen, cancel) = self.open_tool(base.clone(), true, what);
        self.bg(move |tx| {
            let send = |d| tx.send(Msg::Tool(gen, d)).is_ok();
            let mut todo: Vec<(PathBuf, String, Option<String>)> = vec![];
            if let Some(l) = &list {
                // список сумм больше 64 МБ — уже не список
                let text = match std::fs::metadata(l) {
                    Ok(m) if m.len() > 64 << 20 => Err(tr!("слишком большой файл", "the file is too large").to_string()),
                    _ => std::fs::read(l).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string()),
                };
                let found = match text {
                    Ok(t) => sums::parse(&t),
                    Err(e) => {
                        send(Done::Note(e, true));
                        vec![]
                    }
                };
                if found.is_empty() {
                    send(Done::Note(tr!("в файле нет сумм SHA-256", "the file has no SHA-256 checksums").into(), true));
                }
                let dir = l.parent().unwrap_or(&base);
                todo.extend(found.into_iter().map(|(h, n)| (dir.join(&n), n, Some(h))));
            } else {
                todo.extend(sums::files(&items, &cancel).into_iter().map(|(p, _)| {
                    let n = rel(&p, &base);
                    (p, n, None)
                }));
            }
            let total = todo.iter().filter_map(|t| std::fs::metadata(&t.0).ok()).map(|m| m.len()).sum();
            progress.total.store(total, Relaxed);
            let paths: Vec<PathBuf> = todo.iter().map(|t| t.0.clone()).collect();
            send(Done::Sums(todo.into_iter().map(|(path, name, want)| Sum { name, path, want, got: None }).collect()));
            for (i, p) in paths.iter().enumerate() {
                let r = sums::sha256(p, u64::MAX, &cancel, |n| {
                    progress.done.fetch_add(n, Relaxed);
                });
                if cancel.is_cancelled() || !send(Done::Sum(i, r.map(|h| sums::hex(&h)).map_err(|e| e.root_cause().to_string()))) {
                    return;
                }
            }
            send(Done::Finished);
        });
    }

    // ---- дубликаты ----

    pub fn open_dupes(&mut self) {
        let base = self.cwd();
        let progress = Arc::new(dupes::Progress::default());
        let what = What::Dupes { groups: vec![], marks: HashSet::new(), progress: progress.clone() };
        let (gen, cancel) = self.open_tool(base.clone(), true, what);
        self.bg(move |tx| {
            let g = dupes::find(&base, &cancel, &progress);
            let _ = tx.send(Msg::Tool(gen, Done::Dupes(g)));
        });
    }

    // ---- синхронизация ----

    /// Из активной панели в следующую.
    pub fn open_sync(&mut self) {
        let n = self.panels.len();
        if n < 2 {
            self.err(tr!("нужны две панели: откройте вторую (t) и перейдите в ней в нужную папку", "two panels are needed: open another one (t) and go to the other folder in it"));
            return;
        }
        let (a, b) = (self.panels[self.active].id, self.panels[(self.active + 1) % n].id);
        self.start_sync(a, b);
    }

    fn start_sync(&mut self, from: u64, to: u64) {
        let path = |id| self.panels.iter().find(|p| p.id == id).map(|p| p.path.clone());
        let (Some(src), Some(dst)) = (path(from), path(to)) else { return };
        if [&src, &dst].iter().any(|p| easy_tui_core::arcfs::holds(p) || easy_tui_core::trashcan::holds(p)) {
            return self.err(tr!("синхронизация не работает с открытым архивом", "sync does not work with an open archive"));
        }
        let files = Arc::new(AtomicU64::new(0));
        let what = What::Sync { dst: dst.clone(), panels: (from, to), rows: vec![], report: Report::default(), files: files.clone() };
        let (gen, cancel) = self.open_tool(src.clone(), true, what);
        self.bg(move |tx| {
            let r = sync::compare(&src, &dst, &cancel, &files).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Tool(gen, Done::Sync(r)));
        });
    }

    // ---- права ----

    #[cfg(not(unix))]
    pub fn open_perms(&mut self) {
        self.say(tr!("в Windows права устроены иначе: свойства файла → «Безопасность»", "Windows permissions work differently: see the Security tab in file properties"));
    }

    #[cfg(unix)]
    pub fn open_perms(&mut self) {
        use std::os::unix::fs::MetadataExt;
        let items = self.panel().targets();
        if items.is_empty() {
            return;
        }
        if storage::is_remote(&items[0]) {
            self.err(tr!("у файлов в хранилище нет прав Unix", "files in this storage have no Unix permissions"));
            return;
        }
        let v: Vec<_> = items.iter().filter_map(|p| std::fs::symlink_metadata(p).ok()).collect();
        if v.is_empty() || v.iter().any(|m| m.is_symlink()) {
            self.err(tr!("у симлинка нет своих прав: перейдите к файлу (g l)", "a symlink has no permissions of its own: go to the file (g l)"));
            return;
        }
        let modes: Vec<u32> = v.iter().map(|m| m.mode()).collect();
        // разные владельцы — поле пустое, то есть «не менять»
        let one = |n: Vec<u32>, name: fn(u32) -> String| if n.iter().all(|x| *x == n[0]) { name(n[0]) } else { String::new() };
        let owner = one(v.iter().map(|m| m.uid()).collect(), perms::user_name);
        let group = one(v.iter().map(|m| m.gid()).collect(), perms::group_name);
        let p = Perms {
            bits: perms::bits(&modes),
            special: if modes.len() == 1 { modes[0] & 0o7000 } else { 0 },
            owner: Edit::new(&owner),
            group: Edit::new(&group),
            was: (owner, group),
            has_dirs: v.iter().any(|m| m.is_dir()),
            recursive: false,
            field: 0,
            digits: String::new(),
            items,
        };
        let base = self.cwd();
        self.open_tool(base, false, What::Perms(Box::new(p)));
    }

    #[cfg(unix)]
    fn perms_key(&mut self, p: &mut Perms, note: &mut Option<(String, bool)>, raw: Key, k: Key) -> bool {
        let last = if p.has_dirs { 11 } else { 10 };
        *note = None;
        if !matches!(k.code, Code::Char('0'..='7')) || p.field > 8 {
            p.digits.clear();
        }
        match k.code {
            Code::Enter => {
                // пустое поле или прежнее имя — владельца не трогаем
                let id = |e: &Edit, was: &str, f: fn(&str) -> anyhow::Result<u32>| {
                    let s = e.get();
                    let s = s.trim();
                    if s.is_empty() || s == was { Ok(None) } else { f(s).map(Some) }
                };
                match (id(&p.owner, &p.was.0, perms::uid), id(&p.group, &p.was.1, perms::gid)) {
                    (Ok(owner), Ok(group)) => {
                        let c = perms::Change { items: p.items.clone(), bits: p.bits, owner, group, recursive: p.recursive };
                        self.pm().sel.clear();
                        self.submit(Job::Perms(c));
                        return false;
                    }
                    (Err(e), _) | (_, Err(e)) => *note = Some((format!("{e:#}"), true)),
                }
            }
            Code::Tab if !k.shift => p.field = if p.field < 9 { 9 } else if p.field < last { p.field + 1 } else { 0 },
            Code::Tab => p.field = if p.field > 9 { p.field - 1 } else if p.field == 9 { 0 } else { last },
            Code::Up => p.field = if p.field > 9 { p.field - 1 } else if p.field == 9 { 6 } else { p.field.saturating_sub(3) },
            Code::Down => p.field = if p.field < 6 { p.field + 3 } else if p.field < 9 { 9 } else { (p.field + 1).min(last) },
            Code::Left if p.field < 9 => p.field -= usize::from(!p.field.is_multiple_of(3)),
            Code::Right if p.field < 9 => p.field += usize::from(p.field % 3 != 2),
            Code::Char(' ') if p.field < 9 || p.field == 11 => p.toggle(p.field),
            // привычные цифры: 7 5 5
            Code::Char(c @ '0'..='7') if p.field < 9 => {
                if p.digits.len() == 3 {
                    p.digits.clear();
                }
                p.digits.push(c);
                let (row, n) = (p.digits.len() - 1, c as u32 - '0' as u32);
                for i in 0..3 {
                    p.bits[row * 3 + i] = Some(n & (4 >> i) != 0);
                }
            }
            _ if p.field == 9 => {
                p.owner.key(raw);
            }
            _ if p.field == 10 => {
                p.group.key(raw);
            }
            _ => {}
        }
        true
    }

    // ---- общее ----

    /// `false` — окно закрыть.
    pub fn tool_key(&mut self, t: &mut Tool, raw: Key, k: Key) -> bool {
        if let Some((_, trash, items)) = t.ask.take() {
            if matches!(k.code, Code::Enter | Code::Char('y')) {
                self.remove(t, trash, items);
            }
            return true;
        }
        if k.code == Code::Esc {
            return false;
        }
        #[cfg(unix)]
        if let What::Perms(p) = &mut t.what {
            return self.perms_key(p, &mut t.note, raw, k);
        }
        let _ = raw;
        let page = (t.body.height as isize - 1).max(1);
        match k.code {
            Code::Enter if matches!(t.what, What::Clash(_)) => {
                if let What::Clash(p) = std::mem::replace(&mut t.what, What::Sums { rows: vec![], check: true, expect: Edit::default(), progress: Default::default() }) {
                    self.finish_paste(p, easy_tui_core::fsops::Conflict::Overwrite);
                }
                return false;
            }
            Code::Up | Code::Char('k') => t.by(-1),
            Code::Down | Code::Char('j') => t.by(1),
            Code::PageUp => t.by(-page),
            Code::PageDown => t.by(page),
            Code::Home => t.by(isize::MIN / 2),
            Code::End => t.by(isize::MAX / 2),
            Code::Char(' ') | Code::Left | Code::Right if matches!(t.what, What::Clash(_)) => t.change(k.code == Code::Left),
            Code::Char(' ') if matches!(t.what, What::Dupes { .. } | What::Sync { .. }) => {
                t.toggle();
                t.by(1);
            }
            Code::Char('a') => t.toggle_all(),
            Code::Char('q') => return false,
            _ => return self.tool_action(t, k),
        }
        true
    }

    fn tool_action(&mut self, t: &mut Tool, k: Key) -> bool {
        let cur = t.current();
        match (&mut t.what, k.code) {
            (What::Usage { .. }, Code::Enter | Code::Right | Code::Char('l')) => return self.usage_enter(t),
            (What::Usage { map, dir, focus, .. }, Code::Left | Code::Backspace | Code::Char('h')) => {
                let Some(up) = dir.parent().map(Path::to_path_buf) else { return true };
                *focus = Some(dir.clone());
                if *dir == map.root {
                    self.open_usage(up, focus.clone());
                    return false; // открыто новое окно
                }
                *dir = up.clone();
                self.list_usage(t.gen, map.clone(), up);
            }
            (What::Usage { dir, .. }, Code::Char('r')) => {
                let (d, f) = (dir.clone(), cur.map(|c| c.0));
                self.open_usage(d, f);
                return false;
            }
            (What::Usage { rows, .. }, Code::Char('d' | 'D')) => {
                if t.busy {
                    t.note = Some((tr!("подождите, пока закончится подсчёт", "wait for the scan to finish").into(), true));
                } else if rows.get(t.sel).is_some_and(|r| r.foreign) {
                    t.note = Some((tr!("это другой диск, здесь он не удаляется", "this is another disk and cannot be deleted here").into(), true));
                } else if let Some(c) = cur {
                    self.ask_remove(t, k.code == Code::Char('d'), vec![c]);
                }
            }
            (What::Dupes { groups, marks, .. }, Code::Char('d' | 'D')) => {
                let mut v = vec![];
                for g in groups.iter() {
                    let on: Vec<_> = g.files.iter().filter(|f| marks.contains(&f.path)).collect();
                    if on.len() == g.files.len() {
                        t.note = Some((trf!("отмечены все копии «{}» — оставьте хотя бы одну", "all copies of “{}” are marked, leave at least one", rel(&g.files[0].path, &t.base)), true));
                        return true;
                    }
                    v.extend(on.iter().map(|f| (f.path.clone(), g.size)));
                }
                if v.is_empty() {
                    t.note = Some((tr!("отметьте лишние копии: Space или a", "mark extra copies: Space or a").into(), true));
                } else {
                    self.ask_remove(t, k.code == Code::Char('d'), v);
                }
            }
            (What::Dupes { .. } | What::Sums { .. }, Code::Enter) => {
                if let Some((p, _)) = cur.filter(|c| c.0.symlink_metadata().is_ok()) {
                    self.jump(p);
                    return false;
                }
            }
            (What::Sums { rows, check: false, .. }, Code::Char(c @ ('y' | 's'))) => {
                let v: Vec<(String, String)> =
                    rows.iter().filter_map(|r| Some((r.got.as_ref()?.as_ref().ok()?.clone(), r.name.clone()))).collect();
                if t.busy || v.is_empty() {
                    t.note = Some((tr!("суммы ещё считаются", "checksums are still being calculated").into(), true));
                } else if c == 'y' {
                    self.copy_text(&sums::format(&v), tr!("суммы скопированы", "checksums copied"));
                    t.note = self.status.as_ref().map(|s| (s.0.clone(), false));
                } else {
                    let (gen, dir) = (t.gen, t.base.clone());
                    self.bg(move |tx| {
                        let d = match sums::save(&dir, &v) {
                            Ok(p) => Done::Note(trf!("сохранено: {}", "saved: {}", p.display()), false),
                            Err(e) => Done::Note(format!("{e:#}"), true),
                        };
                        let _ = tx.send(Msg::Tool(gen, d));
                    });
                }
            }
            (What::Sync { panels, .. }, Code::Tab) => {
                let (a, b) = *panels;
                self.start_sync(b, a);
                return false;
            }
            (What::Sync { panels, .. }, Code::Char('o')) => {
                // следующая панель, кроме исходной
                let ids: Vec<u64> = self.panels.iter().map(|p| p.id).filter(|i| *i != panels.0).collect();
                let at = ids.iter().position(|i| *i == panels.1).unwrap_or(0);
                if ids.len() > 1 {
                    self.start_sync(panels.0, ids[(at + 1) % ids.len()]);
                    return false;
                }
            }
            (What::Sync { dst, rows, .. }, Code::Enter) if !t.busy => {
                let v: Vec<_> = rows.iter().filter(|r| r.1).map(|r| (t.base.join(&r.0.rel), dst.join(&r.0.rel))).collect();
                if v.is_empty() {
                    t.note = Some((tr!("ничего не отмечено", "nothing is marked").into(), true));
                } else {
                    self.say(trf!("копируется, объектов: {}", "copying, items: {}", v.len()));
                    self.submit(Job::Sync(v));
                    return false;
                }
            }
            _ => {}
        }
        true
    }

    fn usage_enter(&mut self, t: &mut Tool) -> bool {
        let What::Usage { map, dir, rows, focus } = &mut t.what else { return true };
        let Some(r) = rows.get(t.sel) else { return true };
        if !r.is_dir {
            let p = r.path.clone();
            self.jump(p);
            return false;
        }
        if r.foreign {
            t.note = Some((tr!("это другой диск: откройте его в панели и повторите там", "this is another disk: open it in a panel and scan it there").into(), true));
            return true;
        }
        *dir = r.path.clone();
        *focus = None;
        let (map, d) = (map.clone(), dir.clone());
        self.list_usage(t.gen, map, d);
        true
    }

    fn ask_remove(&mut self, t: &mut Tool, trash: bool, items: Items) {
        let trash = trash && !items.iter().any(|i| storage::is_remote(&i.0));
        let size = human_size(items.iter().map(|i| i.1).sum());
        let what = match items.as_slice() {
            [(p, _)] => format!("«{}»", p.file_name().unwrap_or_default().to_string_lossy()),
            v => trf!("файлов: {}", "files: {}", v.len()),
        };
        let s = if trash { trf!("В корзину {what}, {size}?", "Move {what} to trash, {size}?") } else { trf!("Удалить навсегда {what}, {size}?", "Delete {what} permanently, {size}?") };
        t.note = None;
        t.ask = Some((s, trash, items));
    }

    fn remove(&mut self, t: &mut Tool, trash: bool, items: Items) {
        let What::Dupes { groups, marks, .. } = &t.what else {
            return self.start_remove(t, trash, items);
        };
        // за время просмотра файлы могли измениться: сверяем и удаляемые, и остающиеся
        let touched: Vec<Group> = groups.iter().filter(|g| g.files.iter().any(|f| marks.contains(&f.path))).cloned().collect();
        let (gen, marks) = (t.gen, marks.clone());
        self.bg(move |tx| {
            let bad = touched.iter().find(|g| {
                let (del, keep): (Vec<_>, Vec<_>) = g.files.iter().partition(|f| marks.contains(&f.path));
                !del.iter().all(|f| dupes::unchanged(f, g.size)) || !keep.iter().any(|f| dupes::unchanged(f, g.size))
            });
            let d = match bad {
                Some(g) => Done::Note(trf!("файлы изменились после поиска: {}. Ничего не удалено, запустите поиск снова", "files changed after the search: {}. Nothing was deleted, search again", g.files[0].path.display()), true),
                None => Done::Remove(trash, items),
            };
            let _ = tx.send(Msg::Tool(gen, d));
        });
    }

    fn start_remove(&mut self, t: &mut Tool, trash: bool, items: Items) {
        let v: Vec<PathBuf> = items.iter().map(|i| i.0.clone()).collect();
        let k = self.submit(if trash { Job::Trash(v) } else { Job::Delete(v) });
        t.note = Some((tr!("удаляется…", "deleting…").into(), false));
        t.removing.push((k.id, items));
    }

    /// Операция, начатая из окна, закончилась: убрать из списка то, чего больше нет.
    pub fn tool_task(&mut self, k: &Task) {
        let Some(Modal::Tool(t)) = &mut self.modal else { return };
        let Some(i) = t.removing.iter().position(|r| r.0 == k.id).filter(|_| !k.active()) else { return };
        let items = t.removing.remove(i).1;
        let gen = t.gen;
        let map = match &t.what {
            What::Usage { map, .. } => Some(map.clone()),
            _ => None,
        };
        self.bg(move |tx| {
            let gone: Vec<_> = items.into_iter().filter(|i| i.0.symlink_metadata().is_err()).collect();
            if let Some(m) = map {
                gone.iter().for_each(|(p, n)| m.forget(p, *n));
            }
            let _ = tx.send(Msg::Tool(gen, Done::Gone(gone.into_iter().map(|g| g.0).collect())));
        });
    }

    pub fn on_tool(&mut self, gen: u64, d: Done) {
        let Some(Modal::Tool(mut t)) = self.modal.take_if(|m| matches!(m, Modal::Tool(t) if t.gen == gen)) else { return };
        match (&mut t.what, d) {
            (What::Usage { map, dir, .. }, Done::Tick) => self.list_usage(gen, map.clone(), dir.clone()),
            (What::Usage { map, dir, .. }, Done::Finished) => {
                t.busy = false;
                self.list_usage(gen, map.clone(), dir.clone());
            }
            (What::Usage { map, dir, .. }, Done::Gone(v)) => {
                t.note = (!v.is_empty()).then(|| (trf!("удалено, объектов: {}", "deleted, items: {}", v.len()), false));
                self.list_usage(gen, map.clone(), dir.clone());
            }
            (What::Usage { dir, rows, focus, .. }, Done::Items(d, r)) if d == *dir => match r {
                Ok(v) => {
                    // курсор держится за файл, пока список пересортировывается
                    let keep = focus.take().or_else(|| rows.get(t.sel).filter(|_| t.sel > 0).map(|r| r.path.clone()));
                    t.sel = keep.and_then(|p| v.iter().position(|r| r.path == p)).unwrap_or(if rows.first().map(|r| r.path.parent()) == v.first().map(|r| r.path.parent()) { t.sel.min(v.len().saturating_sub(1)) } else { 0 });
                    *rows = v;
                }
                Err(e) => {
                    rows.clear();
                    t.note = Some((e, true));
                }
            },
            (What::Sums { rows, .. }, Done::Sums(v)) => *rows = v,
            (What::Sums { rows, .. }, Done::Sum(i, r)) => {
                if let Some(x) = rows.get_mut(i) {
                    x.got = Some(r);
                }
            }
            (What::Dupes { groups, .. }, Done::Dupes(g)) => {
                *groups = g;
                t.busy = false;
                t.sel = usize::from(!groups.is_empty());
            }
            (What::Dupes { groups, marks, .. }, Done::Gone(v)) => {
                t.note = (!v.is_empty()).then(|| (trf!("удалено, файлов: {}", "deleted, files: {}", v.len()), false));
                for g in groups.iter_mut() {
                    g.files.retain(|f| !v.contains(&f.path));
                }
                groups.retain(|g| g.files.len() > 1);
                marks.retain(|m| !v.contains(m));
                t.sel = 0;
                if t.len() > 0 {
                    t.by(1);
                }
            }
            (What::Sync { rows, report, .. }, Done::Sync(r)) => {
                t.busy = false;
                match r {
                    Ok(mut r) => {
                        *rows = std::mem::take(&mut r.diffs).into_iter().map(|d| (d.why != Why::Older, d)).map(|(on, d)| (d, on)).collect();
                        t.note = r.problems.first().map(|p| (trf!("пропущено {}: {p}", "skipped {}: {p}", r.problems.len()), true));
                        *report = r;
                    }
                    Err(e) => t.note = Some((e, true)),
                }
            }
            (_, Done::Remove(trash, items)) => self.start_remove(&mut t, trash, items),
            (_, Done::Finished) => t.busy = false,
            (_, Done::Note(s, bad)) => t.note = Some((s, bad)),
            _ => {}
        }
        self.modal = Some(Modal::Tool(t));
    }

    /// Вставка из буфера: сумма с сайта для сверки или текст в поле владельца.
    pub fn tool_paste(&mut self, s: &str) {
        let Some(Modal::Tool(t)) = &mut self.modal else { return };
        match &mut t.what {
            What::Sums { expect, check: false, .. } => match find_hash(s) {
                Some(h) => {
                    *expect = Edit::new(&h);
                    t.note = None;
                }
                None => t.note = Some((tr!("это не сумма SHA-256: нужны 64 знака 0–9 и a–f", "not a SHA-256 checksum: it should be 64 characters, 0–9 and a–f").into(), true)),
            },
            #[cfg(unix)]
            What::Perms(p) => match p.field {
                9 => p.owner.insert(s),
                10 => p.group.insert(s),
                _ => {}
            },
            _ => {}
        }
    }

    pub fn tool_mouse(&mut self, k: MouseEventKind, at: Position) {
        let Some(Modal::Tool(mut t)) = self.modal.take_if(|m| matches!(m, Modal::Tool(_))) else { return };
        let mut keep = true;
        let hit = t.body.contains(at).then(|| ((at.y - t.body.y) as usize, at.x - t.body.x));
        match (k, hit) {
            (MouseEventKind::ScrollUp, _) => t.by(-3),
            (MouseEventKind::ScrollDown, _) => t.by(3),
            (MouseEventKind::Down(MouseButton::Left), Some((y, x))) if t.ask.is_none() => {
                #[cfg(unix)]
                if let What::Perms(p) = &mut t.what {
                    p.click(y, x);
                    self.modal = Some(Modal::Tool(t));
                    return;
                }
                let i = t.top + y;
                let head = matches!(&t.what, What::Dupes { groups, .. } if dupe_rows(groups).get(i).is_none_or(|r| r.1.is_none()));
                if i < t.len() && !head {
                    let again = t.sel == i;
                    t.sel = i;
                    match &t.what {
                        // галочка в начале строки или повторный щелчок по строке
                        What::Dupes { .. } | What::Sync { .. } if x < 6 || again => t.toggle(),
                        What::Clash(_) if again || crate::paste::on_button(&t, x) => t.change(false),
                        What::Usage { .. } if again => keep = self.usage_enter(&mut t),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if keep {
            self.modal = Some(Modal::Tool(t));
        }
    }
}

#[cfg(unix)]
impl Perms {
    fn toggle(&mut self, i: usize) {
        if i < 9 {
            self.bits[i] = Some(self.bits[i] != Some(true));
        } else {
            self.recursive = !self.recursive;
        }
    }

    /// Строки окна: 0 заголовок, 1–3 галочки, 5 владелец, 6 группа, 7 «вместе с содержимым».
    fn click(&mut self, y: usize, x: u16) {
        self.digits.clear();
        match y {
            1..=3 if (LABEL..LABEL + 3 * COL).contains(&x) => {
                self.field = (y - 1) * 3 + ((x - LABEL) / COL) as usize;
                self.toggle(self.field);
            }
            5 => self.field = 9,
            6 => self.field = 10,
            7 if self.has_dirs => {
                self.field = 11;
                self.toggle(11);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_from_page_text() {
        let h = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert_eq!(find_hash(&format!("sha256:{h}\n112 MB")), Some(h.to_lowercase()));
        assert_eq!(find_hash("deadbeef"), None);
    }

    #[cfg(unix)]
    #[test]
    fn clicks_hit_boxes() {
        let e = Edit::default;
        let mut p = Perms { items: vec![], bits: perms::bits(&[0o644]), special: 0, owner: e(), group: e(), was: Default::default(), has_dirs: false, recursive: false, field: 0, digits: String::new() };
        p.click(1, LABEL + 2 * COL + 1);
        p.click(3, LABEL);
        p.click(7, LABEL);
        assert_eq!((perms::apply(0, &p.bits), p.field, p.recursive), (0o740, 6, false));
    }
}
