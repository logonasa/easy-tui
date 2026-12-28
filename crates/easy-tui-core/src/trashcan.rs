//! Корзина как папка: список с прежними именами, возврат на место и окончательное удаление.
use crate::entry::Entry;
use crate::fsops::{self, Ctx};
#[cfg(unix)]
use crate::naming::reserve;
use crate::{tr, trf};
use anyhow::{Context, Result};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::RwLock;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Где файл лежит сейчас.
    pub real: PathBuf,
    pub name: OsString,
    /// Папка, откуда удалён. macOS её не сообщает: известна только для удалённого в easy-tui.
    pub from: Option<PathBuf>,
    /// Когда удалён, секунды с 1970 года.
    pub time: Option<i64>,
    /// Имя, под которым объект знает система.
    id: OsString,
}

impl Item {
    pub fn when(&self) -> Option<SystemTime> {
        let t = self.time.filter(|t| *t > 0)?;
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(t as u64))
    }
}

/// То, что было в корзине при последнем чтении.
static SEEN: RwLock<Vec<Item>> = RwLock::new(Vec::new());

/// Путь корзины в панели. С нулевым байтом ни одна файловая операция его не примет.
pub fn root() -> &'static Path {
    Path::new("\0trash")
}

pub fn is_root(p: &Path) -> bool {
    p == root()
}

/// Объект корзины, которому принадлежит путь: он сам или что-то внутри.
pub fn item(p: &Path) -> Option<Item> {
    SEEN.read().unwrap().iter().find(|i| p.starts_with(&i.real)).cloned()
}

/// Корзина или папка внутри неё.
pub fn holds(p: &Path) -> bool {
    is_root(p) || item(p).is_some()
}

/// Как показать такой путь.
pub fn shown(p: &Path) -> Option<String> {
    let name = tr!("Корзина", "Trash");
    if is_root(p) {
        return Some(name.into());
    }
    let i = item(p)?;
    let rest = p.strip_prefix(&i.real).ok()?;
    Some(Path::new(name).join(&i.name).join(rest).display().to_string().trim_end_matches(['/', '\\']).to_string())
}

/// Содержимое корзины. Новое — сверху решает сортировка по времени удаления.
pub fn read_dir() -> io::Result<Vec<Entry>> {
    let v = list(true).map_err(|e| io::Error::other(format!("{e:#}")))?;
    let out = v
        .iter()
        .map(|i| {
            let mut e = Entry::read(i.real.clone()).unwrap_or_else(|_| blank(&i.real));
            e.name = i.name.to_string_lossy().into_owned();
            e.mtime = i.when().or(e.mtime);
            e.hidden = false;
            e
        })
        .collect();
    *SEEN.write().unwrap() = v;
    Ok(out)
}

/// Файл, о котором система не даёт узнать больше имени.
fn blank(p: &Path) -> Entry {
    Entry {
        name: String::new(),
        path: p.into(),
        is_dir: false,
        is_link: false,
        link_target: None,
        broken: false,
        is_exec: false,
        size: None,
        mtime: None,
        btime: None,
        mode: None,
        hidden: false,
    }
}

/// Сколько объектов в корзине; `None` — система не говорит.
pub fn count() -> Option<usize> {
    list(false).ok().map(|v| v.len())
}

#[cfg(not(target_os = "macos"))]
fn list(_ask: bool) -> Result<Vec<Item>> {
    let v = ::trash::os_limited::list()?;
    Ok(v.into_iter()
        .map(|i| Item {
            real: place(&i.id),
            name: i.name,
            from: Some(i.original_parent),
            time: Some(i.time_deleted).filter(|t| *t > 0),
            id: i.id,
        })
        .filter(|i| i.real.symlink_metadata().is_ok())
        .collect())
}

#[cfg(windows)]
fn place(id: &std::ffi::OsStr) -> PathBuf {
    id.into()
}

