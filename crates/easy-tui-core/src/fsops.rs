//! Копирование, перемещение и удаление с прогрессом и отменой.
//!
//! Файл сначала пишется во временный сосед, затем атомарно встаёт на место: обрыв или
//! нехватка места не портят файл, который собирались заменить.
use crate::flow::Flow;
use crate::resume::{self, Found, Halt, Trail};
use crate::{tr, trf};
use crate::clash::{Choice, Plan};
use crate::undo::{self, Step};
use crate::naming::{reserve, unique_path};
use crate::CancellationToken;
use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::time::Duration;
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
    /// Учтено без копирования: на скорость это не влияет.
    pub free: AtomicU64,
    /// Программа закрывается: незаконченное продолжим в следующий раз.
    pub leaving: AtomicBool,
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
    /// Журнал, по которому копирование можно продолжить.
    pub trail: Option<&'a Trail>,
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
        if let Some(t) = self.trail {
            t.tick(self.progress, false);
        }
    }
    /// Засчитывает то, что копировать не пришлось.
    fn credit(&self, (n, files): (u64, u64)) {
        self.progress.free.fetch_add(n, Relaxed);
        self.progress.files.fetch_add(files, Relaxed);
        self.add(n);
    }
    fn resumed(&self) -> Option<&Trail> {
        self.trail.filter(|t| t.resumed)
    }
    /// Пропала ли одна из сторон копирования целиком.
    fn gone(&self) -> bool {
        self.trail.is_some_and(|t| !t.there() || t.head.items.iter().filter_map(|p| p.parent()).any(|p| fs::metadata(p).is_err()))
    }
    /// Ошибка чтения или записи. Если пропал диск или кончилось место, вся операция встаёт.
    fn broken(&self, e: io::Error, at: &Path, writing: bool) -> anyhow::Error {
        let halt = self.trail.is_some() && (resume::full(&e) || resume::lost(&e) && (writing || self.gone()));
        if halt { Halt(resume::why(&e)).into() } else { anyhow::Error::new(e).context(label(at)) }
    }
    /// Копирование встало, но его можно продолжить: ничего за собой не убираем.
    fn stays(&self, e: &anyhow::Error) -> bool {
        self.trail.is_some() && (e.is::<Halt>() || self.progress.leaving.load(Relaxed))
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

pub(crate) fn same_device(a: &Path, b: &Path) -> bool {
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
    if ctx.trail.is_some_and(|t| !t.there()) {
        return Err(Halt(tr!("диск, на который шло копирование, пропал", "the destination drive is gone").into()).into());
    }
    let meta = fs::symlink_metadata(src).with_context(|| label(src))?;
    let dir = dst.parent().unwrap_or(Path::new("."));
    *ctx.progress.current.lock().unwrap() = src.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    if meta.file_type().is_symlink() {
        let tmp = unique_path(dir, OsStr::new(&temp_name(ctx)), true);
        make_link(&fs::read_link(src)?, &tmp, src).map_err(|e| ctx.broken(e, dst, true))?;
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
    let mut from = File::open(src).map_err(|e| ctx.broken(e, src, false))?;
    let big = ctx.trail.filter(|t| meta.len() >= resume::BIG && t.keeps_parts());
    let old = big.and_then(|t| t.part(src, dst, &meta));
    let (tmp, mut to, mut written) = match old.and_then(|p| Some((resume::reopen_part(&p, &mut from)?, p))) {
        Some((f, p)) => {
            ctx.progress.free.fetch_add(p.at, Relaxed);
            ctx.add(p.at);
            (p.tmp, f, p.at)
        }
        None => {
            io::Seek::rewind(&mut from).map_err(|e| ctx.broken(e, src, false))?;
            let tmp = reserve(dir, OsStr::new(&temp_name(ctx)), false).map_err(|e| ctx.broken(e, dst, true))?;
            let f = File::create(&tmp).map_err(|e| ctx.broken(e, dst, true))?;
            (tmp, f, 0)
        }
    };
    let mut guard = TempFile(tmp.clone(), false);
    if let Some(t) = big {
        t.set_part(src, dst, &tmp, &meta, written);
    }
    let named = std::cell::Cell::new(false);
    let r = pour(&mut from, &mut to, &mut written, ctx, |to, at| {
        let Some(t) = big else { return Ok(()) };
        to.sync_data().map_err(|e| ctx.broken(e, dst, true))?;
        if !named.replace(true) {
            for d in dir.ancestors().take_while(|d| d.starts_with(&t.head.dest)) {
                resume::sync_dir(d).map_err(|e| ctx.broken(e, dst, true))?;
            }
        }
        t.set_part(src, dst, &tmp, &meta, at);
        Ok(())
    }, src, dst);
    if let Err(e) = r {
        if let Some(t) = big.filter(|_| ctx.stays(&e)) {
            guard.1 = true;
            if !e.is::<Halt>() && to.sync_data().is_ok() {
                t.set_part(src, dst, &tmp, &meta, written);
            }
            t.tick(ctx.progress, true);
        }
        return Err(e);
    }
    if verify || big.is_some() {
        to.sync_all().map_err(|e| ctx.broken(e, dst, true))?;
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
    fs::rename(&tmp, dst).map_err(|e| ctx.broken(e, dst, true))?;
    guard.1 = true;
    if verify {
        // исходный файл сейчас удалят: копия должна быть видна и после сбоя
        resume::sync_dir(dir).map_err(|e| ctx.broken(e, dst, true))?;
    }
    if let Some(t) = ctx.trail {
        t.file_done(dst);
    }
    ctx.add(1);
    ctx.progress.files.fetch_add(1, Relaxed);
    Ok(())
}

/// Переливает содержимое. `saved` вызывается время от времени, чтобы закрепить записанное на диске:
/// так и докачивать есть с чего, и полоса не убегает вперёд медленной флешки.
fn pour(from: &mut File, to: &mut File, written: &mut u64, ctx: &Ctx, saved: impl Fn(&File, u64) -> Result<()>, src: &Path, dst: &Path) -> Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    let (mut loose, mut step) = (0, 8 << 20);
    loop {
        ctx.check()?;
        let part = ctx.progress.flow.chunk(buf.len());
        let n = match from.read(&mut buf[..part]) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ctx.broken(e, src, false)),
        };
        to.write_all(&buf[..n]).map_err(|e| ctx.broken(e, dst, true))?;
        *written += n as u64;
        loose += n as u64;
        ctx.add(n as u64);
        if loose >= step {
            let at = std::time::Instant::now();
            saved(to, *written)?;
            loose = 0;
            // быстрому диску — реже, медленному — чаще: пока он пишет, пауза и отмена ждут
            step = match at.elapsed() {
                t if t < Duration::from_millis(100) => (step * 2).min(1 << 30),
                t if t > Duration::from_secs(1) => (step / 2).max(4 << 20),
                _ => step,
            };
        }
        ctx.progress.flow.passed(n as u64, ctx.cancel)?;
    }
}

