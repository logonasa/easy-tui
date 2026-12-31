//! Проверка накопителя: настоящая скорость и честный ли объём.
//!
//! Свободное место заполняется файлами, содержимое которых зависит от номера блока и случайного зерна,
//! а потом всё читается обратно. Поддельная флешка пишет по кругу, и часть блоков оказывается не своими.
use crate::fsops::Ctx;
use crate::{tr, trf};
use anyhow::{bail, Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CELLS: usize = 40;
const BLOCK: usize = 1 << 20;
/// Блоков в файле: на FAT32 файл не бывает больше 4 ГБ.
const PER_FILE: u64 = 1024;
const DIR: &str = ".easy-tui-test";
/// Столько места остаётся: система пишет на диск и своё.
const SPARE: u64 = 32 << 20;
const QUICK: u64 = 1 << 30;
const QUICK_TIME: Duration = Duration::from_secs(25);
/// Мёртвый участок читается мучительно долго, весь проходить незачем.
const DEAD: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cell {
    #[default]
    Empty,
    Written,
    Good,
    Bad,
}

#[derive(Default, Clone)]
pub struct Test {
    pub full: bool,
    pub reading: bool,
    /// Замеры, байт в секунду.
    pub write: Vec<u64>,
    pub read: Vec<u64>,
    /// Средняя скорость.
    pub write_mean: u64,
    pub read_mean: u64,
    pub cells: Vec<Cell>,
    /// Проверено блоков, байты.
    pub good: u64,
    pub bad: u64,
}

/// Выровнен, как требует чтение мимо кэша Windows.
#[repr(align(4096))]
struct Buf([u8; BLOCK]);

fn buf() -> Box<Buf> {
    // SAFETY: любые байты, в том числе нули, — правильное содержимое массива
    unsafe { Box::<Buf>::new_zeroed().assume_init() }
}

/// Содержимое блока: свой поток splitmix64 для каждого номера.
fn fill(b: &mut Buf, seed: u64, index: u64) {
    let mut x = seed ^ index.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for c in b.0.as_chunks_mut::<8>().0 {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        *c = (z ^ (z >> 31)).to_le_bytes();
    }
}

#[cfg(unix)]
pub fn free(dir: &Path) -> Option<u64> {
    match crate::places::measure(dir)? {
        crate::places::Space::Known { free, .. } => Some(free),
        _ => None,
    }
}
#[cfg(windows)]
pub fn free(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut n = 0;
    // SAFETY: путь завершён нулём, лишние ответы не запрошены
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut n, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(n)
}

/// Читать нужно с самого накопителя, а не из памяти компьютера.
fn open_uncached(p: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut o, windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING);
    let f = o.open(p)?;
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    // SAFETY: дескриптор открыт, вызов только советует системе
    unsafe {
        libc::posix_fadvise(std::os::fd::AsRawFd::as_raw_fd(&f), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: дескриптор открыт
    unsafe {
        libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&f), libc::F_NOCACHE, 1);
    }
    Ok(f)
}

/// Убирает за собой, чем бы проверка ни кончилась.
struct Files(PathBuf);
impl Files {
    fn at(&self, n: u64) -> PathBuf {
        self.0.join(format!("{n:05}.bin"))
    }
    fn clear(&self) {
        for e in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let ours = e.file_name().to_str().and_then(|n| n.strip_suffix(".bin")).is_some_and(|n| n.len() == 5 && n.bytes().all(|b| b.is_ascii_digit()));
            if ours {
                let _ = fs::remove_file(e.path());
            }
        }
        let _ = fs::remove_dir(&self.0);
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        self.clear();
    }
}

fn cell(i: u64, blocks: u64) -> usize {
    ((i * CELLS as u64 / blocks.max(1)) as usize).min(CELLS - 1)
}

/// Замер скорости по кускам, время пауз не в счёт.
struct Meter<'a, 'b> {
    ctx: &'a Ctx<'b>,
    since: Instant,
    rested: Duration,
    total: Duration,
    bytes: u64,
}
impl Meter<'_, '_> {
    fn new<'a, 'b>(ctx: &'a Ctx<'b>) -> Meter<'a, 'b> {
        Meter { ctx, since: Instant::now(), rested: ctx.progress.flow.rested(), total: Duration::ZERO, bytes: 0 }
    }
    /// Скорость куска и средняя.
    fn lap(&mut self, n: u64) -> (u64, u64, Duration) {
        let rested = self.ctx.progress.flow.rested();
        let t = self.since.elapsed().saturating_sub(rested - self.rested).max(Duration::from_micros(1));
        (self.since, self.rested) = (Instant::now(), rested);
        self.total += t;
        self.bytes += n;
        ((n as f64 / t.as_secs_f64()) as u64, (self.bytes as f64 / self.total.as_secs_f64()) as u64, t)
    }
}

