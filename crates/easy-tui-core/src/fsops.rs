//! Копирование, перемещение и удаление с прогрессом и отменой.
//!
//! Файл сначала пишется во временный сосед, затем атомарно встаёт на место: обрыв или
//! нехватка места не портят файл, который собирались заменить.
use crate::flow::Flow;
use crate::trf;
use crate::clash::{Choice, Plan};
use crate::undo::{self, Step};
use crate::naming::{reserve, unique_path};
use crate::CancellationToken;
use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Сколько файлов пропущено по выбору пользователя.
    pub kept: AtomicU64,
    /// Прогресс измеряется байтами, а не объектами или процентами.
    pub bytes: AtomicBool,
    pub files: AtomicU64,
    pub files_total: AtomicU64,
    /// Файл, который копируется сейчас.
    pub current: Mutex<String>,
    pub flow: Arc<Flow>,
}

pub struct Ctx<'a> {
    pub cancel: &'a CancellationToken,
    pub progress: &'a Progress,
    /// Побайтово сверять копию при переносе между дисками (иначе — только размер).
    pub verify_content: bool,
    /// Сюда операция записывает, что можно отменить.
    pub undo: &'a std::sync::Mutex<Vec<Step>>,
    /// Что делать с занятыми именами; `None` — заменять.
    pub plan: Option<&'a Plan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    /// `Ctrl+v`: файлы заменяются, каталоги сливаются.
    Overwrite,
    /// `p`: новое имя с `_1`, `_2`…
    Rename,
}

pub const CANCELLED: &str = "cancelled";

impl Ctx<'_> {
    /// Стоит на паузе, если её попросили; ошибка — операцию отменили.
    pub(crate) fn check(&self) -> Result<()> {
        self.progress.flow.wait(self.cancel)
    }
    fn add(&self, n: u64) {
        self.progress.done.fetch_add(n, Relaxed);
    }
}

fn label(p: &Path) -> String {
    format!("«{}»", p.display())
}

/// Один и тот же объект ФС (в том числе через bind mount или жёсткую ссылку).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((fs::symlink_metadata(a), fs::symlink_metadata(b)),
            (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }
    #[cfg(not(unix))]
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

fn same_device(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((fs::symlink_metadata(a), fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev())
    }
    #[cfg(not(unix))]
    matches!((fs::canonicalize(a), fs::canonicalize(b)),
        (Ok(x), Ok(y)) if x.components().next() == y.components().next())
}

/// Объём работы: байты файлов плюс единица за каждый объект (чтобы пустые файлы двигали полосу), и число файлов.
fn weigh(p: &Path, ctx: &Ctx) -> Result<(u64, u64)> {
    ctx.check()?;
    let m = fs::symlink_metadata(p).with_context(|| label(p))?;
    if !m.is_dir() {
        return Ok((1 + if m.is_file() { m.len() } else { 0 }, 1));
    }
    let (mut n, mut files) = (1, 0);
    for e in fs::read_dir(p).into_iter().flatten().flatten() {
        let x = weigh(&e.path(), ctx)?;
        n += x.0;
        files += x.1;
    }
    Ok((n, files))
}

/// Считает всю работу заранее, чтобы показывать прогресс в байтах.
fn weigh_all<'a>(items: impl Iterator<Item = &'a PathBuf>, ctx: &Ctx) -> Result<()> {
    let (mut total, mut files) = (0, 0);
    for p in items {
        match weigh(p, ctx) {
            Ok(x) => {
                total += x.0;
                files += x.1;
            }
            Err(e) if ctx.cancel.is_cancelled() => return Err(e),
            Err(_) => {} // сообщит сам перенос
        }
    }
    let p = ctx.progress;
    p.files_total.store(files, Relaxed);
    p.bytes.store(true, Relaxed);
    p.total.store(total, Relaxed);
    Ok(())
}

fn copy_meta(m: &Metadata, to: &Path) {
    // ФС вроде FAT не хранит права — это не повод считать копию неудачной
    if let Ok(t) = m.modified() {
        let _ = fs::set_times(to, fs::FileTimes::new().set_modified(t));
    }
    let _ = fs::set_permissions(to, m.permissions());
}

#[cfg(unix)]
fn make_link(target: &Path, at: &Path, _src: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(windows)]
fn make_link(target: &Path, at: &Path, src: &Path) -> io::Result<()> {
    if src.is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    }
}

