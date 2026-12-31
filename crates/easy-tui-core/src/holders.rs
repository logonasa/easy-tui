//! Какие программы держат файл, папку или диск.
use crate::tr;
#[cfg(any(unix, test))]
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
    /// Один из файлов, открытых программой.
    pub file: Option<PathBuf>,
    /// Сам easy-tui, терминал, где он запущен, или система: закрывать нельзя.
    pub fixed: bool,
}

/// Коротко для сообщения: первые три имени без повторов.
pub fn names(v: &[Holder]) -> String {
    let mut n: Vec<&str> = Vec::new();
    for h in v {
        if !n.contains(&h.name.as_str()) {
            n.push(&h.name);
        }
    }
    n.truncate(3);
    n.join(", ")
}

/// Чужие процессы без прав администратора видны не все.
pub fn find(paths: &[PathBuf]) -> Vec<Holder> {
    // система называет файлы настоящими путями, а не через ссылки
    let real: Vec<PathBuf> = paths.iter().map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())).collect();
    finish(sys::find(&real))
}

/// Кто не даёт извлечь диск.
pub fn on_drive(mounts: &[PathBuf]) -> Vec<Holder> {
    #[cfg(windows)]
    {
        let _ = mounts;
        finish(sys::vetoed())
    }
    #[cfg(not(windows))]
    find(mounts)
}

fn finish(mut v: Vec<Holder>) -> Vec<Holder> {
    v.sort_by_key(|h| (h.pid, h.file.is_none()));
    v.dedup_by_key(|h| h.pid);
    let own = family();
    for h in &mut v {
        h.fixed |= h.pid <= 4 || own.contains(&h.pid);
    }
    v.sort_by_key(|h| (h.fixed, h.name.to_lowercase()));
    v
}

