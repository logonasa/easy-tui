//! Безопасное извлечение дисков, подключённых снаружи. Отключается всё устройство, со всеми разделами.
use crate::{tr, trf};
use std::path::{Path, PathBuf};
use std::time::Duration;

type Res<T> = Result<T, String>;

#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    /// Устройство целиком: `/dev/sdb`, `disk6`, номер диска в Windows.
    pub id: String,
    /// Модель, если её сообщило устройство.
    pub model: String,
    /// Каталоги всех разделов.
    pub mounts: Vec<PathBuf>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn not_removable() -> String {
    tr!("это не съёмный диск: извлекать можно только подключённые снаружи", "this is not a removable drive: only external ones can be ejected").into()
}

/// Устройство, на котором лежит этот каталог.
pub fn find(mount: &Path) -> Res<Drive> {
    sys::find(mount)
}

/// Отключает устройство. Свои файлы на нём программа уже должна была закрыть.
pub fn eject(d: &Drive) -> Res<()> {
    let mut tries = 0;
    loop {
        match sys::eject(d) {
            // превью и чтение папки закрываются не мгновенно
            Err(e) if e.busy && tries < 3 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
            r => return r.map_err(|e| e.text()),
        }
    }
}

struct Failed {
    busy: bool,
    /// Программа, которая держит диск, или слова системы.
    why: String,
}

impl Failed {
    fn text(&self) -> String {
        match (self.busy, self.why.as_str()) {
            (true, "") => tr!("диск занят: закройте на нём файлы и терминалы", "the drive is in use: close its files and terminals").into(),
            (true, w) => trf!("диск занят, его держит {w}", "the drive is in use by {w}"),
            (false, w) => trf!("не извлеклось: {w}", "could not eject: {w}"),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let o = std::process::Command::new(prog).args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).output().map_err(|e| format!("{prog}: {e}"))?;
    let s = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.status.success() {
        Ok(s(&o.stdout))
    } else {
        Err(format!("{} {}", s(&o.stderr), s(&o.stdout)).trim().into())
    }
}

// ---- Linux ----

/// Целое устройство для раздела в `/sys` и его модель. `None` — диск не съёмный.
#[cfg(any(target_os = "linux", test))]
fn whole(part: &Path) -> Option<(PathBuf, String)> {
    let dir = if part.join("partition").exists() { part.parent()? } else { part };
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default().trim().to_string();
    let usb = dir.components().any(|c| c.as_os_str().to_str().is_some_and(|s| s.starts_with("usb") && s[3..].parse::<u32>().is_ok()));
    let model = format!("{} {}", read("device/vendor"), read("device/model"));
    (usb || read("removable") == "1").then(|| (dir.to_path_buf(), model.trim().to_string()))
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use crate::proc;
    use std::os::unix::fs::MetadataExt;

    fn device(mount: &Path) -> Option<PathBuf> {
        let d = mount.metadata().ok()?.dev();
        std::fs::canonicalize(format!("/sys/dev/block/{}:{}", libc::major(d), libc::minor(d))).ok()
    }

    /// Каталоги, куда подключены настоящие устройства.
    fn mounts() -> Vec<PathBuf> {
        let s = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let real = s.lines().filter(|l| l.starts_with("/dev/")).filter_map(|l| l.split(' ').nth(1));
        real.map(|p| p.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\").into()).collect()
    }

    pub fn find(mount: &Path) -> Res<Drive> {
        let part = device(mount).ok_or_else(not_removable)?;
        if part.file_name().is_some_and(|n| n.to_string_lossy().starts_with("dm-")) {
            return Err(tr!("зашифрованный или составной диск извлекайте средствами системы", "eject encrypted and combined drives with your system tools").into());
        }
        let (dir, model) = whole(&part).ok_or_else(not_removable)?;
        let mounts = mounts().into_iter().filter(|m| device(m).is_some_and(|d| d.starts_with(&dir))).collect();
        Ok(Drive { id: format!("/dev/{}", dir.file_name().unwrap_or_default().to_string_lossy()), model, mounts })
    }

    /// Программы, у которых на диске открыт файл или текущая папка. Чужие процессы видны не все.
    fn holders(mounts: &[PathBuf]) -> String {
        let on = |l: PathBuf| std::fs::read_link(l).is_ok_and(|t| mounts.iter().any(|m| t.starts_with(m)));
        let mut v: Vec<String> = Vec::new();
        for p in std::fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.path()) {
            let files = p.join("fd").read_dir().into_iter().flatten().flatten().map(|f| f.path());
            if on(p.join("cwd")) || files.into_iter().any(on) {
                let n = std::fs::read_to_string(p.join("comm")).unwrap_or_default().trim().to_string();
                if !n.is_empty() && !v.contains(&n) {
                    v.push(n);
                }
            }
        }
        v.truncate(3);
        v.join(", ")
    }

    pub fn eject(d: &Drive) -> Result<(), Failed> {
        let fail = |why: String| {
            let busy = why.contains("busy");
            Failed { busy, why: if busy { holders(&d.mounts) } else { why } }
        };
        let udisks = proc::which("udisksctl").is_some();
        for m in &d.mounts {
            let Some(part) = device(m).filter(|p| p.ends_with(d.id.trim_start_matches("/dev/")) || p.parent().is_some_and(|x| x.ends_with(d.id.trim_start_matches("/dev/")))) else {
                continue; // уже отключён прошлой попыткой
            };
            let dev = format!("/dev/{}", part.file_name().unwrap_or_default().to_string_lossy());
            let by_udisks = if udisks { run("udisksctl", &["unmount", "--no-user-interaction", "-b", &dev]) } else { Err(String::new()) };
            if let Err(e) = by_udisks {
                // смонтированное вручную udisks отключать может и отказаться
                run("umount", &[&m.to_string_lossy()]).map_err(|u| fail(if e.is_empty() || u.contains("busy") { u } else { e }))?;
            }
        }
        // всё записано и отключено, вынимать уже можно; питание снимаем, если система разрешит
        if !udisks || run("udisksctl", &["power-off", "--no-user-interaction", "-b", &d.id]).is_err() {
            let _ = run("eject", &[&d.id]);
        }
        Ok(())
    }
}

// ---- macOS ----

/// `disk6` из `/dev/disk6s1`.
#[cfg(any(target_os = "macos", test))]
fn whole_disk(dev: &str) -> Option<String> {
    let n: String = dev.trim().trim_start_matches("/dev/").strip_prefix("disk")?.chars().take_while(char::is_ascii_digit).collect();
    (!n.is_empty()).then(|| format!("disk{n}"))
}

/// Устройство по выводу `diskutil info` и `mount`.
#[cfg(any(target_os = "macos", test))]
fn from_diskutil(info: &str, mount: &str) -> Option<Drive> {
    let get = |k: &str| info.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix(':').map(str::trim)).unwrap_or("");
    let outside = get("Device Location") == "External" || get("Removable Media") == "Removable" || get("Protocol") == "Disk Image";
    let part = whole_disk(get("Part of Whole"))?;
    // том APFS живёт на вымышленном диске, а извлекать нужно настоящий
    let id = whole_disk(get("APFS Physical Store")).unwrap_or_else(|| part.clone());
    let mounts: Vec<PathBuf> = mount.lines().filter_map(|l| {
        let (dev, rest) = l.split_once(" on ")?;
        let on = whole_disk(dev)?;
        (on == part || on == id).then(|| PathBuf::from(rest.rsplit_once(" (").map_or(rest, |x| x.0)))
    }).collect();
    outside.then(|| Drive { mounts, model: get("Device / Media Name").into(), id })
}