/// Удаляет недописанный временный файл, если до `keep` дело не дошло.
struct TempFile(PathBuf, bool);
impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.1 {
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// Копирует файл или симлинк, атомарно заменяя `dst`.
fn copy_leaf(src: &Path, dst: &Path, ctx: &Ctx, verify: bool) -> Result<()> {
    ctx.check()?;
    let meta = fs::symlink_metadata(src).with_context(|| label(src))?;
    let dir = dst.parent().unwrap_or(Path::new("."));
    *ctx.progress.current.lock().unwrap() = src.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if meta.file_type().is_symlink() {
        let tmp = unique_path(dir, OsStr::new(&temp_name()), true);
        make_link(&fs::read_link(src)?, &tmp, src).with_context(|| label(dst))?;
        let mut guard = TempFile(tmp.clone(), false);
        fs::rename(&tmp, dst).with_context(|| label(dst))?;
        guard.1 = true;
        ctx.add(1);
        ctx.progress.files.fetch_add(1, Relaxed);
        return Ok(());
    }
    if !meta.is_file() {
        bail!("{}", trf!("{}: специальный файл (сокет, канал или устройство) не копируется", "{}: special files (sockets, pipes, devices) cannot be copied", label(src)));
    }
    let mut from = File::open(src).with_context(|| label(src))?;
    let tmp = reserve(dir, OsStr::new(&temp_name()), false).with_context(|| label(dst))?;
    let mut guard = TempFile(tmp.clone(), false);
    let mut to = File::create(&tmp).with_context(|| label(dst))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut written = 0u64;
    loop {
        ctx.check()?;
        let part = ctx.progress.flow.chunk(buf.len());
        let n = match from.read(&mut buf[..part]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).with_context(|| label(src)),
        };
        to.write_all(&buf[..n]).with_context(|| label(dst))?;
        written += n as u64;
        ctx.add(n as u64);
        ctx.progress.flow.passed(n as u64, ctx.cancel)?;
    }
    if verify {
        to.sync_all().with_context(|| label(dst))?;
    }
    drop(to);
    if verify {
        let size = fs::metadata(&tmp)?.len();
        if size != written || size != fs::metadata(src)?.len() {
            bail!("{}", trf!("{}: размер копии не совпал с исходным", "{}: the copy has a different size than the original", label(src)));
        }
        if ctx.verify_content && !same_content(src, &tmp, ctx)? {
            bail!("{}", trf!("{}: содержимое копии не совпало с исходным", "{}: the copy differs from the original", label(src)));
        }
    }
    copy_meta(&meta, &tmp);
    fs::rename(&tmp, dst).with_context(|| label(dst))?;
    guard.1 = true;
    ctx.add(1);
    ctx.progress.files.fetch_add(1, Relaxed);
    Ok(())
}

fn temp_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(".easy-tui-{}-{}.part", std::process::id(), N.fetch_add(1, Relaxed))
}

fn same_content(a: &Path, b: &Path, ctx: &Ctx) -> Result<bool> {
    equal_by(a, b, || ctx.check())
}

/// Совпадает ли содержимое файлов.
pub fn equal(a: &Path, b: &Path, cancel: &CancellationToken) -> Result<bool> {
    equal_by(a, b, || if cancel.is_cancelled() { bail!(CANCELLED) } else { Ok(()) })
}

fn equal_by(a: &Path, b: &Path, step: impl Fn() -> Result<()>) -> Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut x, mut y) = (Vec::new(), Vec::new());
    loop {
        step()?;
        x.clear();
        y.clear();
        (&mut a).take(1 << 18).read_to_end(&mut x)?;
        (&mut b).take(1 << 18).read_to_end(&mut y)?;
        if x != y {
            return Ok(false);
        }
        if x.is_empty() {
            return Ok(true);
        }
    }
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Общий обход для копирования и перемещения. Ошибки отдельных файлов копятся в `errs`,
/// остальное дерево обрабатывается дальше. Отмена прерывает обход целиком.
fn transfer(src: &Path, dst: &Path, cut: bool, by_rename: bool, ctx: &Ctx, errs: &mut Vec<String>) -> Result<()> {
    ctx.check()?;
    let r = transfer_inner(src, dst, cut, by_rename, ctx, errs);
    if ctx.cancel.is_cancelled() {
        bail!(CANCELLED);
    }
    if let Err(e) = r {
        errs.push(format!("{e:#}"));
    }
    Ok(())
}