/// Просит программу закрыться; `force` — завершает без спроса. `Ok(false)` — она ещё работает.
pub fn close(h: &Holder, force: bool) -> Result<bool, String> {
    // номер мог достаться другой программе, пока человек думал
    if h.fixed || sys::name(h.pid).is_some_and(|n| n != h.name) {
        return Err(tr!("эту программу закрыть нельзя", "this program cannot be closed").into());
    }
    sys::kill(h.pid, force).map_err(|e| format!("{}: {e}", h.name))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if !sys::alive(h.pid) {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(false)
}

/// Свой процесс и все, кто его запустил.
fn family() -> Vec<u32> {
    let mut v = vec![std::process::id()];
    while let Some(p) = v.last().and_then(|p| sys::parent(*p)).filter(|p| *p > 1 && !v.contains(p)) {
        v.push(p);
    }
    v
}

#[cfg(any(unix, test))]
fn within(p: &Path, any: &[PathBuf]) -> bool {
    any.iter().any(|m| p.starts_with(m))
}

/// `lsof` пишет всё, кроме латиницы, как `\xd0\xbf`.
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn unescape(s: &[u8]) -> Vec<u8> {
    let (mut v, mut i) = (Vec::with_capacity(s.len()), 0);
    while i < s.len() {
        let hex = s.get(i..i + 4).filter(|x| x.starts_with(b"\\x")).and_then(|x| u8::from_str_radix(std::str::from_utf8(&x[2..]).ok()?, 16).ok());
        match hex {
            Some(b) => {
                v.push(b);
                i += 4;
            }
            None if s[i..].starts_with(b"\\\\") => {
                v.push(b'\\');
                i += 2;
            }
            None => {
                v.push(s[i]);
                i += 1;
            }
        }
    }
    v
}

/// Разбор `lsof -F pcn`.
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn from_lsof(out: &[u8], paths: &[PathBuf]) -> Vec<Holder> {
    let (mut v, mut pid, mut name) = (Vec::new(), 0, String::new());
    for l in out.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let rest = unescape(&l[1..]);
        match l[0] {
            b'p' => pid = String::from_utf8_lossy(&rest).parse().unwrap_or(0),
            b'c' => name = String::from_utf8_lossy(&rest).into_owned(),
            b'n' => {
                let p = PathBuf::from(String::from_utf8_lossy(&rest).into_owned());
                if within(&p, paths) {
                    v.push(Holder { pid, name: name.clone(), file: Some(p), fixed: false });
                }
            }
            _ => {}
        }
    }
    v
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "linux")]
    pub fn find(paths: &[PathBuf]) -> Vec<Holder> {
        let mut v = Vec::new();
        for p in std::fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.path()) {
            let Some(pid) = p.file_name().and_then(|n| n.to_str()?.parse().ok()) else { continue };
            let files = p.join("fd").read_dir().into_iter().flatten().flatten().map(|f| f.path());
            let mut open = files.chain([p.join("cwd"), p.join("exe"), p.join("root")]).filter_map(|l| std::fs::read_link(l).ok());
            if let Some(f) = open.find(|f| within(f, paths)) {
                v.push(Holder { pid, name: name(pid).unwrap_or_default(), file: Some(f), fixed: false });
            }
        }
        v
    }

    #[cfg(not(target_os = "linux"))]
    pub fn find(paths: &[PathBuf]) -> Vec<Holder> {
        let bin = ["/usr/sbin/lsof", "/usr/local/sbin/lsof"].into_iter().find(|p| Path::new(p).exists()).unwrap_or("lsof");
        // код выхода ненулевой и тогда, когда часть процессов не видна
        let o = Command::new(bin).args(["-n", "-P", "-w", "+c", "0", "-F", "pcn"]).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output();
        o.map(|o| from_lsof(&o.stdout, paths)).unwrap_or_default()
    }

    /// Имя, как в списке; `None` — узнать нельзя.
    pub fn name(pid: u32) -> Option<String> {
        let s = if cfg!(target_os = "linux") {
            std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?
        } else {
            return None; // lsof и ps называют программы по-разному
        };
        Some(s.trim().into())
    }

    pub fn parent(pid: u32) -> Option<u32> {
        let o = Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        String::from_utf8_lossy(&o.stdout).trim().parse().ok()
    }

    pub fn kill(pid: u32, force: bool) -> Result<(), String> {
        let n = i32::try_from(pid).ok().filter(|n| *n > 1).ok_or("pid")?;
        // SAFETY: номер положительный, сигнал получит один процесс
        if unsafe { libc::kill(n, if force { libc::SIGKILL } else { libc::SIGTERM }) } == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::ESRCH) => Ok(()),
            Some(libc::EPERM) => Err(tr!("нет прав: программу запустил другой пользователь или система", "no permission: it belongs to another user or the system").into()),
            _ => Err(e.to_string()),
        }
    }

    pub fn alive(pid: u32) -> bool {
        // завершённый, но не убранный родителем процесс файлов уже не держит
        #[cfg(target_os = "linux")]
        if std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z'))) {
            return false;
        }
        crate::archive::alive(pid)
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::RestartManager::*;

    const NO_WINDOW: u32 = 0x0800_0000;

    fn output(prog: &str, args: &[&str]) -> Option<(bool, String)> {
        let o = Command::new(prog).args(args).stdin(Stdio::null()).creation_flags(NO_WINDOW).output().ok()?;
        Some((o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()))
    }

    /// Диспетчер перезапуска знает только о файлах, поэтому из папок берутся файлы внутри.
    pub fn find(paths: &[PathBuf]) -> Vec<Holder> {
        let mut files = Vec::new();
        let mut dirs: Vec<PathBuf> = paths.to_vec();
        while let Some(p) = dirs.pop().filter(|_| files.len() < 2000) {
            if p.is_dir() {
                dirs.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
            } else {
                files.push(p);
            }
        }
        // система не принимает расширенный вид путей
        let wide = |p: &PathBuf| -> Vec<u16> {
            let v: Vec<u16> = p.as_os_str().encode_wide().collect();
            let pre: Vec<u16> = r"\\?\".encode_utf16().collect();
            v.strip_prefix(pre.as_slice()).unwrap_or(&v).iter().copied().chain([0]).collect()
        };
        let names: Vec<Vec<u16>> = files.iter().map(wide).collect();
        let ptrs: Vec<*const u16> = names.iter().map(|n| n.as_ptr()).collect();
        if ptrs.is_empty() {
            return vec![];
        }
        // SAFETY: строки завершены нулём и живут до конца сеанса, размеры буферов переданы
        unsafe {
            let (mut session, mut key) = (0, [0u16; CCH_RM_SESSION_KEY as usize + 1]);
            if RmStartSession(&mut session, 0, key.as_mut_ptr()) != 0 {
                return vec![];
            }
            let mut v = Vec::new();
            if RmRegisterResources(session, ptrs.len() as u32, ptrs.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null()) == 0 {
                let mut info: Vec<RM_PROCESS_INFO> = vec![std::mem::zeroed(); 64];
                let (mut need, mut n, mut why) = (0, info.len() as u32, 0);
                if RmGetList(session, &mut need, &mut n, info.as_mut_ptr(), &mut why) == 0 {
                    for i in &info[..n as usize] {
                        let end = i.strAppName.iter().position(|c| *c == 0).unwrap_or(0);
                        let system = i.ApplicationType == RmCritical || i.ApplicationType == RmService;
                        let file = if files.len() == 1 { files.first().cloned() } else { None };
                        v.push(Holder { pid: i.Process.dwProcessId, name: String::from_utf16_lossy(&i.strAppName[..end]), file, fixed: system });
                    }
                }
            }
            RmEndSession(session);
            v
        }
    }

    /// Кто только что не дал извлечь устройство: Windows пишет это в свой журнал.
    pub fn vetoed() -> Vec<Holder> {
        let q = "/q:*[System[Provider[@Name='Microsoft-Windows-Kernel-PnP'] and (EventID=225) and TimeCreated[timediff(@SystemTime) <= 15000]]]";
        output("wevtutil.exe", &["qe", "System", q, "/c:20", "/rd:true", "/f:xml"]).map(|(_, s)| from_events(&s)).unwrap_or_default()
    }

    pub fn name(_: u32) -> Option<String> {
        None
    }

    pub fn parent(_: u32) -> Option<u32> {
        None
    }

    pub fn kill(pid: u32, force: bool) -> Result<(), String> {
        let id = pid.to_string();
        let args: &[&str] = if force { &["/F", "/PID", &id] } else { &["/PID", &id] };
        match output("taskkill.exe", args) {
            Some((true, _)) => Ok(()),
            // без окна программа просьбу не услышит: предложим завершить
            _ if !force => Ok(()),
            _ => Err(tr!("нет прав: программу запустил другой пользователь или система", "no permission: it belongs to another user or the system").into()),
        }
    }

    pub fn alive(pid: u32) -> bool {
        output("tasklist.exe", &["/NH", "/FO", "CSV", "/FI", &format!("PID eq {pid}")]).is_some_and(|(_, s)| s.contains(&format!("\"{pid}\"")))
    }
}

