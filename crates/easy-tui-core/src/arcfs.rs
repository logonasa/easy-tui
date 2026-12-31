//! Архив как папка: содержимое видно и копируется без распаковки целиком.
//!
//! Открытый архив живёт по своему же пути: файл `a.zip`, а внутри него `a.zip/папка/файл`.
//! Таких путей на диске нет, поэтому каждый, кто их получает, спрашивает этот модуль.
//! Менять архив нельзя, а нужные файлы достаются во временную папку, закрытую для других.
use crate::archive::{self, feed_password, is_packed_tar, Item};
use crate::entry::{ext_of, Entry};
use crate::fsops::{self, Conflict, Ctx, Progress};
use crate::naming::reserve;
use crate::{storage, tr, trf, CancellationToken};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

/// Архив с ещё большим числом файлов показывается не целиком.
const MAX_ITEMS: usize = 1_000_000;

struct Node {
    name: String,
    /// Имя, под которым файл записан в архиве.
    raw: String,
    dir: bool,
    size: u64,
    mtime: Option<SystemTime>,
    kids: Vec<usize>,
}

struct Mount {
    /// Путь, по которому архив открыт. У вложенного архива он сам внутри другого.
    at: PathBuf,
    /// Настоящий файл на диске.
    file: PathBuf,
    stamp: (Option<SystemTime>, u64),
    bin: Option<PathBuf>,
    password: Option<String>,
    nodes: Vec<Node>,
    index: HashMap<String, usize>,
    temp: Temp,
    ready: Mutex<HashMap<String, PathBuf>>,
}

static MOUNTS: RwLock<Vec<Arc<Mount>>> = RwLock::new(Vec::new());
/// Папки с файлами, отданными другим программам: удаляются только при выходе.
static KEPT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Временная папка архива; появляется, когда понадобится.
#[derive(Default)]
struct Temp {
    dir: Mutex<Option<PathBuf>>,
    keep: AtomicBool,
}

/// Без пароля не прочитать даже список файлов, или пароль неверный.
#[derive(Debug)]
pub struct NeedPassword;
impl std::fmt::Display for NeedPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(tr!("файл зашифрован: откройте архив снова и введите верный пароль", "the file is encrypted: open the archive again and enter the correct password"))
    }
}
impl std::error::Error for NeedPassword {}

const TEMP: &str = "easy-tui-arc-";

fn counter() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Relaxed)
}

/// Папка, в которую может заглянуть только владелец.
fn private_dir(p: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

impl Temp {
    /// Новая пустая папка внутри временной.
    fn sub(&self) -> Result<PathBuf> {
        let mut d = self.dir.lock().unwrap();
        if d.is_none() {
            // чужая папка с таким именем не подойдёт: create падает, если путь занят
            let made = (0..100).find_map(|_| {
                let p = std::env::temp_dir().join(format!("{TEMP}{}-{}", std::process::id(), counter()));
                private_dir(&p).ok().map(|_| p)
            });
            *d = Some(made.context(tr!("не создаётся временная папка", "could not create a temporary folder"))?);
        }
        let p = d.as_ref().expect("just set").join(counter().to_string());
        private_dir(&p).with_context(|| p.display().to_string())?;
        Ok(p)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Some(d) = self.dir.get_mut().unwrap().take() {
            if self.keep.load(Relaxed) {
                KEPT.lock().unwrap().push(d);
            } else {
                let _ = fs::remove_dir_all(d);
            }
        }
    }
}

/// Папки, оставшиеся после аварийного завершения. На Windows чужой процесс не проверить, поэтому и возраст.
pub fn sweep() {
    for e in fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let n = e.file_name();
        let pid = n.to_str().and_then(|n| n.strip_prefix(TEMP)?.split('-').next()?.parse::<u32>().ok());
        let old = || e.metadata().ok().and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(86_400));
        if pid.is_some_and(|p| !archive::alive(p)) && (cfg!(unix) || old()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

// ---- чтение списка ----

/// Чтение, которое прерывается отменой.
struct Watched<'a, R>(R, &'a CancellationToken);
impl<R: Read> Read for Watched<'_, R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.1.is_cancelled() {
            return Err(io::Error::other(fsops::CANCELLED));
        }
        self.0.read(b)
    }
}

