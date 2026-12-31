//! Журнал незаконченных копирований: после обрыва связи, выдернутой флешки или закрытия программы
//! копирование продолжается с того же места.
//!
//! Операция ведёт два файла: `<номер>.json` — что копируется, `<номер>.log` — что уже сделано.
//! Пока операция принадлежит живому окну, журнал заперт, и другое окно её не подхватит.
use crate::clash::{Choice, Plan};
use crate::fsops::{Conflict, Progress};
use crate::{state, storage, tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Файлы от этого размера докачиваются с середины, а меньшие копируются заново.
pub const BIG: u64 = 8 << 20;
/// Столько времени система может держать записанное в памяти: эти файлы после сбоя сверяются.
const FRESH: Duration = Duration::from_secs(180);
const FRESH_MAX: usize = 100_000;
/// Разросшийся журнал сворачивается.
const LOG_MAX: u64 = 32 << 20;

/// Копирование прервалось не по воле человека и его можно продолжить.
#[derive(Debug)]
pub struct Halt(pub String);
impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Halt {}

#[derive(Clone, Serialize, Deserialize)]
pub struct Head {
    pub items: Vec<PathBuf>,
    pub dest: PathBuf,
    pub cut: bool,
    pub fresh_names: bool,
    pub plan: Option<Vec<(PathBuf, Choice)>>,
    started: SystemTime,
    /// Точка монтирования назначения: без флешки на её месте остаётся пустая папка.
    mount: Option<PathBuf>,
}

/// Недописанный большой файл.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    from: PathBuf,
    to: PathBuf,
    pub tmp: PathBuf,
    size: u64,
    mtime: Option<SystemTime>,
    /// Столько байт точно на диске.
    pub at: u64,
}

#[derive(Serialize, Deserialize)]
enum Event {
    /// Имя назначения, выбранное для этого файла.
    Made(PathBuf, PathBuf),
    File(PathBuf),
    Part(Part),
    Done(u64, u64),
    /// Имя, которое нельзя записать: после сбоя сверять всё.
    Odd,
}

#[derive(Serialize, Deserialize)]
struct Main {
    head: Head,
    made: Vec<(PathBuf, PathBuf)>,
    recent: Vec<PathBuf>,
    part: Option<Part>,
    was: (u64, u64),
    odd: bool,
}

pub struct Trail {
    pub head: Head,
    pub plan: Option<Plan>,
    /// Продолжение начатого раньше.
    pub resumed: bool,
    /// Сделано и всего на момент обрыва.
    pub was: (u64, u64),
    id: String,
    main: PathBuf,
    log: Mutex<File>,
    size: AtomicU64,
    made: Mutex<HashMap<PathBuf, PathBuf>>,
    recent: Mutex<VecDeque<(Instant, PathBuf)>>,
    /// Файлы, которые могли не дойти до диска целиком.
    suspects: HashSet<PathBuf>,
    all: bool,
    odd: bool,
    /// Устройство, на которое копируем. У прерванного неизвестно: диск могли подключить заново.
    dev: OnceLock<u64>,
    part: Mutex<Option<Part>>,
    ticked: Mutex<Option<Instant>>,
}

pub fn default_dir() -> Option<PathBuf> {
    state::file("copies")
}

/// Верхняя папка того же устройства.
fn mount_of(p: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let p = fs::canonicalize(p).ok()?;
        let dev = |p: &Path| p.metadata().ok().map(|m| m.dev());
        let own = dev(&p)?;
        p.ancestors().take_while(|a| dev(a) == Some(own)).last().map(Path::to_path_buf)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

fn device(p: &Path) -> Option<u64> {
    #[cfg(unix)]
    return p.metadata().ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m));
    #[cfg(not(unix))]
    p.metadata().ok().map(|_| 0)
}

fn open_log(p: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(p)?;
    f.try_lock().map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
    Ok(f)
}

fn near(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= Duration::from_secs(2))
}

/// Что лежит на месте файла, который продолжаем копировать.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Found {
    /// Уже скопирован.
    Same,
    /// Наша копия, но сбой её испортил.
    Torn,
    /// Чужой файл.
    Other,
}

