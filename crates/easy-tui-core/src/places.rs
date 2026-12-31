//! Боковая панель: стандартные каталоги, закреплённые и диски.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
    /// Файловая система диска или вид хранилища.
    pub kind: String,
    pub space: Space,
    /// Что не так с хранилищем.
    pub problem: Option<String>,
}

/// Место на диске, байт.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Space {
    #[default]
    Unknown,
    /// Хранилище ещё не ответило.
    Wait,
    /// S3 и подобные: общего размера не бывает.
    NoLimit,
    Used(u64),
    Known { used: u64, free: u64, total: u64 },
}

/// Место по данным системы.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // на разных системах поля разного размера
pub fn measure(p: &Path) -> Option<Space> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: путь завершён нулём, структуру заполняет система
    let s = unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut s) == 0).then_some(s)?
    };
    let (unit, all) = (s.f_frsize as u64, s.f_blocks as u64);
    // место, оставленное системой только для root, занятым не считается: так же делает df
    let n = |x: u64| x.saturating_mul(unit);
    (all > 0).then(|| Space::Known { used: n(all.saturating_sub(s.f_bfree as u64)), free: n(s.f_bavail as u64), total: n(all) })
}
#[cfg(not(unix))]
pub fn measure(_: &Path) -> Option<Space> {
    None
}

/// Что записал udev о диске под этим каталогом, например `ID_FS_TYPE`.
#[cfg(target_os = "linux")]
fn udev(mount: &Path, key: &str) -> Option<String> {
    let d = std::os::unix::fs::MetadataExt::dev(&mount.metadata().ok()?);
    let s = std::fs::read_to_string(format!("/run/udev/data/b{}:{}", libc::major(d), libc::minor(d))).ok()?;
    s.lines().find_map(|l| l.strip_prefix("E:")?.strip_prefix(key)?.strip_prefix('=').map(String::from))
}

/// macOS называет все FAT одинаково, а вид хранит отдельно.
#[cfg(target_os = "macos")]
fn fat32(mount: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(mount.as_os_str().as_bytes()) else { return false };
    // SAFETY: путь завершён нулём, структуру заполняет система
    unsafe {
        let mut s: libc::statfs = std::mem::zeroed();
        libc::statfs(c.as_ptr(), &mut s) == 0 && s.f_fssubtype == 2
    }
}

/// Привычное имя файловой системы.
fn fs_name(raw: &str, mount: &Path) -> String {
    let l = raw.to_lowercase();
    let has = |s: &str| l.contains(s);
    #[cfg(target_os = "linux")]
    if l == "fuseblk" {
        // драйвер в пространстве пользователя, обычно ntfs-3g
        return udev(mount, "ID_FS_TYPE").map_or_else(|| "FUSE".into(), |t| fs_name(&t, mount));
    }
    if has("exfat") {
        "exFAT".into()
    } else if has("ntfs") {
        "NTFS".into()
    } else if l == "vfat" || has("msdos") {
        #[cfg(target_os = "linux")]
        if let Some(v) = udev(mount, "ID_FS_VERSION").filter(|v| v.starts_with("FAT")) {
            return v;
        }
        #[cfg(target_os = "macos")]
        if fat32(mount) {
            return "FAT32".into();
        }
        let _ = mount;
        "FAT".into()
    } else if has("smb") || l == "cifs" {
        "SMB".into()
    } else if l.starts_with("nfs") {
        "NFS".into()
    } else if l == "apfs" {
        "APFS".into()
    } else if l == "hfs" {
        "HFS+".into()
    } else {
        raw.strip_prefix("fuse.").unwrap_or(raw).into()
    }
}

fn place(name: &str, path: PathBuf) -> Place {
    Place { name: name.into(), path, kind: String::new(), space: Space::Unknown, problem: None }
}

/// Имя этого компьютера без домена.
pub fn host() -> Option<String> {
    short_host(&sysinfo::System::host_name().ok()?)
}

fn short_host(s: &str) -> Option<String> {
    let s: String = s.trim().chars().filter(|c| !c.is_control()).collect();
    let ip = s.parse::<std::net::IpAddr>().is_ok();
    let name = if ip { s.as_str() } else { s.split('.').next().unwrap_or("") };
    (!name.is_empty()).then(|| name.to_string())
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }))
}

/// `~/x` из поля ввода.
pub fn expand_home(s: &str) -> String {
    match s.strip_prefix("~/") {
        Some(r) => home().join(r).display().to_string(),
        None => s.into(),
    }
}