fn transfer_inner(src: &Path, dst: &Path, cut: bool, by_rename: bool, ctx: &Ctx, errs: &mut Vec<String>) -> Result<()> {
    let meta = fs::symlink_metadata(src).with_context(|| label(src))?;
    let dst_meta = fs::symlink_metadata(dst).ok();
    if dst_meta.is_some() && same_file(src, dst) {
        bail!("{}", trf!("{}: источник и приёмник — один и тот же файл", "{}: source and destination are the same file", label(src)));
    }
    if let Some(d) = &dst_meta {
        if d.is_dir() != meta.is_dir() {
            bail!("{}", trf!("{}: нельзя заменить каталог файлом или файл каталогом", "{}: cannot replace a folder with a file or a file with a folder", label(dst)));
        }
    }
    if cut && by_rename && !(meta.is_dir() && dst_meta.is_some()) {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            // разные ФС, хотя устройство казалось одним (bind mount, подтома btrfs)
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(e).with_context(|| label(src)),
        }
    }
    if !meta.is_dir() {
        copy_leaf(src, dst, ctx, cut)?;
        if cut {
            fs::remove_file(src).with_context(|| trf!("скопировано, но источник не удалён: {}", "copied, but the original was not removed: {}", label(src)))?;
        }
        return Ok(());
    }
    if dst_meta.is_none() {
        fs::create_dir(dst).with_context(|| label(dst))?;
    }
    let (before, kept) = (errs.len(), ctx.progress.kept.load(Relaxed));
    for e in fs::read_dir(src).with_context(|| label(src))? {
        let e = e.with_context(|| label(src))?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        match taken(&from, &to, ctx) {
            None | Some(Choice::Replace) => transfer(&from, &to, cut, by_rename, ctx, errs)?,
            Some(Choice::Skip) => skip(&from, ctx)?,
            Some(Choice::Both) => {
                let is_dir = is_real_dir(&from);
                let to = reserve(dst, &e.file_name(), is_dir).with_context(|| label(dst))?;
                let had = errs.len();
                transfer(&from, &to, cut, by_rename, ctx, errs)?;
                if errs.len() > had && !is_dir && fs::symlink_metadata(&from).is_ok() {
                    let _ = fs::remove_file(&to);
                }
            }
        }
    }
    if dst_meta.is_none() {
        copy_meta(&meta, dst);
    }
    ctx.add(1);
    // в исходной папке остались пропущенные файлы
    if cut && errs.len() == before && ctx.progress.kept.load(Relaxed) == kept {
        fs::remove_dir(src).with_context(|| label(src))?;
    }
    Ok(())
}

/// Решение для занятого имени; `None` — имя свободно или решать нечего.
fn taken(src: &Path, dst: &Path, ctx: &Ctx) -> Option<Choice> {
    let plan = ctx.plan?;
    let old = fs::symlink_metadata(dst).ok()?;
    if old.is_dir() && is_real_dir(src) {
        return None; // папки сливаются
    }
    // файл появился уже после вопроса: не затираем его
    Some(plan.get(dst).copied().unwrap_or(Choice::Both))
}

fn skip(src: &Path, ctx: &Ctx) -> Result<()> {
    ctx.progress.kept.fetch_add(1, Relaxed);
    let (n, files) = weigh(src, ctx)?;
    ctx.add(n);
    ctx.progress.files.fetch_add(files, Relaxed);
    Ok(())
}

pub(crate) fn finish(errs: Vec<String>) -> Result<()> {
    match errs.len() {
        0 => Ok(()),
        1 => bail!("{}", errs[0]),
        n => bail!("{}", trf!("ошибок: {n}\n{}", "errors: {n}\n{}", errs.join("\n"))),
    }
}

/// Вставка из буфера. Возвращает получившиеся пути.
pub fn paste(items: &[PathBuf], dest: &Path, cut: bool, policy: Conflict, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let by_rename = cut && items.iter().all(|p| same_device(p, dest));
    let mut errs = Vec::new();
    if by_rename {
        ctx.progress.total.store(items.len() as u64, Relaxed);
    } else {
        weigh_all(items.iter(), ctx)?;
    }
    let real_dest = fs::canonicalize(dest).with_context(|| label(dest))?;
    let mut out = Vec::new();
    for (i, src) in items.iter().enumerate() {
        ctx.check()?;
        let Some(name) = src.file_name() else {
            errs.push(trf!("{}: нельзя перенести корень", "{}: cannot move the root folder", label(src)));
            continue;
        };
        let is_dir = is_real_dir(src);
        if fs::symlink_metadata(src).is_err() {
            errs.push(trf!("{}: файл не найден", "{}: file not found", label(src)));
            continue;
        }
        if is_dir && fs::canonicalize(src).is_ok_and(|s| real_dest.starts_with(s)) {
            errs.push(trf!("{}: нельзя поместить каталог внутрь самого себя", "{}: cannot put a folder inside itself", label(src)));
            continue;
        }
        let plain = dest.join(name);
        let onto_itself = same_file(src, &plain);
        let choice = if onto_itself { None } else { taken(src, &plain, ctx) };
        if cut && onto_itself {
            out.push(plain); // уже на месте
        } else if choice == Some(Choice::Skip) {
            skip(src, ctx)?;
        } else {
            // копия поверх самой себя превращается в `_1`, а не портит файл
            let fresh = policy == Conflict::Rename || onto_itself || choice == Some(Choice::Both);
            let dst = if fresh { reserve(dest, name, is_dir).with_context(|| label(dest))? } else { plain };
            let before = errs.len();
            // слияние с существующим каталогом и замену файла вернуть назад нельзя
            let undoable = cut && (fresh || fs::symlink_metadata(&dst).is_err());
            let r = transfer(src, &dst, cut, by_rename, ctx, &mut errs);
            if undoable && r.is_ok() && errs.len() == before {
                ctx.undo.lock().unwrap().push(Step::Moved { from: src.clone(), to: dst.clone() });
            }
            if fresh && (r.is_err() || errs.len() > before) {
                // убираем пустую заготовку, но не частично перенесённые данные
                if is_dir {
                    let _ = fs::remove_dir(&dst);
                } else if fs::symlink_metadata(src).is_ok() {
                    let _ = fs::remove_file(&dst);
                }
            } else if fresh && is_dir {
                // каталог-заготовка создан нами: права и время берём у исходного
                if let Ok(m) = fs::symlink_metadata(src) {
                    copy_meta(&m, &dst);
                }
            }
            r?;
            out.push(dst);
        }
        if by_rename {
            ctx.progress.done.store(i as u64 + 1, Relaxed);
        }
    }
    finish(errs)?;
    Ok(out)
}