/// `dir` — корень накопителя. Полная проверка занимает всё свободное место.
pub fn run(dir: &Path, full: bool, ctx: &Ctx, out: &Mutex<Test>) -> Result<()> {
    *out.lock().unwrap() = Test { full, cells: vec![Cell::Empty; CELLS], ..Default::default() };
    ctx.progress.bytes.store(true, Relaxed);
    let files = Files(dir.join(DIR));
    files.clear(); // остатки проверки, прерванной сбоем
    let space = free(dir).context(tr!("не узнать свободное место", "cannot tell the free space"))?.saturating_sub(SPARE);
    let plan = if full { space } else { space.min(QUICK) } / BLOCK as u64;
    if plan < 16 {
        bail!("{}", tr!("на диске нет места для проверки", "there is no room on the drive for the test"));
    }
    fs::create_dir(&files.0).with_context(|| files.0.display().to_string())?;
    ctx.progress.total.store(plan * 2 * BLOCK as u64, Relaxed);
    let mut seed = [0u8; 8];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("{e}"))?;
    let seed = u64::from_le_bytes(seed);

    let written = write(&files, plan, full, seed, ctx, out)?;
    ctx.progress.total.store(written * 2 * BLOCK as u64, Relaxed);
    read(&files, written, seed, ctx, out)?;
    let t = out.lock().unwrap().clone();
    if t.bad == 0 {
        return Ok(());
    }
    if full && t.good < written * BLOCK as u64 * 9 / 10 {
        let gb = |n: u64| format!("{:.1}", n as f64 / (1u64 << 30) as f64);
        bail!("{}", trf!("похоже на подделку: из {} ГБ исправны только {}", "looks like a fake: only {1} of {0} GB work", gb(t.good + t.bad), gb(t.good)));
    }
    bail!("{}", trf!("накопитель портит данные: повреждено {} МБ", "the drive corrupts data: {} MB damaged", t.bad >> 20))
}

fn write(files: &Files, plan: u64, full: bool, seed: u64, ctx: &Ctx, out: &Mutex<Test>) -> Result<u64> {
    let (mut b, mut m) = (buf(), Meter::new(ctx));
    let (mut i, mut step, mut loose) = (0, 8u64, 0u64);
    let mut f: Option<File> = None;
    let fail = |e: std::io::Error, i: u64| anyhow::anyhow!("{}", trf!("запись оборвалась на {:.1} ГБ: {e}", "writing stopped at {:.1} GB: {e}", i as f64 / 1024.0));
    loop {
        ctx.check()?;
        let end = i == plan || !full && m.total > QUICK_TIME;
        if loose >= step || loose > 0 && (end || i % PER_FILE == 0) {
            // пока система не записала, это скорость памяти, а не накопителя
            let done = match f.as_ref().map(File::sync_data) {
                Some(Err(e)) if !crate::resume::full(&e) => return Err(fail(e, i)),
                _ => loose,
            };
            let (now, mean, t) = m.lap(done * BLOCK as u64);
            let mut o = out.lock().unwrap();
            o.write.push(now);
            o.write_mean = mean;
            for k in i - done..i {
                o.cells[cell(k, plan)] = Cell::Written;
            }
            drop(o);
            ctx.progress.done.fetch_add(done * BLOCK as u64, Relaxed);
            loose = 0;
            step = match t {
                t if t < Duration::from_millis(200) => (step * 2).min(256),
                t if t > Duration::from_millis(900) => (step / 2).max(4),
                _ => step,
            };
        }
        if end {
            break;
        }
        if i % PER_FILE == 0 {
            f = Some(OpenOptions::new().write(true).create_new(true).open(files.at(i / PER_FILE)).map_err(|e| fail(e, i))?);
        }
        fill(&mut b, seed, i);
        let to = f.as_mut().context("file")?;
        match to.write_all(&b.0) {
            Ok(()) => {}
            // места оказалось чуть меньше обещанного: проверим то, что поместилось
            Err(e) if crate::resume::full(&e) && i >= 16 => {
                let _ = to.set_len(i % PER_FILE * BLOCK as u64);
                if loose > 0 {
                    let _ = to.sync_data();
                    ctx.progress.done.fetch_add(loose * BLOCK as u64, Relaxed);
                }
                break;
            }
            Err(e) => return Err(fail(e, i)),
        }
        i += 1;
        loose += 1;
    }
    // клетки считались от плана, а записано могло быть меньше
    let mut o = out.lock().unwrap();
    o.cells = vec![Cell::Written; CELLS];
    o.reading = true;
    Ok(i)
}