pub fn standard() -> Vec<Place> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let list: [(&str, Option<PathBuf>, &str); 7] = [
        ("Downloads", dirs::download_dir(), "Downloads"),
        ("Documents", dirs::document_dir(), "Documents"),
        ("Pictures", dirs::picture_dir(), "Pictures"),
        ("Videos", dirs::video_dir(), if cfg!(target_os = "macos") { "Movies" } else { "Videos" }),
        ("Music", dirs::audio_dir(), "Music"),
        ("Templates", dirs::template_dir(), "Templates"),
        ("PublicShare", dirs::public_dir(), "Public"),
    ];
    let mut out = vec![place("Home", home.clone())];
    for (name, known, fallback) in list {
        let p = known.unwrap_or_else(|| home.join(fallback));
        // xdg-user-dirs указывает на $HOME, если каталог отключён
        if p != home && p.is_dir() {
            out.push(place(name, p));
        }
    }
    out
}

fn space(mount: &Path, free: u64, total: u64) -> Space {
    // на маке система сама знает, сколько места может освободить
    let own = if cfg!(target_os = "macos") { None } else { measure(mount) };
    own.unwrap_or(Space::Known { used: total.saturating_sub(free), free, total })
}

pub fn disks() -> Vec<Place> {
    let Ok(list) = sysinfo::Disks::new_with_refreshed_list() else { return vec![] };
    let mut out: Vec<Place> = Vec::new();
    for d in list.iter() {
        let mp = d.mount_point();
        let s = mp.to_string_lossy();
        let service = ["/boot", "/snap", "/var/lib", "/run/", "/proc", "/sys", "/dev", "/etc", "/System/Volumes"];
        let keep = s.starts_with("/run/media");
        // хранилища показываются отдельно, вместе с состоянием
        if crate::storage::is_remote(mp) {
            continue;
        }
        if d.total_space() == 0 || (!keep && service.iter().any(|x| s.starts_with(x))) || out.iter().any(|p| p.path == mp) {
            continue;
        }
        let name = if s == "/" {
            "/".to_string()
        } else if cfg!(windows) {
            format!("{} {}", s.trim_end_matches('\\'), d.name().to_string_lossy())
        } else {
            mp.file_name().map_or_else(|| s.to_string(), |n| n.to_string_lossy().into_owned())
        };
        out.push(Place {
            name: name.trim().into(),
            path: mp.to_path_buf(),
            kind: fs_name(&d.file_system().to_string_lossy(), mp),
            space: space(mp, d.available_space(), d.total_space()),
            problem: None,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[derive(Default, Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Pins {
    pub pins: Vec<PathBuf>,
}

impl Pins {
    /// Возвращает `true`, если каталог теперь закреплён.
    pub fn toggle(&mut self, p: &Path) -> bool {
        match self.pins.iter().position(|x| x == p) {
            Some(i) => {
                self.pins.remove(i);
                false
            }
            None => {
                self.pins.push(p.to_path_buf());
                true
            }
        }
    }
    pub fn shift(&mut self, i: usize, down: bool) -> usize {
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if i < self.pins.len() && j < self.pins.len() {
            self.pins.swap(i, j);
            return j;
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_file_systems() {
        let n = |s: &str| fs_name(s, Path::new("/нет такого"));
        for (raw, want) in [("ext4", "ext4"), ("ntfs3", "NTFS"), ("NTFS", "NTFS"), ("exfat", "exFAT"), ("msdos", "FAT"), ("FAT32", "FAT32"), ("apfs", "APFS"), ("smbfs", "SMB"), ("nfs4", "NFS"), ("fuse.sshfs", "sshfs"), ("btrfs", "btrfs")] {
            assert_eq!(n(raw), want);
        }
    }

    #[test]
    fn host_names() {
        let f = |s| short_host(s).unwrap_or_default();
        assert_eq!((f("web01.example.com"), f("MacBook-Pro.local\n"), f("10.0.0.5"), f("")), ("web01".into(), "MacBook-Pro".into(), "10.0.0.5".into(), String::new()));
    }

    #[cfg(unix)]
    #[test]
    fn measures_the_root_disk() {
        let Some(Space::Known { used, free, total }) = measure(Path::new("/")) else { panic!() };
        assert!(used > 0 && used + free <= total);
        assert!(measure(Path::new("/нет такого")).is_none());
    }
}