/// Рядом с `info/имя.trashinfo` лежит `files/имя`.
#[cfg(all(unix, not(target_os = "macos")))]
fn place(id: &std::ffi::OsStr) -> PathBuf {
    let info = Path::new(id);
    let dir = info.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
    dir.join("files").join(info.file_stem().unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn list(ask: bool) -> Result<Vec<Item>> {
    let mut dirs = vec![crate::places::home().join(".Trash")];
    let uid = unsafe { libc::getuid() }.to_string();
    dirs.extend(std::fs::read_dir("/Volumes").into_iter().flatten().flatten().map(|v| v.path().join(".Trashes").join(&uid)));
    let mut files = Vec::new();
    let mut denied = None;
    let mut finder = std::collections::HashMap::new();
    for (n, d) in dirs.iter().enumerate() {
        // Finder записывает прежние места сам; прочитать их можно с «Полным доступом к диску»
        let store = d.join(".DS_Store");
        if ask && store.metadata().is_ok_and(|m| m.len() < 64 << 20) {
            let v = crate::dsstore::origins(&std::fs::read(&store).unwrap_or_default());
            finder.extend(v.into_iter().filter_map(|(name, o)| Some((d.join(name), original(d, &o)?))));
        }
        match std::fs::read_dir(d) {
            Ok(r) => files.extend(r.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n != ".DS_Store"))),
            Err(e) if n == 0 => denied = Some(e),
            Err(_) => {}
        }
    }
    if let Some(e) = denied {
        // без «Полного доступа к диску» корзину показывает только Finder
        if !ask {
            return Err(e.into());
        }
        files = crate::undo::finder_trash()?;
    }
    let known = crate::undo::trash_log(|log| {
        log.retain(|x| files.contains(&x.0));
        log.clone()
    });
    Ok(files
        .into_iter()
        .filter_map(|real| {
            let k = known.iter().find(|x| x.0 == real);
            let own = real.file_name()?.to_os_string();
            let place = real.with_file_name(crate::dsstore::key(&own.to_string_lossy()));
            let was = k.map(|x| &x.1).or_else(|| finder.get(&place));
            let name = was.and_then(|p| p.file_name()).unwrap_or(&own).to_os_string();
            let from = was.and_then(|p| p.parent()).map(Path::to_path_buf);
            // при переносе в корзину меняется время записи о файле
            let moved = || real.symlink_metadata().ok().map(|m| std::os::unix::fs::MetadataExt::ctime(&m));
            Some(Item { name, from, time: k.map(|x| x.2).or_else(moved), id: real.clone().into(), real })
        })
        .collect())
}

/// Прежний путь по записи Finder: она отсчитывается от корня тома. Папки, которой больше нет, не выдумываем.
#[cfg(any(test, target_os = "macos"))]
fn original(trash: &Path, o: &crate::dsstore::Origin) -> Option<PathBuf> {
    let volume = match trash.parent()? {
        p if p.ends_with(".Trashes") => p.parent()?,
        _ => Path::new("/"),
    };
    let dir = o.dir.trim_start_matches('/');
    let dir = volume.join(dir.strip_prefix("System/Volumes/Data/").unwrap_or(dir));
    let name = o.name.as_ref().filter(|n| !n.is_empty() && !n.contains('/'))?;
    let safe = dir.components().all(|c| c != std::path::Component::ParentDir);
    (safe && dir.is_dir()).then(|| dir.join(name))
}

/// Когда в корзине что-то изменилось; `None` — система не говорит.
pub fn changed() -> Option<SystemTime> {
    let dir = if cfg!(target_os = "macos") {
        crate::places::home().join(".Trash")
    } else if cfg!(unix) {
        dirs::data_dir()?.join("Trash").join("info")
    } else {
        return None;
    };
    dir.metadata().and_then(|m| m.modified()).ok()
}

/// Возвращает объекты на прежнее место или в папку `to`. Занятое имя получает `_1`.
pub fn restore(items: &[PathBuf], to: Option<&Path>, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    ctx.progress.total.store(items.len() as u64, Relaxed);
    let (mut out, mut errs) = (vec![], vec![]);
    for p in items {
        if ctx.cancel.is_cancelled() {
            anyhow::bail!(fsops::CANCELLED);
        }
        let r = item(p).filter(|i| i.real == *p).context(tr!("в корзине уже нет", "no longer in the trash")).and_then(|i| {
            let dir = to.map(Path::to_path_buf).or(i.from.clone()).context(tr!("неизвестно, откуда файл удалён", "it is unknown where the file was deleted from"))?;
            std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
            put_back(&i, &dir, ctx)
        });
        match r {
            Ok(p) => out.push(p),
            Err(e) => {
                let name = item(p).map_or_else(|| p.display().to_string(), |i| i.name.to_string_lossy().into_owned());
                errs.push(trf!("«{name}» не вернулся: {e:#}", "“{name}” was not restored: {e:#}"));
            }
        }
        ctx.progress.done.fetch_add(1, Relaxed);
    }
    fsops::finish(errs)?;
    Ok(out)
}

#[cfg(windows)]
fn put_back(i: &Item, dir: &Path, _ctx: &Ctx) -> Result<PathBuf> {
    let dst = crate::naming::unique_path(dir, &i.name, i.real.is_dir());
    let name = dst.file_name().unwrap_or(&i.name).to_os_string();
    ::trash::os_limited::restore_all([system(i, dir.into(), name)]).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(dst)
}

