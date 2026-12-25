//! Файлы, скопированные в Проводнике, Finder или файловом менеджере Linux.
//! Читается только в ответ на вставку: за буфером обмена программа не следит.
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Files {
    pub items: Vec<PathBuf>,
    /// Вырезаны, а не скопированы.
    pub cut: bool,
    /// Меняется, когда в буфер кладут что-то новое.
    pub stamp: String,
}

/// По SSH буфер — на другом компьютере, и его файлы отсюда не видны.
pub fn available() -> bool {
    let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    !env("SSH_CONNECTION") && !env("SSH_TTY") && (cfg!(windows) || cfg!(target_os = "macos") || env("WAYLAND_DISPLAY") || env("DISPLAY"))
}

/// Вставленный терминалом текст относится к этим файлам, а не к чему-то постороннему.
pub fn mentions(text: &str, f: &Files) -> bool {
    // macOS хранит «й» и «ё» двумя знаками, терминал может прислать одним: такие буквы не сравниваем
    let same = |c: &char| c.is_ascii_alphanumeric() || matches!(c, 'А'..='я') && !"ЙйИиЕе".contains(*c);
    let plain = |s: &str| s.chars().filter(same).collect::<String>();
    let name = f.items.first().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy();
    let short = plain(&name);
    !name.is_empty() && (text.contains(&*name) || !short.is_empty() && plain(text).contains(&short))
}

#[cfg(windows)]
pub fn read() -> Option<Files> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::DataExchange::{GetClipboardData, GetClipboardSequenceNumber, RegisterClipboardFormatW};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_HDROP;
    use windows_sys::Win32::UI::Shell::DragQueryFileW;
    let _open = Opened::new()?;
    // SAFETY: буфер открыт до конца функции, поэтому выданные им данные живы; длины берутся у системы
    unsafe {
        let h = GetClipboardData(CF_HDROP as u32);
        if h.is_null() {
            return None;
        }
        let n = DragQueryFileW(h as _, u32::MAX, std::ptr::null_mut(), 0);
        let items = (0..n)
            .map(|i| {
                let len = DragQueryFileW(h as _, i, std::ptr::null_mut(), 0);
                let mut b = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(h as _, i, b.as_mut_ptr(), b.len() as u32) as usize;
                PathBuf::from(std::ffi::OsString::from_wide(&b[..got.min(b.len())]))
            })
            .collect::<Vec<_>>();
        // 1 — копировать, 2 — переместить
        let mut effect = 1;
        let g = GetClipboardData(RegisterClipboardFormatW(windows_sys::w!("Preferred DropEffect")));
        if !g.is_null() && GlobalSize(g as _) >= 4 {
            let p = GlobalLock(g as _) as *const u32;
            if !p.is_null() {
                effect = p.read_unaligned();
                GlobalUnlock(g as _);
            }
        }
        (!items.is_empty()).then(|| Files { items, cut: effect & 3 == 2, stamp: GetClipboardSequenceNumber().to_string() })
    }
}

#[cfg(windows)]
struct Opened;
#[cfg(windows)]
impl Opened {
    fn new() -> Option<Opened> {
        // буфер может на миг занять другая программа
        for _ in 0..10 {
            // SAFETY: окно-владелец не нужно; закрывается в Drop
            if unsafe { windows_sys::Win32::System::DataExchange::OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Opened);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        None
    }
}
#[cfg(windows)]
impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: буфер открыт этим же потоком
        unsafe { windows_sys::Win32::System::DataExchange::CloseClipboard() };
    }
}

/// Вырезанное забрано: второй раз вставлять нечего.
pub fn clear() {
    #[cfg(windows)]
    if let Some(_open) = Opened::new() {
        // SAFETY: буфер открыт
        unsafe { windows_sys::Win32::System::DataExchange::EmptyClipboard() };
    }
}