impl Trail {
    pub fn create(dir: &Path, items: &[PathBuf], dest: &Path, cut: bool, policy: Conflict, plan: Option<&Plan>) -> Option<Trail> {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
        let id = format!("{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Relaxed));
        fs::create_dir_all(dir).ok()?;
        let head = Head {
            items: items.to_vec(),
            dest: dest.into(),
            cut,
            fresh_names: policy == Conflict::Rename,
            plan: plan.map(|p| p.iter().map(|(k, v)| (k.clone(), *v)).collect()),
            started: SystemTime::now(),
            mount: mount_of(dest),
        };
        let main = dir.join(format!("{id}.json"));
        let log = open_log(&main.with_extension("log")).ok()?;
        let t = Trail {
            head,
            plan: plan.cloned(),
            resumed: false,
            was: (0, 0),
            id,
            main,
            log: Mutex::new(log),
            size: AtomicU64::new(0),
            made: Default::default(),
            recent: Default::default(),
            suspects: HashSet::new(),
            all: false,
            odd: false,
            dev: device(dest).map(OnceLock::from).unwrap_or_default(),
            part: Mutex::new(None),
            ticked: Mutex::new(None),
        };
        if t.write_main().is_err() {
            let _ = fs::remove_file(t.main.with_extension("log"));
            return None; // например, имя не в UTF-8: такое копирование не продолжить
        }
        Some(t)
    }

    /// `None` — операция идёт в другом окне или журнал не прочитать.
    pub fn open(main: &Path) -> Option<Trail> {
        let mut log = open_log(&main.with_extension("log")).ok()?;
        let m: Main = serde_json::from_slice(&fs::read(main).ok()?).ok()?;
        let mut text = Vec::new();
        log.read_to_end(&mut text).ok()?;
        let seen = [main.metadata(), log.metadata()].into_iter().flatten().filter_map(|m| m.modified().ok()).max()?;
        let (mut made, mut suspects, mut part, mut was, mut odd) = (HashMap::from_iter(m.made), HashSet::from_iter(m.recent), m.part, m.was, m.odd);
        // последняя строка может быть оборвана
        for e in text.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Event>(l).ok()) {
            match e {
                Event::Made(a, b) => {
                    made.insert(a, b);
                }
                Event::File(p) => {
                    part = part.filter(|x: &Part| x.to != p);
                    suspects.insert(p);
                }
                Event::Part(p) => part = Some(p),
                Event::Done(a, b) => was = (a, b),
                Event::Odd => odd = true,
            }
        }
        // компьютер выключился посреди копирования: журнал и сам мог записаться не весь
        let booted = SystemTime::UNIX_EPOCH + Duration::from_secs(sysinfo::System::boot_time().unwrap_or(0));
        let all = (odd || booted > seen) && !storage::is_remote(&m.head.dest);
        Some(Trail {
            plan: m.head.plan.as_ref().map(|v| v.iter().cloned().collect()),
            head: m.head,
            resumed: true,
            was,
            id: main.file_stem()?.to_str()?.into(),
            main: main.into(),
            size: AtomicU64::new(text.len() as u64),
            log: Mutex::new(log),
            made: Mutex::new(made),
            recent: Mutex::new(suspects.iter().map(|p| (Instant::now(), p.clone())).collect()),
            suspects,
            all,
            odd,
            dev: OnceLock::new(),
            part: Mutex::new(part),
            ticked: Mutex::new(None),
        })
    }

    /// Всё, что осталось от прошлых запусков и не занято другими окнами.
    pub fn scan(dir: &Path) -> Vec<Trail> {
        let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        let mut v: Vec<Trail> = files.filter(|p| p.extension() == Some(OsStr::new("json"))).filter_map(|p| Trail::open(&p)).collect();
        v.sort_by_key(|t| t.head.started);
        v
    }

    /// Читает журнал заново: операция прервалась, но окно осталось.
    pub fn reopen(self) -> Option<Trail> {
        let main = self.main.clone();
        drop(self);
        Trail::open(&main)
    }

    pub fn policy(&self) -> Conflict {
        if self.head.fresh_names { Conflict::Rename } else { Conflict::Overwrite }
    }

    fn write_main(&self) -> io::Result<()> {
        let m = Main {
            head: self.head.clone(),
            made: self.made.lock().unwrap().iter().map(|(a, b)| (a.clone(), b.clone())).collect(),
            recent: self.recent.lock().unwrap().iter().filter(|r| r.1.to_str().is_some()).map(|r| r.1.clone()).collect(),
            part: self.part.lock().unwrap().clone().filter(|p| p.to.to_str().is_some() && p.from.to_str().is_some()),
            was: self.was,
            odd: self.odd,
        };
        state::write(&self.main, &serde_json::to_vec(&m)?)
    }