/// Кто не дал отключить: `… dissented by PID 512 (/Applications/X.app/Contents/MacOS/X)`.
#[cfg(any(target_os = "macos", test))]
fn from_dissent(e: &str) -> Failed {
    let who = e.split_once("dissented by PID").and_then(|(_, r)| Some(r.split_once('(')?.1.split_once(')')?.0));
    let name = who.map(|p| p.rsplit('/').next().unwrap_or(p).to_string());
    let l = e.to_lowercase();
    let busy = name.is_some() || l.contains("busy") || l.contains("in use") || l.contains("at least one volume could not be unmounted");
    Failed { busy, why: name.unwrap_or_else(|| if busy { String::new() } else { e.lines().next().unwrap_or("diskutil").into() }) }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::*;

    pub fn find(mount: &Path) -> Res<Drive> {
        let info = run("/usr/sbin/diskutil", &["info", &mount.to_string_lossy()])?;
        from_diskutil(&info, &run("/sbin/mount", &[])?).ok_or_else(not_removable)
    }

    pub fn eject(d: &Drive) -> Result<(), Failed> {
        run("/usr/sbin/diskutil", &["eject", &d.id]).map(|_| ()).map_err(|e| from_dissent(&e))
    }
}

// ---- Windows ----

#[cfg(windows)]
mod sys {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Ioctl::*;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    struct Device(HANDLE);
    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: дескриптор открыт в `open` и закрывается один раз
            unsafe { CloseHandle(self.0) };
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Без прав на чтение: этого хватает, чтобы спросить об устройстве.
    fn open(path: *const u16) -> Option<Device> {
        // SAFETY: путь завершён нулём
        let h = unsafe { CreateFileW(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
        (h != INVALID_HANDLE_VALUE).then_some(Device(h))
    }

    fn number(d: &Device) -> Option<u32> {
        // SAFETY: буфер и его размер соответствуют запросу
        unsafe {
            let mut n: STORAGE_DEVICE_NUMBER = std::mem::zeroed();
            let mut got = 0;
            let ok = DeviceIoControl(d.0, IOCTL_STORAGE_GET_DEVICE_NUMBER, null(), 0, (&raw mut n).cast(), size_of_val(&n) as u32, &mut got, null_mut());
            (ok != 0 && n.DeviceType == FILE_DEVICE_DISK).then_some(n.DeviceNumber)
        }
    }

    /// Подключён ли по USB, и модель.
    fn usb(d: &Device) -> Option<String> {
        let mut buf = [0u64; 128]; // u64 — ради выравнивания
        // SAFETY: ответ помещается в буфер, система сообщает его длину
        unsafe {
            let mut q: STORAGE_PROPERTY_QUERY = std::mem::zeroed();
            (q.PropertyId, q.QueryType) = (StorageDeviceProperty, PropertyStandardQuery);
            let mut got = 0;
            let size = size_of_val(&buf);
            if DeviceIoControl(d.0, IOCTL_STORAGE_QUERY_PROPERTY, (&raw const q).cast(), size_of_val(&q) as u32, buf.as_mut_ptr().cast(), size as u32, &mut got, null_mut()) == 0 {
                return None;
            }
            let desc = &*buf.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>();
            let bytes = std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), (got as usize).min(size));
            let text = |at: u32| {
                let s = bytes.get(at as usize..).filter(|_| at > 0).unwrap_or_default();
                String::from_utf8_lossy(s.split(|b| *b == 0).next().unwrap_or_default()).trim().to_string()
            };
            let model = format!("{} {}", text(desc.VendorIdOffset), text(desc.ProductIdOffset));
            (desc.BusType == BusTypeUsb).then(|| model.trim().to_string())
        }
    }