/// 7z, распаковывающий tar в трубу: завершается вместе с читателем.
struct Piped(Child);
impl Read for Piped {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.stdout.as_mut().map_or(Ok(0), |o| o.read(b))
    }
}
impl Drop for Piped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn need(bin: Option<&Path>) -> Result<&Path> {
    bin.context(tr!("для этого архива нужен 7-Zip (7zz, 7z или 7za)", "this archive needs 7-Zip (7zz, 7z or 7za)"))
}

fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Поток tar, если это tar, в том числе сжатый.
fn tar_stream<'a>(file: &Path, bin: Option<&Path>, limit: u64, cancel: &'a CancellationToken) -> Result<Option<Box<dyn Read + 'a>>> {
    let n = file_name(file);
    let open = || File::open(file).map(BufReader::new);
    Ok(Some(if n.ends_with(".tar") {
        Box::new(Watched(open()?.take(limit), cancel))
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Box::new(Watched(flate2::read::MultiGzDecoder::new(open()?).take(limit), cancel))
    } else if is_packed_tar(&n) {
        let k = Command::new(need(bin)?)
            .args(["x", "-so", "-bsp0", "--"])
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        Box::new(Watched(Piped(k).take(limit), cancel))
    } else {
        return Ok(None);
    }))
}

fn is_zip(file: &Path) -> bool {
    matches!(ext_of(&file_name(file)).as_str(), "zip" | "jar" | "apk")
}

fn zip_items(file: &Path, cap: usize) -> Result<Vec<Item>> {
    use chrono::TimeZone;
    let mut z = zip::ZipArchive::new(BufReader::new(File::open(file)?))?;
    let mut v = Vec::new();
    for i in 0..z.len().min(cap) {
        let Ok(f) = z.by_index_raw(i) else { continue };
        let t = f.last_modified().and_then(|t| {
            let (h, m, s) = (t.hour() as u32, t.minute() as u32, t.second() as u32);
            chrono::Local.with_ymd_and_hms(t.year() as i32, t.month() as u32, t.day() as u32, h, m, s).earliest()
        });
        v.push(Item {
            path: f.name().map_or_else(|_| "?".into(), |n| n.into_owned()),
            is_dir: f.is_dir(),
            size: f.size(),
            packed: Some(f.compressed_size()),
            mtime: t.map(SystemTime::from),
            encrypted: f.encrypted(),
        });
    }
    Ok(v)
}

/// Для превью: быстро, внутренними средствами, где это возможно.
pub fn list(file: &Path, bin: Option<&Path>, cap: usize, cancel: &CancellationToken) -> Result<Vec<Item>> {
    if is_zip(file) {
        if let Ok(v) = zip_items(file, cap) {
            return Ok(v);
        }
    }
    // большой tar показываем частично, а не читаем минутами
    items(file, bin, None, cap, 2 << 30, cancel)
}

fn items(file: &Path, bin: Option<&Path>, password: Option<&str>, cap: usize, limit: u64, cancel: &CancellationToken) -> Result<Vec<Item>> {
    if let Some(r) = tar_stream(file, bin, limit, cancel)? {
        let mut a = tar::Archive::new(r);
        let mut v = Vec::new();
        for (i, f) in a.entries()?.take(cap).enumerate() {
            let f = match f {
                Ok(f) => f,
                Err(_) if cancel.is_cancelled() => bail!(fsops::CANCELLED),
                Err(e) if i == 0 => return Err(e).context(tr!("архив не читается: он повреждён", "the archive is damaged")),
                Err(_) => break, // конец повреждён: показываем, что прочлось
            };
            v.push(Item {
                path: String::from_utf8_lossy(&f.path_bytes()).into(),
                is_dir: f.header().entry_type().is_dir(),
                size: f.size(),
                mtime: f.header().mtime().ok().map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s)),
                ..Item::default()
            });
        }
        return Ok(v);
    }
    if bin.is_none() && is_zip(file) {
        return zip_items(file, cap);
    }
    let mut c = Command::new(need(bin)?);
    c.args(["l", "-slt", "-ba", "-sccUTF-8", "--"]).arg(file);
    let mut v = archive::parse_listing(&seven(&mut c, password, cancel)?);
    v.truncate(cap);
    Ok(v)
}