    fn log(&self, e: &Event) {
        let mut line = serde_json::to_vec(e).unwrap_or_else(|_| serde_json::to_vec(&Event::Odd).unwrap_or_default());
        line.push(b'\n');
        let mut f = self.log.lock().unwrap();
        if f.write_all(&line).is_ok() && self.size.fetch_add(line.len() as u64, Relaxed) > LOG_MAX && self.write_main().is_ok() && f.set_len(0).is_ok() {
            let _ = f.seek(SeekFrom::Start(0));
            self.size.store(0, Relaxed);
        }
    }

    pub fn made(&self, from: &Path) -> Option<PathBuf> {
        self.made.lock().unwrap().get(from).cloned()
    }

    pub fn set_made(&self, from: &Path, to: &Path) {
        if self.made.lock().unwrap().insert(from.into(), to.into()).as_deref() != Some(to) {
            self.log(&Event::Made(from.into(), to.into()));
        }
    }

    pub fn file_done(&self, to: &Path) {
        {
            let mut p = self.part.lock().unwrap();
            p.take_if(|p| p.to == to);
            let mut r = self.recent.lock().unwrap();
            r.push_back((Instant::now(), to.into()));
            while r.len() > FRESH_MAX || r.front().is_some_and(|x| x.0.elapsed() > FRESH) {
                r.pop_front();
            }
        }
        self.log(&Event::File(to.into()));
    }

    pub fn set_part(&self, from: &Path, to: &Path, tmp: &Path, m: &Metadata, at: u64) {
        let p = Part { from: from.into(), to: to.into(), tmp: tmp.into(), size: m.len(), mtime: m.modified().ok(), at };
        *self.part.lock().unwrap() = Some(p.clone());
        self.log(&Event::Part(p));
    }

    /// Недописанная копия этого файла, если сам он с тех пор не менялся.
    pub fn part(&self, from: &Path, to: &Path, m: &Metadata) -> Option<Part> {
        let p = self.part.lock().unwrap().clone()?;
        let ours = p.from == from && p.to == to;
        (ours && p.size == m.len() && p.mtime == m.modified().ok()).then_some(p)
    }