    fn volume(letter: char) -> Option<Device> {
        open(wide(&format!(r"\\.\{letter}:")).as_ptr())
    }

    pub fn find(mount: &Path) -> Res<Drive> {
        let letter = mount.to_string_lossy().chars().next().filter(char::is_ascii_alphabetic).ok_or_else(not_removable)?;
        let d = volume(letter).ok_or_else(not_removable)?;
        let model = usb(&d).ok_or_else(not_removable)?;
        let n = number(&d).ok_or_else(not_removable)?;
        // SAFETY: функция без параметров
        let mask = unsafe { GetLogicalDrives() };
        let same = ('A'..='Z').enumerate().filter(|(i, _)| mask >> i & 1 == 1).map(|x| x.1);
        let same = same.filter(|c| volume(*c).and_then(|d| number(&d)) == Some(n));
        Ok(Drive { id: n.to_string(), model, mounts: same.map(|c| PathBuf::from(format!(r"{c}:\"))).collect() })
    }

    /// Узел диска с этим номером в дереве устройств.
    fn node(n: u32) -> Option<u32> {
        // SAFETY: структурам задан их размер, буфер под путь выделен по ответу системы
        unsafe {
            let set = SetupDiGetClassDevsW(&GUID_DEVINTERFACE_DISK, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
            let mut found = None;
            for i in 0.. {
                let mut face: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
                face.cbSize = size_of_val(&face) as u32;
                if SetupDiEnumDeviceInterfaces(set, null(), &GUID_DEVINTERFACE_DISK, i, &mut face) == 0 {
                    break;
                }
                let mut need = 0;
                SetupDiGetDeviceInterfaceDetailW(set, &face, null_mut(), 0, &mut need, null_mut());
                let mut buf = vec![0u64; need as usize / 8 + 2];
                let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
                (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
                info.cbSize = size_of_val(&info) as u32;
                if SetupDiGetDeviceInterfaceDetailW(set, &face, detail, need, null_mut(), &mut info) == 0 {
                    continue;
                }
                if open((&raw const (*detail).DevicePath).cast()).and_then(|d| number(&d)) == Some(n) {
                    found = Some(info.DevInst);
                    break;
                }
            }
            SetupDiDestroyDeviceInfoList(set);
            found
        }
    }

    pub fn eject(d: &Drive) -> Result<(), Failed> {
        let gone = || Failed { busy: false, why: tr!("устройство не найдено", "the device was not found").into() };
        let disk = d.id.parse().ok().and_then(node).ok_or_else(gone)?;
        // SAFETY: буферы живут до конца вызова, их длина передана
        unsafe {
            let mut usb = 0;
            if CM_Get_Parent(&mut usb, disk, 0) != CR_SUCCESS {
                return Err(gone());
            }
            let (mut veto, mut name) = (0, [0u16; 260]);
            let r = CM_Request_Device_EjectW(usb, &mut veto, name.as_mut_ptr(), name.len() as u32, 0);
            if r == CR_SUCCESS && veto == 0 {
                return Ok(());
            }
            // при отказе система называет устройство, а не программу, поэтому имя не показываем
            Err(Failed { busy: veto != 0 || r == CR_REMOVE_VETOED, why: if veto != 0 || r == CR_REMOVE_VETOED { String::new() } else { format!("CM {r}") } })
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod sys {
    use super::*;

    pub fn find(_: &Path) -> Res<Drive> {
        Err(tr!("на этой системе извлекайте диск командой umount", "on this system, use umount to eject drives").into())
    }
    pub fn eject(_: &Drive) -> Result<(), Failed> {
        Err(Failed { busy: false, why: "umount".into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_finds_the_whole_usb_drive() {
        let t = tempfile::tempdir().unwrap();
        let disk = |p: &str, removable: &str| {
            let d = t.path().join(p);
            std::fs::create_dir_all(d.join("device")).unwrap();
            std::fs::create_dir_all(d.join("part1")).unwrap();
            for (f, s) in [("removable", removable), ("device/vendor", "SanDisk \n"), ("device/model", "Ultra\n"), ("part1/partition", "1\n")] {
                std::fs::write(d.join(f), s).unwrap();
            }
            d
        };
        // у внешних SSD `removable` равен нулю
        let ssd = disk("pci0/usb2/2-1/host6/block/sdb", "0\n");
        assert_eq!(whole(&ssd.join("part1")), Some((ssd.clone(), "SanDisk Ultra".into())));
        assert_eq!(whole(&ssd).unwrap().0, ssd);
        assert!(whole(&disk("pci0/mmc/block/mmcblk0", "1\n")).is_some());
        assert_eq!(whole(&disk("pci0/ata1/usbfoo/block/sda", "0\n").join("part1")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn system_disk_is_not_ejected() {
        assert!(find(Path::new("/")).is_err() && find(Path::new("/proc")).is_err());
    }

    const MOUNT: &str = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
        /dev/disk6s1 on /Volumes/VENTOY 1 (msdos, local, nodev, nosuid, noowners, noatime, fskit)\n\
        /dev/disk6s3 on /Volumes/SCRIPT (msdos, local, nodev, nosuid, noowners)\n\
        /dev/disk5s1 on /Volumes/Ventoy (exfat, local, nodev, nosuid, noowners)\n\
        /dev/disk8s2 on /Volumes/T7 (old) (apfs, local, nodev, nosuid, journaled, noowners)\n";

    #[test]
    fn macos_finds_every_volume_of_the_drive() {
        let info = "   Device Identifier:         disk6s3\n   Part of Whole:             disk6\n   Device / Media Name:       Cruzer Blade\n   Protocol:                  USB\n   Removable Media:           Removable\n   Device Location:           External\n";
        let d = from_diskutil(info, MOUNT).unwrap();
        assert_eq!((d.id.as_str(), d.model.as_str()), ("disk6", "Cruzer Blade"));
        assert_eq!(d.mounts, [PathBuf::from("/Volumes/VENTOY 1"), "/Volumes/SCRIPT".into()]);
        let apfs = "   Part of Whole:             disk8\n   Device Location:           External\n   Removable Media:           Fixed\n   APFS Physical Store:       disk7s2\n";
        let d = from_diskutil(apfs, MOUNT).unwrap();
        assert_eq!((d.id.as_str(), d.mounts), ("disk7", vec![PathBuf::from("/Volumes/T7 (old)")]));
        assert_eq!(from_diskutil("   Part of Whole:             disk3\n   Device Location:           Internal\n   Removable Media:           Fixed\n", MOUNT), None);
    }

    #[test]
    fn macos_names_the_program_in_the_way() {
        let f = from_dissent("Volume failed to eject: disk6 was dissented by PID 512 (/Applications/VLC.app/Contents/MacOS/VLC)");
        assert!(f.busy && f.why == "VLC");
        assert!(from_dissent("Unmount of disk6 failed: at least one volume could not be unmounted").busy);
        assert!(!from_dissent("Unable to find disk for disk9").busy);
    }
}