/// Запускает 7z и возвращает весь его вывод; пароль идёт в stdin.
fn seven(c: &mut Command, password: Option<&str>, cancel: &CancellationToken) -> Result<String> {
    let mut k = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    feed_password(&mut k, password);
    let (mut o, mut e) = (k.stdout.take().expect("pipe"), k.stderr.take().expect("pipe"));
    let read = |r: &mut dyn Read| {
        let mut v = Vec::new();
        let _ = r.take(1 << 30).read_to_end(&mut v);
        String::from_utf8_lossy(&v).into_owned()
    };
    std::thread::scope(|s| {
        let (o, e) = (s.spawn(move || read(&mut o)), s.spawn(move || read(&mut e)));
        let mut nap = Duration::from_millis(2);
        let st = loop {
            if let Some(st) = k.try_wait()? {
                break st;
            }
            if cancel.is_cancelled() {
                let _ = k.kill();
                let _ = k.wait();
                bail!(fsops::CANCELLED);
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(30));
        };
        let (o, e) = (o.join().unwrap_or_default(), e.join().unwrap_or_default());
        if st.success() {
            return Ok(o);
        }
        let all = format!("{e}\n{o}");
        if archive::needs_password(&all) {
            return Err(NeedPassword.into());
        }
        let why = all.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("7z").to_string();
        Err(anyhow!("{}", trf!("7z не смог прочитать архив: {why}", "7z could not read the archive: {why}")))
    })
}

/// Имя из архива без `./`, `/` в начале и пустых частей. `..` наружу не выпустит: такие имена пропускаются.
fn parts(raw: &str) -> Option<Vec<&str>> {
    let v: Vec<&str> = raw.split(|c| c == '/' || cfg!(windows) && c == '\\').filter(|p| !matches!(*p, "" | ".")).collect();
    let bad = |p: &&str| *p == ".." || p.contains('\0') || cfg!(windows) && p.contains(':');
    (!v.is_empty() && !v.iter().any(bad)).then_some(v)
}

fn tree(items: Vec<Item>) -> (Vec<Node>, HashMap<String, usize>) {
    let mut nodes = vec![Node { name: String::new(), raw: String::new(), dir: true, size: 0, mtime: None, kids: vec![] }];
    let mut index = HashMap::from([(String::new(), 0)]);
    for i in items {
        let Some(p) = parts(&i.path) else { continue };
        let (mut at, mut path) = (0, String::new());
        let mut chain = vec![0];
        for (n, name) in p.iter().enumerate() {
            if n > 0 {
                path.push('/');
            }
            path.push_str(name);
            let last = n + 1 == p.len();
            let id = *index.entry(path.clone()).or_insert_with(|| {
                nodes.push(Node { name: name.to_string(), raw: path.clone(), dir: true, size: 0, mtime: None, kids: vec![] });
                let id = nodes.len() - 1;
                nodes[at].kids.push(id);
                if last {
                    nodes[id].dir = i.is_dir;
                }
                id
            });
            if last {
                let k = &mut nodes[id];
                k.raw.clone_from(&i.path);
                k.mtime = i.mtime;
                if !k.dir {
                    // повторная запись того же файла в tar заменяет прежнюю
                    let old = std::mem::replace(&mut k.size, i.size);
                    for c in &chain {
                        nodes[*c].size = nodes[*c].size.saturating_sub(old) + i.size;
                    }
                }
            } else {
                nodes[id].dir = true;
            }
            chain.push(id);
            at = id;
        }
    }
    (nodes, index)
}

fn stamp(p: &Path) -> (Option<SystemTime>, u64) {
    p.metadata().map_or((None, 0), |m| (m.modified().ok(), m.len()))
}

// ---- открытые архивы ----

fn load(at: &Path, file: PathBuf, bin: Option<PathBuf>, password: Option<String>, cancel: &CancellationToken) -> Result<(Arc<Mount>, bool)> {
    let stamp = stamp(&file);
    let v = items(&file, bin.as_deref(), password.as_deref(), MAX_ITEMS, u64::MAX, cancel)?;
    let secret = v.iter().filter(|i| i.encrypted && !i.is_dir).min_by_key(|i| i.size).and_then(|i| Some(parts(&i.path)?.join("/")));
    let locked = password.is_none() && secret.is_some();
    let check = secret.filter(|_| password.is_some());
    let (nodes, index) = tree(v);
    let m = Arc::new(Mount { at: at.into(), file, stamp, bin, password, nodes, index, temp: Temp::default(), ready: Mutex::default() });
    if let Some(i) = check {
        // список открыт и без пароля, поэтому пароль проверяем на самом маленьком файле
        let (progress, undo) = (Progress::default(), Mutex::default());
        m.extract(&[i], &m.temp.sub()?, &Ctx { cancel, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None })?;
    }
    let mut all = MOUNTS.write().unwrap();
    all.retain(|x| x.at != at);
    all.push(m.clone());
    Ok((m, locked))
}