    /// Раз в секунду записывает, сколько сделано.
    pub fn tick(&self, p: &Progress, now: bool) {
        let mut t = self.ticked.lock().unwrap();
        if now || t.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            *t = Some(Instant::now());
            self.log(&Event::Done(p.done.load(Relaxed), p.total.load(Relaxed)));
        }
    }

    /// В облаке недописанный файл не дополнить: он уже мог уйти на сервер.
    pub fn keeps_parts(&self) -> bool {
        !storage::is_remote(&self.head.dest)
    }

    /// Имя временного файла; по нему свои остатки отличаются от чужих.
    pub fn temp_name(&self) -> String {
        static N: AtomicU64 = AtomicU64::new(0);
        format!(".easy-tui-r{}-{}-{}.part", self.id, std::process::id(), N.fetch_add(1, Relaxed))
    }

    /// Убирает в папке назначения временные файлы, брошенные при обрыве.
    pub fn sweep(&self, dir: &Path) {
        let mine = format!(".easy-tui-r{}-", self.id);
        let keep = self.part.lock().unwrap().as_ref().map(|p| p.tmp.clone());
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().to_str().is_some_and(|n| n.starts_with(&mine)) && Some(e.path()) != keep {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    /// `sure` — сравнить содержимое, даже если сомнений нет.
    pub fn compare(&self, src: &Path, dst: &Path, sure: bool, equal: impl Fn() -> anyhow::Result<bool>) -> anyhow::Result<Found> {
        let (Ok(a), Ok(b)) = (fs::symlink_metadata(src), fs::symlink_metadata(dst)) else { return Ok(Found::Other) };
        if a.is_symlink() && b.is_symlink() {
            return Ok(if fs::read_link(src).ok() == fs::read_link(dst).ok() { Found::Same } else { Found::Other });
        }
        if !a.is_file() || !b.is_file() {
            return Ok(Found::Other);
        }
        let listed = self.suspects.contains(dst);
        let ours = match (a.modified(), b.modified()) {
            // часть ФС не хранит время исходного файла: тогда на копии время самого копирования
            (Ok(x), Ok(y)) => near(x, y) || y + Duration::from_secs(2) >= self.head.started,
            _ => listed,
        };
        if a.len() != b.len() || !ours {
            return Ok(if listed || self.all && b.len() == 0 && a.len() > 0 { Found::Torn } else { Found::Other });
        }
        if (sure || listed || self.all) && !equal()? {
            return Ok(Found::Torn);
        }
        Ok(Found::Same)
    }

    /// Диск назначения на месте. Когда его выдернули, запись пошла бы в пустую папку на системном диске.
    pub fn there(&self) -> bool {
        device(&self.head.dest).is_some_and(|d| self.dev.get().is_none_or(|x| *x == d))
    }

    /// На месте ли обе стороны; ошибка объясняет, что подключить.
    pub fn ready(&self) -> Result<(), String> {
        let missing = |p: &Path| {
            let root = storage::root();
            match p.strip_prefix(&root).ok().and_then(|r| r.components().next()) {
                Some(n) => trf!("сначала подключите хранилище «{}»: g s", "connect the storage “{}” first: g s", n.as_os_str().to_string_lossy()),
                None => trf!("нет папки {}: подключите диск и продолжите", "{} is missing: connect the drive and resume", p.display()),
            }
        };
        let d = &self.head.dest;
        if !d.is_dir() || self.head.mount.is_some() && mount_of(d) != self.head.mount {
            return Err(missing(d));
        }
        match self.head.items.iter().filter_map(|p| p.parent()).find(|p| !p.exists()) {
            Some(p) => Err(missing(p)),
            None => {
                if let Some(x) = device(d) {
                    let _ = self.dev.set(x);
                }
                Ok(())
            }
        }
    }

    /// Больше не нужен: вместе с недописанным файлом.
    pub fn discard(self) {
        if let Some(p) = self.part.lock().unwrap().take() {
            let _ = fs::remove_file(p.tmp);
        }
        let _ = fs::remove_file(&self.main);
        let _ = fs::remove_file(self.main.with_extension("log"));
    }
}

/// Открывает недописанный файл на том месте, до которого он точно записан.
pub fn reopen_part(p: &Part, from: &mut File) -> Option<File> {
    let mut to = OpenOptions::new().read(true).write(true).open(&p.tmp).ok()?;
    if to.metadata().ok()?.len() < p.at {
        return None;
    }
    to.set_len(p.at).ok()?;
    // хвост сверяется: диск мог соврать, что всё записал
    let tail = p.at.min(1 << 20);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for (f, v) in [(&mut *from, &mut a), (&mut to, &mut b)] {
        f.seek(SeekFrom::Start(p.at - tail)).ok()?;
        f.take(tail).read_to_end(v).ok()?;
    }
    (a == b && a.len() as u64 == tail).then_some(to)
}

/// Закрепляет на диске саму папку: без этого после сбоя в ней может не оказаться записанного файла.
pub fn sync_dir(p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Err(e) = File::open(p).and_then(|f| f.sync_all()) {
        // сетевые диски этого часто не умеют
        if lost(&e) {
            return Err(e);
        }
    }
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}

/// Ошибка из тех, что бывают, когда диск или сеть пропали.
pub fn lost(e: &io::Error) -> bool {
    #[cfg(unix)]
    let codes = [libc::EIO, libc::ENODEV, libc::ENXIO, libc::ENOTCONN, libc::ETIMEDOUT, libc::ESTALE, libc::EHOSTDOWN, libc::EHOSTUNREACH, libc::ENETDOWN, libc::ENETUNREACH, libc::ECONNRESET, libc::ECONNABORTED, libc::ECONNREFUSED];
    #[cfg(not(unix))]
    let codes = [21, 53, 55, 59, 64, 67, 121, 433, 483, 1006, 1117, 1167, 1231, 1236];
    e.raw_os_error().is_some_and(|c| codes.contains(&c))
}

pub fn full(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded)
}

pub fn why(e: &io::Error) -> String {
    if full(e) {
        tr!("кончилось место: освободите и продолжите", "the disk is full: free some space and resume").into()
    } else {
        trf!("диск или сеть пропали ({e})", "the drive or network is gone ({e})")
    }
}