#[cfg(unix)]
fn put_back(i: &Item, dir: &Path, ctx: &Ctx) -> Result<PathBuf> {
    let is_dir = i.real.symlink_metadata().is_ok_and(|m| m.is_dir());
    let dst = reserve(dir, &i.name, is_dir)?;
    // пустая заготовка уступает место; на другом диске файл копируется
    let r = match std::fs::rename(&i.real, &dst) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => fsops::move_to(&i.real, &dst, ctx),
        r => r.map_err(Into::into),
    };
    if let Err(e) = r {
        // непустую папку remove_dir не тронет
        let _ = if is_dir { std::fs::remove_dir(&dst) } else { std::fs::remove_file(&dst) };
        #[cfg(target_os = "macos")]
        {
            // отказ Finder объясняет больше, чем «Operation not permitted»
            return crate::undo::finder_move(&i.real, &dst).map(|_| dst).with_context(|| format!("{e:#}"));
        }
        #[cfg(not(target_os = "macos"))]
        return Err(e);
    }
    forget(i);
    Ok(dst)
}

#[cfg(windows)]
fn system(i: &Item, original_parent: PathBuf, name: OsString) -> ::trash::TrashItem {
    ::trash::TrashItem { id: i.id.clone(), name, original_parent, time_deleted: i.time.unwrap_or(0) }
}

/// Описание объекта больше не нужно.
#[cfg(unix)]
fn forget(i: &Item) {
    if cfg!(not(target_os = "macos")) {
        let _ = std::fs::remove_file(&i.id);
    }
}

/// Удаляет объекты навсегда.
#[cfg(unix)]
pub fn purge(items: &[PathBuf], ctx: &Ctx) -> Result<()> {
    let known: Vec<Item> = items.iter().filter_map(|p| item(p).filter(|i| i.real == *p)).collect();
    let real: Vec<PathBuf> = known.iter().map(|i| i.real.clone()).collect();
    let r = fsops::delete(&real, ctx);
    let left = |i: &Item| i.real.symlink_metadata().is_ok();
    known.iter().filter(|i| !left(i)).for_each(forget);
    #[cfg(target_os = "macos")]
    if r.is_err() && !ctx.cancel.is_cancelled() {
        // нет доступа к корзине: Finder может только очистить её целиком
        if known.len() == SEEN.read().unwrap().len() && crate::undo::finder_empty().is_ok() {
            return Ok(());
        }
        return r.context(tr!("дайте терминалу «Полный доступ к диску» в настройках macOS", "give your terminal Full Disk Access in macOS settings"));
    }
    r
}

#[cfg(windows)]
pub fn purge(items: &[PathBuf], ctx: &Ctx) -> Result<()> {
    ctx.progress.total.store(items.len() as u64, Relaxed);
    let mut errs = Vec::new();
    for p in items {
        if ctx.cancel.is_cancelled() {
            anyhow::bail!(fsops::CANCELLED);
        }
        if let Some(i) = item(p).filter(|i| i.real == *p) {
            let t = system(&i, i.from.clone().unwrap_or_default(), i.name.clone());
            if let Err(e) = ::trash::os_limited::purge_all([t]) {
                errs.push(format!("{}: {e}", i.name.to_string_lossy()));
            }
        }
        ctx.progress.done.fetch_add(1, Relaxed);
    }
    fsops::finish(errs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsstore::Origin;

    #[test]
    fn finder_records_become_paths() {
        let d = tempfile::tempdir().unwrap();
        let v = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(v.join("Docs")).unwrap();
        let o = |dir: &str, name: &str| Origin { dir: dir.into(), name: Some(name.into()) };
        let usb = v.join(".Trashes/501");
        assert_eq!(original(&usb, &o("Docs/", "ж.txt")), Some(v.join("Docs/ж.txt")));
        assert_eq!(original(&usb, &o("Gone/", "x")), None);
        assert_eq!(original(&usb, &o("Docs/../..", "x")), None);
        assert_eq!(original(&usb, &o("Docs", "../x")), None);
        #[cfg(unix)]
        {
            let abs = v.join("Docs").display().to_string();
            for dir in [abs.clone(), abs.trim_start_matches('/').into(), format!("System/Volumes/Data{abs}/")] {
                assert_eq!(original(Path::new("/Users/me/.Trash"), &o(&dir, "x")), Some(v.join("Docs/x")));
            }
        }
    }
}