/// Открывает архив. `true` — файлы внутри зашифрованы, а пароль не задан.
pub fn mount(at: &Path, bin: Option<PathBuf>, password: Option<String>, cancel: &CancellationToken) -> Result<bool> {
    let file = if is_inside(at) { fetch(at, cancel)? } else { at.to_path_buf() };
    load(at, file, bin, password, cancel).map(|x| x.1)
}

/// Архив, в котором лежит путь, и имя внутри него. Сам архив — пустое имя.
fn find(p: &Path) -> Option<(Arc<Mount>, String)> {
    let all = MOUNTS.read().unwrap();
    let m = all.iter().filter(|m| p.starts_with(&m.at)).max_by_key(|m| m.at.components().count())?;
    let rest = p.strip_prefix(&m.at).ok()?;
    let v: Option<Vec<&str>> = rest.components().map(|c| matches!(c, Component::Normal(_)).then(|| c.as_os_str().to_str())?).collect();
    Some((m.clone(), v?.join("/")))
}

/// Папка открыта внутри архива (или это сам архив).
pub fn holds(dir: &Path) -> bool {
    find(dir).is_some()
}

/// Файл лежит внутри архива. Сам файл архива — нет.
pub fn is_inside(p: &Path) -> bool {
    p.parent().is_some_and(holds)
}

/// Архив, лежащий на диске, для пути внутри него.
pub fn outer(p: &Path) -> Option<PathBuf> {
    let all = MOUNTS.read().unwrap();
    all.iter().filter(|m| p.starts_with(&m.at)).min_by_key(|m| m.at.components().count()).map(|m| m.at.clone())
}

pub struct Stat {
    pub is_dir: bool,
    pub size: u64,
}

pub fn stat(p: &Path) -> Option<Stat> {
    let (m, inner) = find(p)?;
    let n = &m.nodes[*m.index.get(&inner)?];
    Some(Stat { is_dir: n.dir, size: n.size })
}

/// `None` — это обычная папка.
pub fn read_dir(dir: &Path, cancel: &CancellationToken) -> Option<io::Result<Vec<Entry>>> {
    let (mut m, inner) = find(dir)?;
    if stamp(&m.file) != m.stamp {
        // архив изменили, пока он открыт
        m = match load(&m.at.clone(), m.file.clone(), m.bin.clone(), m.password.clone(), cancel) {
            Ok(x) => x.0,
            Err(e) => {
                if !cancel.is_cancelled() {
                    MOUNTS.write().unwrap().retain(|x| x.at != m.at);
                }
                return Some(Err(io::Error::other(format!("{e:#}"))));
            }
        };
    }
    let Some(d) = m.index.get(&inner).map(|i| &m.nodes[*i]).filter(|n| n.dir) else {
        return Some(Err(io::Error::new(io::ErrorKind::NotFound, tr!("в архиве нет такой папки", "no such folder in the archive"))));
    };
    let one = |i: &usize| {
        let n = &m.nodes[*i];
        Entry {
            name: n.name.clone(),
            path: dir.join(&n.name),
            is_dir: n.dir,
            is_link: false,
            link_target: None,
            broken: false,
            is_exec: false,
            size: Some(n.size),
            mtime: n.mtime,
            btime: None,
            mode: None,
            hidden: n.name.starts_with('.'),
        }
    };
    Some(Ok(d.kids.iter().map(one).collect()))
}