fn temp_name(ctx: &Ctx) -> String {
    if let Some(t) = ctx.trail {
        return t.temp_name();
    }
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
        if e.is::<Halt>() {
            return Err(e);
        }
        if ctx.gone() {
            return Err(Halt(format!("{e:#}")).into());
        }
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
        fs::create_dir(dst).map_err(|e| ctx.broken(e, dst, true))?;
        if cut {
            resume::sync_dir(dst.parent().unwrap_or(dst)).map_err(|e| ctx.broken(e, dst, true))?;
        }
    } else if let Some(t) = ctx.resumed() {
        t.sweep(dst);
    }
    let (before, kept) = (errs.len(), ctx.progress.kept.load(Relaxed));
    for e in fs::read_dir(src).with_context(|| label(src))? {
        let e = e.with_context(|| label(src))?;
        let (from, to) = (e.path(), dst.join(e.file_name()));
        let fate = match fate(&from, &to, cut, ctx) {
            Ok(f) => f,
            Err(e) if ctx.cancel.is_cancelled() || e.is::<Halt>() => return Err(e),
            Err(e) => {
                errs.push(format!("{e:#}"));
                continue;
            }
        };
        match fate {
            Fate::Go => transfer(&from, &to, cut, by_rename, ctx, errs)?,
            Fate::Skip => skip(&from, ctx)?,
            Fate::Done(_) => settle(&from, cut, ctx)?,
            Fate::Into(to) => transfer(&from, &to, cut, by_rename, ctx, errs)?,
            Fate::Both => {
                let is_dir = is_real_dir(&from);
                let to = reserve(dst, &e.file_name(), is_dir).map_err(|e| ctx.broken(e, dst, true))?;
                if let Some(t) = ctx.trail {
                    t.set_made(&from, &to);
                }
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
    ctx.credit(weigh(src, ctx)?);
    Ok(())
}

/// Что делать с очередным файлом.
enum Fate {
    /// Писать на это место, заменяя.
    Go,
    Skip,
    Both,
    /// Имя уже выбрано до обрыва.
    Into(PathBuf),
    /// Скопирован до обрыва.
    Done(PathBuf),
}

fn fate(src: &Path, dst: &Path, cut: bool, ctx: &Ctx) -> Result<Fate> {
    let choice = ctx.plan.and_then(|p| p.get(dst).copied());
    if let Some(t) = ctx.resumed() {
        let look = |at: &Path, sure| t.compare(src, at, sure, || same_content(src, at, ctx));
        if let Some(to) = t.made(src) {
            return Ok(if look(&to, cut)? == Found::Same { Fate::Done(to) } else { Fate::Into(to) });
        }
        if choice != Some(Choice::Skip) && choice != Some(Choice::Both) && fs::symlink_metadata(dst).is_ok() {
            match look(dst, cut || choice.is_some())? {
                Found::Same => return Ok(Fate::Done(dst.into())),
                Found::Torn => return Ok(Fate::Go),
                Found::Other => {}
            }
        }
    }
    Ok(match taken(src, dst, ctx) {
        None | Some(Choice::Replace) => Fate::Go,
        Some(Choice::Skip) => Fate::Skip,
        Some(Choice::Both) => Fate::Both,
    })
}

/// Засчитывает файл, скопированный до обрыва.
fn settle(src: &Path, cut: bool, ctx: &Ctx) -> Result<()> {
    ctx.credit(weigh(src, ctx)?);
    if cut {
        fs::remove_file(src).with_context(|| trf!("скопировано, но источник не удалён: {}", "copied, but the original was not removed: {}", label(src)))?;
    }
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
        if let Some(t) = ctx.resumed() {
            // перенесённого до обрыва в исходной папке уже нет
            let p = ctx.progress;
            let moved = if cut { t.was.1.saturating_sub(p.total.load(Relaxed)) } else { 0 };
            p.total.fetch_add(moved, Relaxed);
            ctx.credit((moved, 0));
            t.sweep(dest);
        }
        if let Some(t) = ctx.trail {
            t.tick(ctx.progress, true);
        }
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
            // перенесён целиком ещё до обрыва
            if let Some(to) = ctx.resumed().filter(|_| cut).and_then(|t| t.made(src)).filter(|to| fs::symlink_metadata(to).is_ok()) {
                out.push(to);
                continue;
            }
            if ctx.gone() {
                return Err(Halt(tr!("исходный диск пропал", "the source drive is gone").into()).into());
            }
            errs.push(trf!("{}: файл не найден", "{}: file not found", label(src)));
            continue;
        }
        if is_dir && fs::canonicalize(src).is_ok_and(|s| real_dest.starts_with(s)) {
            errs.push(trf!("{}: нельзя поместить каталог внутрь самого себя", "{}: cannot put a folder inside itself", label(src)));
            continue;
        }
        let plain = dest.join(name);
        let onto_itself = same_file(src, &plain);
        // имя, выбранное до обрыва, важнее правил
        let known = ctx.resumed().is_some_and(|t| t.made(src).is_some());
        let fate = if !known && (onto_itself || policy == Conflict::Rename) { Fate::Both } else { fate(src, &plain, cut, ctx)? };
        if cut && onto_itself {
            out.push(plain); // уже на месте
        } else if let Fate::Done(at) = fate {
            settle(src, cut, ctx)?;
            out.push(at);
        } else if matches!(fate, Fate::Skip) {
            skip(src, ctx)?;
        } else {
            // копия поверх самой себя превращается в `_1`, а не портит файл
            let fresh = !matches!(fate, Fate::Go);
            let dst = match fate {
                Fate::Into(to) => to,
                Fate::Both => reserve(dest, name, is_dir).map_err(|e| ctx.broken(e, dest, true))?,
                _ => plain,
            };
            if let Some(t) = ctx.trail.filter(|_| fresh || fs::symlink_metadata(&dst).is_err()) {
                t.set_made(src, &dst);
            }
            let before = errs.len();
            // слияние с существующим каталогом и замену файла вернуть назад нельзя
            let undoable = cut && (fresh || fs::symlink_metadata(&dst).is_err());
            let r = transfer(src, &dst, cut, by_rename, ctx, &mut errs);
            if undoable && r.is_ok() && errs.len() == before {
                ctx.undo.lock().unwrap().push(Step::Moved { from: src.clone(), to: dst.clone() });
            }
            if r.as_ref().is_err_and(|e| ctx.stays(e)) {
                return r.map(|_| out);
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

/// Раскладывает файлы: пары «файл, папка». Недостающие папки создаются, занятое имя получает `_1`.
pub fn put_into(pairs: &[(PathBuf, PathBuf)], ctx: &Ctx) -> Result<Vec<PathBuf>> {
    fn make(d: &Path, ctx: &Ctx) -> Result<()> {
        if d.is_dir() {
            return Ok(());
        }
        make(d.parent().unwrap_or(d), ctx)?;
        fs::create_dir(d).with_context(|| label(d))?;
        ctx.undo.lock().unwrap().push(Step::Made(d.to_path_buf()));
        Ok(())
    }
    ctx.progress.total.store(pairs.len() as u64, Relaxed);
    let (mut out, mut errs) = (vec![], vec![]);
    for (n, (src, dir)) in pairs.iter().enumerate() {
        ctx.check()?;
        let one = || -> Result<PathBuf> {
            fs::symlink_metadata(src).with_context(|| label(src))?;
            make(dir, ctx)?;
            let dst = reserve(dir, src.file_name().context("no name")?, false).with_context(|| label(dir))?;
            // ход показываем в файлах, а не в байтах, поэтому у переноса свой счётчик
            let own = Progress { flow: ctx.progress.flow.clone(), ..Default::default() };
            let r = move_to(src, &dst, &Ctx { progress: &own, ..*ctx });
            // занятое, но не использованное имя освобождаем
            if r.is_err() && fs::symlink_metadata(src).is_ok() && fs::metadata(&dst).is_ok_and(|m| m.len() == 0) {
                let _ = fs::remove_file(&dst);
            }
            r.map(|_| dst)
        };
        match one() {
            Ok(dst) => {
                ctx.undo.lock().unwrap().push(Step::Moved { from: src.clone(), to: dst.clone() });
                out.push(dst);
            }
            Err(e) if ctx.cancel.is_cancelled() => return Err(e),
            Err(e) => errs.push(format!("{e:#}")),
        }
        ctx.progress.done.store(n as u64 + 1, Relaxed);
    }
    finish(errs)?;
    Ok(out)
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