/// События «программа с номером N не дала извлечь устройство».
#[cfg(any(windows, test))]
fn from_events(s: &str) -> Vec<Holder> {
    s.split("</Event>").filter_map(|e| {
        let data: Vec<&str> = e.split("<Data").skip(1).filter_map(|d| Some(d.split_once('>')?.1.split_once("</Data")?.0)).collect();
        let pid = data.first()?.trim().parse().ok()?;
        let path = data.iter().find(|d| d.contains('\\'))?;
        let name = path.rsplit('\\').next().unwrap_or(path).to_string();
        Some(Holder { pid, name, file: None, fixed: pid <= 4 })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lsof() {
        let out = b"p512\ncVLC media\nfcwd\nn/\nf8\nn/Volumes/X/\\xd1\\x84.mkv\np9\ncbash\nfcwd\nn/Volumes/X2\n";
        let v = from_lsof(out, &["/Volumes/X".into()]);
        assert_eq!(v, [Holder { pid: 512, name: "VLC media".into(), file: Some("/Volumes/X/ф.mkv".into()), fixed: false }]);
    }

    #[test]
    fn reads_windows_events() {
        let s = r"<Event><System><EventID>225</EventID></System><EventData><Data Name='ProcessId'>4312</Data><Data Name='ProcessNameLength'>10</Data><Data Name='ProcessName'>\Device\HarddiskVolume3\Program Files\VLC\vlc.exe</Data><Data Name='DeviceInstance'>USB\VID</Data></EventData></Event>";
        let v = from_events(s);
        assert_eq!((v.len(), v[0].pid, v[0].name.as_str()), (1, 4312, "vlc.exe"));
        assert!(from_events("").is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_and_closes_a_program() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("фильм.mkv");
        std::fs::write(&f, "x").unwrap();
        let mut c = std::process::Command::new("sleep").arg("60").stdin(std::fs::File::open(&f).unwrap()).spawn().unwrap();
        let _mine = std::fs::File::open(&f).unwrap();
        let v = find(&[d.path().into()]);
        let h = v.iter().find(|h| h.pid == c.id()).unwrap().clone();
        assert_eq!((h.name.as_str(), h.file.as_deref(), h.fixed), ("sleep", Some(std::fs::canonicalize(&f).unwrap().as_path()), false));
        // себя закрыть не предлагаем
        let me = v.iter().find(|h| h.pid == std::process::id()).unwrap();
        assert!(me.fixed && close(me, true).is_err());
        assert!(close(&Holder { name: "другая".into(), ..h.clone() }, true).is_err());
        assert_eq!(close(&h, false), Ok(true));
        c.wait().unwrap();
        assert!(find(&[f]).iter().all(|h| h.fixed));
    }
}