/// Перемещение на заранее известное свободное место.
pub(crate) fn move_to(src: &Path, dst: &Path, ctx: &Ctx) -> Result<()> {
    let mut errs = Vec::new();
    let by_rename = same_device(src, dst.parent().unwrap_or(dst));
    transfer(src, dst, true, by_rename, ctx, &mut errs)?;
    finish(errs)
}

/// Копирует пары «откуда, куда» с заменой: синхронизация папок.
pub fn copy_pairs(pairs: &[(PathBuf, PathBuf)], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    weigh_all(pairs.iter().map(|p| &p.0), ctx)?;
    let mut errs = Vec::new();
    for (src, dst) in pairs {
        transfer(src, dst, false, false, ctx, &mut errs)?;
    }
    finish(errs)?;
    Ok(pairs.iter().map(|p| p.1.clone()).collect())
}

fn remove_tree(p: &Path, ctx: &Ctx, errs: &mut Vec<String>) -> Result<()> {
    ctx.check()?;
    let r = (|| -> io::Result<()> {
        let m = fs::symlink_metadata(p)?;
        if !m.is_dir() {
            // на Windows ссылка на каталог удаляется через remove_dir
            return fs::remove_file(p).or_else(|e| if cfg!(windows) { fs::remove_dir(p) } else { Err(e) });
        }
        Ok(())
    })();
    if let Err(e) = r {
        errs.push(format!("{}: {e}", label(p)));
        return Ok(());
    }
    if is_real_dir(p) {
        match fs::read_dir(p) {
            Ok(rd) => {
                for e in rd.flatten() {
                    remove_tree(&e.path(), ctx, errs)?;
                }
            }
            Err(e) => {
                errs.push(format!("{}: {e}", label(p)));
                return Ok(());
            }
        }
        if let Err(e) = fs::remove_dir(p) {
            errs.push(format!("{}: {e}", label(p)));
        }
    }
    ctx.add(1);
    Ok(())
}

fn count(p: &Path, ctx: &Ctx) -> Result<u64> {
    ctx.check()?;
    let mut n = 1;
    if is_real_dir(p) {
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            n += count(&e.path(), ctx)?;
        }
    }
    Ok(n)
}

/// Необратимое удаление. По симлинкам не ходит — удаляется сама ссылка.
pub fn delete(items: &[PathBuf], ctx: &Ctx) -> Result<()> {
    let mut total = 0;
    for p in items {
        total += count(p, ctx)?;
    }
    ctx.progress.total.store(total, Relaxed);
    let mut errs = Vec::new();
    for p in items {
        remove_tree(p, ctx, &mut errs)?;
    }
    finish(errs)
}

pub fn trash(items: &[PathBuf], ctx: &Ctx) -> Result<()> {
    ctx.progress.total.store(items.len() as u64, Relaxed);
    let mut errs = Vec::new();
    for p in items {
        ctx.check()?;
        let since = undo::now();
        match undo::to_trash(p) {
            Ok(at) => ctx.undo.lock().unwrap().push(Step::Trashed { was: p.clone(), at, since }),
            Err(e) => errs.push(trf!("{}: не удалось переместить в корзину: {e}", "{}: could not move to trash: {e}", label(p))),
        }
        ctx.add(1);
    }
    finish(errs)
}