/// Закрытые архивы: их временные файлы удаляются вместе с этим значением.
#[must_use]
pub struct Closed(#[allow(dead_code)] Vec<Arc<Mount>>);

/// Закрывает архивы, которые больше никому не нужны.
pub fn retain(used: impl Fn(&Path) -> bool) -> Option<Closed> {
    if MOUNTS.read().unwrap().iter().all(|m| used(&m.at)) {
        return None;
    }
    let mut all = MOUNTS.write().unwrap();
    let (keep, gone) = std::mem::take(&mut *all).into_iter().partition(|m| used(&m.at));
    *all = keep;
    Some(Closed(gone))
}

/// При выходе: закрыть всё и убрать временные файлы.
pub fn clear() {
    let all = std::mem::take(&mut *MOUNTS.write().unwrap());
    all.iter().for_each(|m| m.temp.keep.store(false, Relaxed));
    drop(all);
    for d in std::mem::take(&mut *KEPT.lock().unwrap()) {
        let _ = fs::remove_dir_all(d);
    }
}

// ---- извлечение ----

impl Mount {
    /// Достаёт файлы и папки в `to`, сохраняя пути.
    fn extract(&self, inner: &[String], to: &Path, ctx: &Ctx) -> Result<()> {
        let bin = self.bin.as_deref();
        if let Some(r) = tar_stream(&self.file, bin, u64::MAX, ctx.cancel)? {
            let want: HashSet<&str> = inner.iter().map(String::as_str).collect();
            let mut a = tar::Archive::new(r);
            for f in a.entries()? {
                let mut f = f?;
                let raw = String::from_utf8_lossy(&f.path_bytes()).into_owned();
                let Some(p) = parts(&raw) else { continue };
                if (1..=p.len()).any(|n| want.contains(p[..n].join("/").as_str())) {
                    f.unpack_in(to).with_context(|| raw.clone())?;
                }
            }
            return Ok(());
        }
        let Some(bin) = bin else {
            return self.unzip(inner, to, ctx);
        };
        // список файлом: имена не зависят от кодировки системы и не принимаются за ключи
        let list = self.temp.sub()?.join("names");
        let mut f = File::create(&list)?;
        for i in inner {
            let raw = &self.nodes[*self.index.get(i).context(tr!("в архиве нет такого файла", "no such file in the archive"))?].raw;
            if raw.contains(['\n', '\r']) {
                bail!("{}", tr!("имя с переводом строки: распакуйте архив целиком", "the name contains a line break: extract the whole archive"));
            }
            // кавычки сохраняют пробелы по краям
            let q = if raw.contains('"') { "" } else { "\"" };
            writeln!(f, "{q}{raw}{q}")?;
        }
        drop(f);
        let arg = |k: &str, p: &Path| {
            let mut s = std::ffi::OsString::from(k);
            s.push(p);
            s
        };
        let mut k = Command::new(bin)
            .args(["x", "-y", "-spd", "-scsUTF-8", "-bso0", "-bsp1"])
            .arg(arg("-o", to))
            .arg(arg("-i@", &list))
            .arg("--")
            .arg(&self.file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        feed_password(&mut k, self.password.as_deref());
        let r = archive::wait(vec![k], ctx);
        let _ = fs::remove_dir_all(list.parent().expect("has a parent"));
        r.map_err(|e| {
            if archive::needs_password(&e.to_string()) {
                NeedPassword.into()
            } else {
                e
            }
        })
    }

    /// Обычный zip, когда 7-Zip не установлен.
    fn unzip(&self, inner: &[String], to: &Path, ctx: &Ctx) -> Result<()> {
        let mut z = zip::ZipArchive::new(BufReader::new(File::open(&self.file)?))?;
        for i in 0..z.len() {
            ctx.check()?;
            let mut f = z.by_index(i)?;
            let raw = f.name()?.into_owned();
            let Some(p) = parts(&raw) else { continue };
            if !(1..=p.len()).any(|n| inner.contains(&p[..n].join("/"))) {
                continue;
            }
            let out = p.iter().fold(to.to_path_buf(), |a, b| a.join(b));
            if f.is_dir() {
                fs::create_dir_all(&out)?;
            } else {
                fs::create_dir_all(out.parent().unwrap_or(to))?;
                io::copy(&mut Watched(&mut f, ctx.cancel), &mut File::create_new(&out)?).with_context(|| raw.clone())?;
            }
        }
        Ok(())
    }
}

fn joined(base: &Path, inner: &str) -> PathBuf {
    inner.split('/').fold(base.to_path_buf(), |a, b| a.join(b))
}

/// Настоящая копия одного файла из архива.
pub fn fetch(p: &Path, cancel: &CancellationToken) -> Result<PathBuf> {
    let (m, inner) = find(p).context(tr!("архив уже закрыт", "the archive is already closed"))?;
    if let Some(f) = m.ready.lock().unwrap().get(&inner).filter(|f| f.exists()) {
        return Ok(f.clone());
    }
    let dir = m.temp.sub()?;
    let (progress, undo) = (Progress::default(), Mutex::default());
    let ctx = Ctx { cancel, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None };
    let r = m.extract(std::slice::from_ref(&inner), &dir, &ctx).and_then(|_| {
        let f = joined(&dir, &inner);
        // ссылка из архива могла бы увести к любому файлу
        if !f.symlink_metadata().is_ok_and(|m| m.is_file()) {
            bail!("{}", tr!("это не обычный файл, или его имя здесь недопустимо: распакуйте архив целиком", "not a regular file, or its name is not allowed here: extract the whole archive"));
        }
        Ok(f)
    });
    match r {
        Ok(f) => {
            #[cfg(unix)]
            {
                // это копия: правка в редакторе в архив не попадёт
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&f, fs::Permissions::from_mode(0o400));
            }
            m.ready.lock().unwrap().insert(inner, f.clone());
            Ok(f)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(dir);
            Err(e)
        }
    }
}

/// Копия для другой программы: доживёт до выхода из easy-tui.
pub fn fetch_to_open(p: &Path, cancel: &CancellationToken) -> Result<PathBuf> {
    let f = fetch(p, cancel)?;
    if let Some((m, _)) = find(p) {
        m.temp.keep.store(true, Relaxed);
    }
    Ok(f)
}

/// Копирует файлы и папки из архива в обычную папку.
pub fn copy_out(items: &[PathBuf], dest: &Path, policy: Conflict, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    if holds(dest) {
        bail!("{}", tr!("внутрь архива вставить нельзя", "you cannot paste into an archive"));
    }
    let mut groups: Vec<(Arc<Mount>, Vec<String>)> = Vec::new();
    for p in items {
        let (m, inner) = find(p).filter(|x| !x.1.is_empty()).context(tr!("архив уже закрыт", "the archive is already closed"))?;
        match groups.iter_mut().find(|g| Arc::ptr_eq(&g.0, &m)) {
            Some(g) => g.1.push(inner),
            None => groups.push((m, vec![inner])),
        }
    }
    let mut out = Vec::new();
    for (m, inner) in groups {
        // рядом с назначением готовые файлы встают на место мгновенно; по сети — сначала локально
        let stage = if storage::is_remote(dest) {
            m.temp.sub()?
        } else {
            reserve(dest, format!(".easy-tui-{}-{}.part", std::process::id(), counter()).as_ref(), true)?
        };
        let r = m.extract(&inner, &stage, ctx).and_then(|_| {
            let v: Vec<PathBuf> = inner.iter().map(|i| joined(&stage, i)).collect();
            if let Some(p) = v.iter().find(|p| p.symlink_metadata().is_err()) {
                bail!("{}", trf!("не удалось достать «{}»: распакуйте архив целиком", "could not get “{}”: extract the whole archive", p.file_name().unwrap_or_default().to_string_lossy()));
            }
            // возвращать во временную папку нечего, поэтому журнал отмены здесь свой
            let (progress, undo) = (Progress { flow: ctx.progress.flow.clone(), ..Default::default() }, Mutex::default());
            fsops::paste(&v, dest, true, policy, &Ctx { cancel: ctx.cancel, progress: &progress, verify_content: false, undo: &undo, plan: ctx.plan, trail: None })
        });
        let _ = fs::remove_dir_all(&stage);
        out.extend(r?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, size: u64) -> Item {
        Item { path: path.into(), is_dir: path.ends_with('/'), size, ..Item::default() }
    }

    #[test]
    fn builds_tree_and_skips_dangerous_names() {
        let v = vec![item("./a/b/c.txt", 5), item("a/", 0), item("../evil", 9), item("/etc/x", 3), item("a/../../y", 9), item("a/b/c.txt", 7), item("d//e", 1), item("", 1)];
        let (n, ix) = tree(v);
        let get = |p: &str| ix.get(p).map(|i| (n[*i].dir, n[*i].size));
        assert_eq!((get("a"), get("a/b"), get("a/b/c.txt")), (Some((true, 7)), Some((true, 7)), Some((false, 7))));
        assert_eq!((get("etc/x"), get("d/e"), get("")), (Some((false, 3)), Some((false, 1)), Some((true, 11))));
        assert!(ix.keys().all(|k| !k.contains("evil") && !k.contains('y')));
    }

    struct Kit {
        dir: tempfile::TempDir,
        bin: Option<PathBuf>,
        ctx: (CancellationToken, Progress, Mutex<Vec<crate::undo::Step>>),
    }
    impl Kit {
        fn new() -> Kit {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            for (p, s) in [("папка один/вложенная/файл *?.txt", "1"), ("папка один/вложенная/файл ab.txt", "два"), ("b/@odd name", "3"), ("b/-dash", "4"), ("b/q\"uote", "5"), (" lead", "6")] {
                // такие имена в Windows недопустимы
                if cfg!(unix) || !p.contains(['*', '"']) {
                    let f = src.join(p);
                    fs::create_dir_all(f.parent().unwrap()).unwrap();
                    fs::write(f, s).unwrap();
                }
            }
            Kit { dir, bin: archive::find_7z(""), ctx: Default::default() }
        }
        fn pack(&self, name: &str, args: &[&str]) -> Option<PathBuf> {
            let p = self.dir.path().join(name);
            let o = Command::new(self.bin.as_ref()?).current_dir(self.dir.path().join("src")).args(["a", "-bso0"]).args(args).arg(&p).arg(".").output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            Some(p)
        }
        fn ctx(&self) -> Ctx<'_> {
            Ctx { cancel: &self.ctx.0, progress: &self.ctx.1, verify_content: false, undo: &self.ctx.2, plan: None, trail: None }
        }
        fn names(&self, d: &Path) -> Vec<String> {
            let mut v: Vec<_> = read_dir(d, &self.ctx.0).unwrap().unwrap().into_iter().map(|e| e.name).collect();
            v.sort();
            v
        }
        /// Просмотр, чтение одного файла и копирование наружу.
        fn check(&self, at: &Path, bin: Option<PathBuf>) {
            assert!(!mount(at, bin, None, &self.ctx.0).unwrap());
            assert_eq!(self.names(at), [" lead", "b", "папка один"], "{}", at.display());
            assert!(holds(at) && !is_inside(at) && is_inside(&at.join("b")) && !holds(at.parent().unwrap()));
            assert!(stat(&at.join("b")).unwrap().is_dir);
            let deep = at.join("папка один").join("вложенная");
            let f = fetch(&deep.join("файл ab.txt"), &self.ctx.0).unwrap();
            assert_eq!(fs::read_to_string(&f).unwrap(), "два");
            #[cfg(unix)]
            assert_eq!(fetch(&deep.join("файл *?.txt"), &self.ctx.0).map(|f| fs::read_to_string(f).unwrap()).unwrap(), "1");
            assert_eq!(fs::read_to_string(fetch(&at.join(" lead"), &self.ctx.0).unwrap()).unwrap(), "6");
            assert!(fetch(&at.join("b"), &self.ctx.0).is_err() && fetch(&at.join("нет"), &self.ctx.0).is_err());

            let out = self.dir.path().join(format!("out-{}", counter()));
            fs::create_dir(&out).unwrap();
            fs::write(out.join(" lead"), "моё").unwrap();
            let v = [at.join("b"), at.join(" lead")];
            copy_out(&v, &out, Conflict::Rename, &self.ctx()).unwrap();
            assert_eq!(fs::read_to_string(out.join("b").join("-dash")).unwrap(), "4");
            assert_eq!(fs::read_to_string(out.join(" lead")).unwrap(), "моё");
            assert_eq!(fs::read_dir(&out).unwrap().count(), 3, "временная папка убрана");
            copy_out(&v, &out, Conflict::Overwrite, &self.ctx()).unwrap();
            assert_eq!(fs::read_to_string(out.join(" lead")).unwrap(), "6");
            assert!(copy_out(&v, &at.join("b"), Conflict::Rename, &self.ctx()).is_err());
            assert!(self.ctx.2.lock().unwrap().is_empty(), "отменять нечего");
            drop(retain(|p| p != at));
            assert!(!holds(at) && !f.exists());
        }
    }

    #[test]
    fn browses_and_copies_every_kind() {
        let b = Kit::new();
        if b.bin.is_none() {
            eprintln!("пропущено: 7z не установлен");
            return;
        }
        for n in ["a.7z", "a.zip", "a.tar"] {
            let p = b.pack(n, &[]).unwrap();
            b.check(&p, b.bin.clone());
        }
        // без 7-Zip обычные zip и tar тоже открываются
        b.check(&b.dir.path().join("a.zip"), None);
        b.check(&b.dir.path().join("a.tar"), None);
        for n in ["a.tar.gz", "a.tar.xz"] {
            let p = b.dir.path().join(n);
            let kind = if n.ends_with("gz") { "-tgzip" } else { "-txz" };
            assert!(Command::new(b.bin.as_ref().unwrap()).args(["a", "-bso0", kind]).arg(&p).arg(b.dir.path().join("a.tar")).status().unwrap().success());
            b.check(&p, b.bin.clone());
        }
        assert!(mount(&b.dir.path().join("a.7z"), None, None, &b.ctx.0).is_err());
    }

    #[test]
    fn nested_changed_and_locked() {
        let b = Kit::new();
        let Some(inner) = b.pack("in.zip", &[]) else { return };
        fs::rename(inner, b.dir.path().join("src").join("in.zip")).unwrap();
        let p = b.pack("out.7z", &[]).unwrap();
        mount(&p, b.bin.clone(), None, &b.ctx.0).unwrap();
        let deep = p.join("in.zip");
        assert!(is_inside(&deep) && !stat(&deep).unwrap().is_dir);
        mount(&deep, b.bin.clone(), None, &b.ctx.0).unwrap();
        assert!(b.names(&deep.join("b")).contains(&"-dash".to_string()));
        assert_eq!(fs::read_to_string(fetch(&deep.join("b").join("-dash"), &b.ctx.0).unwrap()).unwrap(), "4");
        assert_eq!(outer(&deep.join("b")), Some(p.clone()));

        // архив заменили, пока он открыт
        fs::write(b.dir.path().join("src").join("новый"), "x").unwrap();
        fs::remove_file(&p).unwrap();
        b.pack("out.7z", &[]);
        assert!(b.names(&p).contains(&"новый".to_string()));
        fs::remove_file(&p).unwrap();
        assert!(read_dir(&p, &b.ctx.0).unwrap().is_err() && !holds(&p));

        let hidden = b.pack("h.7z", &["-psecret", "-mhe=on"]).unwrap();
        let e = |pw: Option<&str>| mount(&hidden, b.bin.clone(), pw.map(String::from), &b.ctx.0).unwrap_err();
        assert!(e(None).is::<NeedPassword>() && e(Some("нет")).is::<NeedPassword>());
        assert!(!mount(&hidden, b.bin.clone(), Some("secret".into()), &b.ctx.0).unwrap());
        assert_eq!(fs::read_to_string(fetch(&hidden.join("b").join("-dash"), &b.ctx.0).unwrap()).unwrap(), "4");
        let locked = b.pack("p.zip", &["-psecret"]).unwrap();
        assert!(mount(&locked, b.bin.clone(), None, &b.ctx.0).unwrap());
        assert!(fetch(&locked.join(" lead"), &b.ctx.0).is_err());
        let wrong = mount(&locked, b.bin.clone(), Some("нет".into()), &b.ctx.0).unwrap_err();
        assert!(wrong.is::<NeedPassword>());
        assert!(!mount(&locked, b.bin.clone(), Some("secret".into()), &b.ctx.0).unwrap());
        assert!(fetch(&locked.join(" lead"), &b.ctx.0).is_ok());
        drop(retain(|x| !x.starts_with(b.dir.path())));
    }

    #[cfg(unix)]
    #[test]
    fn links_do_not_lead_outside() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("l.tar");
        let mut t = tar::Builder::new(File::create(&p).unwrap());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        t.append_link(&mut h, "secret", "/etc/passwd").unwrap();
        t.append_link(&mut h, "dir", "/tmp").unwrap();
        t.finish().unwrap();
        drop(t);
        let c = CancellationToken::new();
        mount(&p, None, None, &c).unwrap();
        assert!(fetch(&p.join("secret"), &c).is_err());
        drop(retain(|x| x != p));
    }
}