#[cfg(target_os = "macos")]
pub fn read() -> Option<Files> {
    const SCRIPT: &str = "ObjC.import('AppKit');\
        var b = $.NSPasteboard.generalPasteboard, out = [String(b.changeCount)];\
        var a = b.pasteboardItems, n = a.isNil() ? 0 : a.count;\
        for (var i = 0; i < n; i++) {\
        var s = a.objectAtIndex(i).stringForType('public.file-url');\
        if (!s.isNil()) { var u = $.NSURL.URLWithString(s).filePathURL; if (!u.isNil()) out.push(ObjC.unwrap(u.path)); }\
        }\
        out.join('\\0')";
    let o = run(std::process::Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e", SCRIPT]))?;
    let s = String::from_utf8(o).ok()?;
    let mut it = s.trim_end_matches('\n').split('\0');
    let stamp = it.next()?.to_string();
    let items: Vec<PathBuf> = it.map(PathBuf::from).collect();
    // Finder не вырезает файлы, только копирует
    (!items.is_empty()).then_some(Files { items, cut: false, stamp })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn read() -> Option<Files> {
    let get = |t: &str| {
        let mut wl = std::process::Command::new("wl-paste");
        wl.args(["-n", "-t", t]);
        let mut x = std::process::Command::new("xclip");
        x.args(["-o", "-selection", "clipboard", "-t", t]);
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        if wayland { run(&mut wl).or_else(|| run(&mut x)) } else { run(&mut x) }
    };
    // первая строка говорит, скопировано или вырезано; так делают GNOME, XFCE и Cinnamon
    get("x-special/gnome-copied-files").and_then(|b| parse(&b)).or_else(|| parse(&get("text/uri-list")?))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parse(b: &[u8]) -> Option<Files> {
    let s = std::str::from_utf8(b).ok()?;
    let items: Vec<PathBuf> = s.lines().filter_map(|l| crate::dnd::from_uri(l.trim_end())).collect();
    (!items.is_empty()).then(|| Files { items, cut: s.lines().next() == Some("cut"), stamp: s.to_string() })
}

#[cfg(unix)]
fn run(c: &mut std::process::Command) -> Option<Vec<u8>> {
    easy_tui_core::proc::output(c, &easy_tui_core::CancellationToken::new(), std::time::Duration::from_secs(3), 4 << 20).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_text_matches_files() {
        let f = Files { items: vec!["/dir/Мой report 1.pdf".into(), "/b".into()], cut: false, stamp: String::new() };
        assert!(mentions("\"/dir/Мой report 1.pdf\" /b", &f) && !mentions("какой-то текст", &f));
        let f = Files { items: vec!["/d/чужой".into()], ..f };
        assert!(mentions("/d/чужои\u{306}", &f) && !mentions("какой-то текст", &f));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_formats() {
        let f = parse(b"cut\nfile:///a%20b\nfile:///c").unwrap();
        assert_eq!((f.items, f.cut), (vec![PathBuf::from("/a b"), "/c".into()], true));
        assert!(!parse(b"file:///a\r\n").unwrap().cut);
        assert!(parse(b"http://x/").is_none());
    }

    /// Меняет буфер обмена, поэтому запускается только явно: `cargo test -- --ignored explorer`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn explorer_files() {
        use windows_sys::Win32::System::{DataExchange::*, Memory::*, Ole::CF_HDROP};
        let put = |fmt: u32, b: &[u8]| unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, b.len());
            std::ptr::copy_nonoverlapping(b.as_ptr(), GlobalLock(h) as *mut u8, b.len());
            GlobalUnlock(h);
            assert!(!SetClipboardData(fmt, h as _).is_null());
        };
        // DROPFILES: смещение списка, точка, признак рамки, признак Юникода
        let mut b: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|x| x.to_le_bytes()).collect();
        b.extend("C:\\Мой файл.txt\0D:\\b\0\0".encode_utf16().flat_map(u16::to_le_bytes));
        for (effect, cut) in [(5u32, false), (2, true)] {
            {
                let _open = Opened::new().unwrap();
                unsafe { EmptyClipboard() };
                put(CF_HDROP as u32, &b);
                put(unsafe { RegisterClipboardFormatW(windows_sys::w!("Preferred DropEffect")) }, &effect.to_le_bytes());
            }
            let f = read().unwrap();
            assert_eq!((f.items, f.cut), (vec![PathBuf::from("C:\\Мой файл.txt"), "D:\\b".into()], cut));
        }
        clear();
        assert_eq!(read(), None);
    }
}
