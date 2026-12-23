//! Консоль Windows: режим, в котором до программы доходят ответы терминала, и переход в Windows Terminal.
use easy_tui_core::{tr, trf};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetConsoleProcessList, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_INPUT, STD_INPUT_HANDLE,
};

/// Пока жив, ответы на запросы (есть ли Sixel, размер ячейки) приходят во ввод. Без этого режима консоль
/// их отбрасывает, и вместо картинок остаются полублоки. Для обычной работы режим не годится:
/// crossterm ждёт клавиши событиями, а не последовательностями.
pub struct Replies(Option<u32>);

impl Replies {
    pub fn on() -> Self {
        // сами запросы тоже должны уйти командами, а не текстом
        crossterm::ansi_support::supports_ansi();
        // SAFETY: обычные вызовы консоли, mode живёт до конца вызова; ошибка — нулевой результат
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(h, &mut mode) == 0 || SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) == 0 {
                return Replies(None);
            }
            Replies(Some(mode))
        }
    }
}

impl Drop for Replies {
    fn drop(&mut self) {
        if let Some(mode) = self.0 {
            // SAFETY: см. выше
            unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), mode) };
        }
    }
}

/// Окно консоли открыто только ради нас: запуск двойным щелчком или с ярлыка, а не командой.
fn own_window() -> bool {
    let mut ids = [0u32; 2];
    // SAFETY: длина соответствует массиву
    unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) == 1 }
}

/// Процесс по номеру: имя файла и родитель.
fn processes() -> HashMap<u32, (String, u32)> {
    let mut all = HashMap::new();
    // SAFETY: снимок проверен на ошибку, dwSize задан, имя заканчивается нулём внутри массива
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return all;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            all.insert(e.th32ProcessID, (String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase(), e.th32ParentProcessID));
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    all
}

fn image(pid: u32) -> Option<PathBuf> {
    let mut buf = vec![0u16; 4096];
    let mut n = buf.len() as u32;
    // SAFETY: n — размер буфера, после успеха — длина записанного
    let ok = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        ok
    };
    (ok != 0).then(|| std::ffi::OsString::from_wide(&buf[..n as usize]).into())
}

const TERMINAL: &str = "windowsterminal.exe";

fn memo() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("easy-tui\\terminal.txt"))
}

/// Windows Terminal, распакованный вручную, может лежать где угодно. Если нас запустили в нём, запоминаем путь для ярлыка.
fn remember(all: &HashMap<u32, (String, u32)>) {
    let mut pid = std::process::id();
    for _ in 0..16 {
        let Some((name, parent)) = all.get(&pid) else { return };
        if name == TERMINAL {
            if let (Some(p), Some(m)) = (image(pid), memo()) {
                let p = p.to_string_lossy().into_owned();
                if std::fs::read_to_string(&m).ok().as_deref() != Some(&p) {
                    let _ = m.parent().map(std::fs::create_dir_all);
                    let _ = std::fs::write(m, p);
                }
            }
            return;
        }
        pid = *parent;
    }
}

/// Где может быть Windows Terminal: псевдоним из Магазина, запомненный путь, уже запущенный.
fn candidates(all: &HashMap<u32, (String, u32)>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("LOCALAPPDATA") {
        v.push(PathBuf::from(d).join("Microsoft\\WindowsApps\\wt.exe"));
    }
    v.extend(memo().and_then(|m| std::fs::read_to_string(m).ok()).map(PathBuf::from));
    v.extend(all.iter().filter(|(_, (n, _))| n == TERMINAL).filter_map(|(pid, _)| image(*pid)));
    // is_file не работает для псевдонимов Магазина, проверяем саму запись
    v.retain(|p| p.symlink_metadata().is_ok());
    v.dedup();
    v
}

/// Для `--check`.
pub fn found() -> Option<PathBuf> {
    candidates(&processes()).into_iter().next()
}

/// Последняя попытка: пусть `wt.exe` ищет сама Windows (PATH, App Paths).
fn shell_open(dir: &Path, exe: &Path) -> bool {
    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (file, args) = (wide("wt.exe".as_ref()), {
        // «C:\» в кавычках закончилось бы экранированной кавычкой
        let mut a = std::ffi::OsString::from("-d \"");
        a.push(dir.join("."));
        a.push("\" \"");
        a.push(exe);
        a.push("\"");
        wide(&a)
    });
    // SAFETY: структура обнулена, строки с нулём на конце живут до конца вызова
    unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_FLAG_NO_UI;
        i.lpFile = file.as_ptr();
        i.lpParameters = args.as_ptr();
        i.nShow = SW_SHOWNORMAL;
        ShellExecuteExW(&mut i) != 0
    }
}

pub enum Start {
    /// Программа запущена в Windows Terminal, этому процессу пора выйти.
    Moved,
    /// Работаем здесь; текст — что сказать пользователю о картинках.
    Stay(Option<String>),
}

/// Двойной щелчок открыл старую консоль без картинок: перейти в Windows Terminal, если он есть.
pub fn start(has_graphics: impl FnOnce() -> bool) -> Start {
    let all = processes();
    remember(&all);
    if std::env::args_os().len() != 1 || std::env::var_os("WT_SESSION").is_some() || !own_window() {
        return Start::Stay(None);
    }
    // Windows Terminal, назначенный терминалом по умолчанию, WT_SESSION не ставит — его выдаёт ответ о графике
    if has_graphics() {
        return Start::Stay(None);
    }
    let (Ok(exe), Ok(dir)) = (std::env::current_exe(), std::env::current_dir()) else { return Start::Stay(None) };
    let mut why = String::new();
    for wt in candidates(&all) {
        match std::process::Command::new(&wt).arg("-d").arg(&dir).arg(&exe).spawn() {
            Ok(_) => return Start::Moved,
            Err(e) => why = trf!("Windows Terminal не запустился: {e} ({})", "Windows Terminal did not start: {e} ({})", wt.display()),
        }
    }
    if shell_open(&dir, &exe) {
        return Start::Moved;
    }
    if why.is_empty() {
        why = tr!("Чёткие картинки — в Windows Terminal: запустите easy-tui в нём один раз, и ярлык его запомнит", "For sharp images use Windows Terminal: run easy-tui in it once and the shortcut will remember it").into();
    }
    Start::Stay(Some(why))
}
