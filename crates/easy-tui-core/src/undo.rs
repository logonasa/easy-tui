//! Отмена перемещений, переименований и удаления в корзину.
//! Ничего не перезаписывается: если прежнее место занято, шаг не выполняется и остаётся в журнале.
use crate::fsops::{self, Ctx};
use crate::{rename, tr, trf};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Step {
    Moved { from: PathBuf, to: PathBuf },
    /// Созданная папка: при отмене исчезнет, если осталась пустой.
    Made(PathBuf),
    /// Пары «имя сейчас, имя было». Вместе, чтобы вернуть и обмен именами.
    Renamed(Vec<(PathBuf, PathBuf)>),
    /// `at` — место в корзине, если система его сообщила; `since` — секунды Unix до удаления.
    Trashed { was: PathBuf, at: Option<PathBuf>, since: i64 },
    /// Правки, которые вернут прежний текст.
    Edited(crate::replace::Patch),
    #[cfg(unix)]
    Perms(Vec<crate::perms::Old>),
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()
}

impl Step {
    /// Что сделает отмена — по строке на файл.
    pub fn lines(&self) -> Vec<String> {
        let place = |p: &Path| p.parent().unwrap_or(p).display().to_string();
        match self {
            Step::Moved { from, to } => vec![trf!("переместить обратно: {} → {}", "move back: {} → {}", name(to), place(from))],
            Step::Renamed(v) => v.iter().map(|(now, was)| trf!("вернуть имя: {} → {}", "rename back: {} → {}", name(now), name(was))).collect(),
            Step::Made(p) => vec![trf!("убрать пустую папку: {}", "remove the empty folder: {}", name(p))],
            Step::Trashed { was, .. } => vec![trf!("вернуть из корзины: {} → {}", "restore from trash: {} → {}", name(was), place(was))],
            Step::Edited(p) => vec![crate::replace::about(p)],
            #[cfg(unix)]
            Step::Perms(v) => v.iter().map(|o| trf!("вернуть права {:o}: {}", "restore mode {:o}: {}", o.mode, name(&o.path))).collect(),
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Выполняет шаги с конца. Невыполненные возвращаются в журнал через `ctx.undo`.
pub fn run(steps: Vec<Step>, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    ctx.progress.total.store(steps.len() as u64, std::sync::atomic::Ordering::Relaxed);
    let (mut out, mut errs, mut left) = (vec![], vec![], vec![]);
    for s in steps.into_iter().rev() {
        let r = ctx.check().and_then(|_| step(&s, ctx));
        match r {
            Ok(p) => out.extend(p),
            Err(e) => {
                errs.push(format!("{e:#}"));
                left.push(s);
            }
        }
        ctx.progress.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    left.reverse();
    ctx.undo.lock().unwrap().extend(left);
    if ctx.cancel.is_cancelled() {
        bail!(fsops::CANCELLED);
    }
    fsops::finish(errs)?;
    Ok(out)
}

fn free(p: &Path) -> Result<()> {
    if exists(p) {
        bail!("{}", trf!("«{}» уже существует", "“{}” already exists", p.display()));
    }
    let dir = p.parent().unwrap_or(p);
    fs::create_dir_all(dir).with_context(|| dir.display().to_string())
}

fn step(s: &Step, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    match s {
        Step::Moved { from, to } => {
            if !exists(to) {
                bail!("{}", trf!("{}: файл не найден", "{}: file not found", to.display()));
            }
            free(from)?;
            fsops::move_to(to, from, ctx)?;
            Ok(vec![from.clone()])
        }
        Step::Renamed(v) => {
            match v.as_slice() {
                [(now, was)] => rename::rename_one(now, was)?,
                _ => {
                    let now: Vec<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
                    let was: Vec<String> = v.iter().map(|x| name(&x.1)).collect();
                    rename::bulk_rename(&now, &was)?;
                }
            }
            Ok(v.iter().map(|x| x.1.clone()).collect())
        }
        Step::Made(p) => {
            // непустую папку система удалить не даст
            let _ = fs::remove_dir(p);
            Ok(vec![])
        }
        Step::Trashed { was, at, since } => {
            free(was)?;
            restore(was, at.as_deref(), *since)?;
            Ok(vec![was.clone()])
        }
        Step::Edited(p) => crate::replace::apply(p, 0).map(|_| vec![p.path.clone()]),
        #[cfg(unix)]
        Step::Perms(v) => crate::perms::restore(v),
    }
}

fn gone(p: &Path) -> anyhow::Error {
    anyhow::anyhow!("{}", trf!("{}: в корзине уже нет", "{}: no longer in the trash", p.display()))
}

/// Удаляет в корзину. Возвращает место в корзине, если система его сообщает.
#[cfg(not(target_os = "macos"))]
pub fn to_trash(p: &Path) -> Result<Option<PathBuf>> {
    ::trash::delete(p)?;
    Ok(None)
}

#[cfg(not(target_os = "macos"))]
fn restore(was: &Path, _at: Option<&Path>, since: i64) -> Result<()> {
    // корзина помнит путь без симлинков
    let real = match (was.parent().and_then(|d| fs::canonicalize(d).ok()), was.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => was.to_path_buf(),
    };
    // на Windows canonicalize добавляет \\?\
    let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let same = |p: PathBuf| p == real || p == was || (cfg!(windows) && plain(&p).eq_ignore_ascii_case(&plain(&real)));
    let item = ::trash::os_limited::list()?
        .into_iter()
        .filter(|i| same(i.original_path()) && i.time_deleted >= since - 2)
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| gone(was))?;
    ::trash::os_limited::restore_all([item]).map_err(|e| anyhow::anyhow!("{}: {e}", was.display()))
}

/// Finder возвращает ссылку на объект в корзине — по ней файл потом и вернётся.
#[cfg(target_os = "macos")]
pub fn to_trash(p: &Path) -> Result<Option<PathBuf>> {
    const SCRIPT: &str = "on run argv\n\
        set f to POSIX file (item 1 of argv)\n\
        tell application \"Finder\" to set r to (delete f)\n\
        try\n\
        return POSIX path of (r as alias)\n\
        end try\n\
        return \"\"\n\
        end run";
    match osascript(SCRIPT, &[p]) {
        Ok(s) if !exists(p) => {
            let at = (!s.is_empty()).then(|| PathBuf::from(s.trim_end_matches('/')));
            if let Some(at) = &at {
                trash_log(|log| log.push((at.clone(), p.into(), now())));
            }
            Ok(at)
        }
        _ => {
            // Finder недоступен (например, вход по SSH)
            ::trash::delete(p)?;
            Ok(None)
        }
    }
}

#[cfg(target_os = "macos")]
fn restore(was: &Path, at: Option<&Path>, _since: i64) -> Result<()> {
    let Some(at) = at else {
        bail!("{}", trf!("{}: место в корзине неизвестно, верните файл через Finder", "{}: its place in the trash is unknown, restore it in Finder", was.display()));
    };
    // прямой доступ к корзине macOS может запретить, Finder её видит всегда
    if fs::rename(at, was).is_ok() {
        return Ok(());
    }
    finder_move(at, was)
}

/// Переносит объект средствами Finder: ему корзина доступна всегда.
#[cfg(target_os = "macos")]
pub(crate) fn finder_move(at: &Path, was: &Path) -> Result<()> {
    const SCRIPT: &str = "on run argv\n\
        set t to (POSIX file (item 1 of argv)) as alias\n\
        set d to (POSIX file (item 2 of argv)) as alias\n\
        tell application \"Finder\"\n\
        set r to (move t to d)\n\
        if name of r is not (item 3 of argv) then set name of r to (item 3 of argv)\n\
        end tell\n\
        end run";
    let dir = was.parent().unwrap_or(was);
    osascript(SCRIPT, &[at, dir, Path::new(was.file_name().unwrap_or_default())])?;
    if exists(was) { Ok(()) } else { Err(gone(was)) }
}

#[cfg(target_os = "macos")]
fn osascript(script: &str, args: &[&Path]) -> Result<String> {
    let o = std::process::Command::new("/usr/bin/osascript").arg("-e").arg(script).args(args).output()?;
    if !o.status.success() {
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())
}

/// Что лежит в корзине, по словам Finder.
#[cfg(target_os = "macos")]
pub(crate) fn finder_trash() -> Result<Vec<PathBuf>> {
    const SCRIPT: &str = "set out to \"\"\n\
        tell application \"Finder\"\n\
        repeat with i in (get items of trash)\n\
        set out to out & POSIX path of (i as alias) & linefeed\n\
        end repeat\n\
        end tell\n\
        return out";
    Ok(osascript(SCRIPT, &[])?.lines().filter(|l| !l.is_empty()).map(|l| PathBuf::from(l.trim_end_matches('/'))).collect())
}

#[cfg(target_os = "macos")]
pub(crate) fn finder_empty() -> Result<()> {
    osascript("tell application \"Finder\" to empty trash", &[]).map(|_| ())
}

/// Откуда и когда удалено: macOS другим программам этого не сообщает, поэтому список свой.
/// Где лежит, прежний путь, время.
#[cfg(target_os = "macos")]
pub(crate) fn trash_log<T>(f: impl FnOnce(&mut Vec<(PathBuf, PathBuf, i64)>) -> T) -> T {
    let Some(p) = crate::state::file("trash.json") else { return f(&mut vec![]) };
    let _lock = crate::state::lock(&p);
    let mut v: Vec<_> = fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let was = v.clone();
    let r = f(&mut v);
    if v != was {
        if let Ok(b) = serde_json::to_vec(&v) {
            let _ = crate::state::write(&p, &b);
        }
    }
    r
}

/// Заголовок окна подтверждения.
pub fn title(steps: &[Step]) -> &'static str {
    match steps.first() {
        Some(Step::Renamed(_)) => tr!("Отменить переименование", "Undo rename"),
        Some(Step::Edited(_)) => crate::replace::title(),
        #[cfg(unix)]
        Some(Step::Perms(_)) => tr!("Вернуть прежние права", "Restore permissions"),
        Some(Step::Trashed { .. }) => tr!("Вернуть из корзины", "Restore from trash"),
        _ => tr!("Отменить перемещение", "Undo move"),
    }
}