fn read(files: &Files, blocks: u64, seed: u64, ctx: &Ctx, out: &Mutex<Test>) -> Result<()> {
    let (mut b, mut want, mut m) = (buf(), buf(), Meter::new(ctx));
    let mut f: Option<File> = None;
    let (mut dead, mut loose, mut lap) = (0, 0, Instant::now());
    for i in 0..blocks {
        ctx.check()?;
        if i % PER_FILE == 0 {
            f = open_uncached(&files.at(i / PER_FILE)).ok();
        }
        // диск, который перестал отвечать, дальше не мучаем
        let got = dead < DEAD && f.as_mut().is_some_and(|f| {
            let ok = f.read_exact(&mut b.0).is_ok();
            if !ok {
                let _ = f.seek(SeekFrom::Start((i % PER_FILE + 1) * BLOCK as u64));
            }
            ok
        });
        dead = if got { 0 } else { dead + 1 };
        fill(&mut want, seed, i);
        let good = got && b.0 == want.0;
        loose += BLOCK as u64;
        let now = (lap.elapsed() > Duration::from_millis(250) || i + 1 == blocks).then(|| m.lap(std::mem::take(&mut loose)));
        let mut o = out.lock().unwrap();
        *(if good { &mut o.good } else { &mut o.bad }) += BLOCK as u64;
        let c = &mut o.cells[cell(i, blocks)];
        *c = if good && *c != Cell::Bad { Cell::Good } else { Cell::Bad };
        if let Some((now, mean, _)) = now {
            o.read.push(now);
            o.read_mean = mean;
            lap = Instant::now();
        }
        drop(o);
        ctx.progress.done.fetch_add(BLOCK as u64, Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::Progress;
    use crate::CancellationToken;

    #[test]
    fn blocks_differ_and_repeat() {
        let (mut a, mut b) = (buf(), buf());
        fill(&mut a, 7, 1);
        fill(&mut b, 7, 1);
        assert!(a.0 == b.0);
        fill(&mut b, 7, 2);
        assert!(a.0 != b.0);
        assert_eq!((cell(0, 100), cell(99, 100), cell(5, 3)), (0, 39, 39));
    }

    #[test]
    fn sees_foreign_blocks_and_cleans_up() {
        let d = tempfile::tempdir().unwrap();
        let (cancel, progress, undo) = (CancellationToken::new(), Progress::default(), Default::default());
        let ctx = Ctx { cancel: &cancel, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None };
        let out = Mutex::new(Test { cells: vec![Cell::Empty; CELLS], ..Default::default() });
        let files = Files(d.path().join(DIR));
        fs::create_dir(&files.0).unwrap();
        fs::write(d.path().join("моё.txt"), "x").unwrap();
        assert_eq!(write(&files, 40, true, 5, &ctx, &out).unwrap(), 40);
        // «флешка» на 30 блоков: последние десять легли поверх первых
        let p = files.at(0);
        let mut v = fs::read(&p).unwrap();
        v.copy_within(30 * BLOCK.., 0);
        fs::write(&p, &v).unwrap();
        read(&files, 40, 5, &ctx, &out).unwrap();
        let t = out.lock().unwrap().clone();
        assert_eq!((t.good >> 20, t.bad >> 20), (30, 10));
        assert!(t.cells[..10].iter().all(|c| *c == Cell::Bad) && t.cells[10..].iter().all(|c| *c == Cell::Good));
        assert!(t.write_mean > 0 && t.read_mean > 0 && progress.done.load(Relaxed) == 80 << 20);
        drop(files);
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "чужое не тронуто, своё убрано");
    }
}
