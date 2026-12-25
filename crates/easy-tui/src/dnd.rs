//! Обмен файлами с другими окнами по протоколу перетаскивания kitty (OSC 72).
//! <https://sw.kovidgoyal.net/kitty/dnd-protocol/>
//!
//! Если easy-tui работает по SSH, терминал сам замечает, что машины разные, и файлы идут
//! прямо через него.
use easy_tui_core::{tr, trf};
use crate::term_input::Packet;
use anyhow::{bail, Context, Result};
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, Engine, GeneralPurpose, GeneralPurposeConfig};
use easy_tui_core::CancellationToken;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const B64: GeneralPurpose =
    GeneralPurpose::new(&STANDARD, GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent));
const URI: &str = "text/uri-list";
pub const CANCELLED: &str = "cancelled";
const CHUNK: usize = 3072; // после base64 — предельные 4096 байт

pub type Sink = Box<dyn FnMut(&[u8]) -> io::Result<()> + Send>;

/// Запись в терминал целыми сообщениями: они не должны попасть внутрь кадра.
pub fn tty() -> Sink {
    Box::new(|b| {
        let _g = crate::TTY.lock();
        let mut o = io::stdout();
        o.write_all(b)?;
        o.flush()
    })
}

fn send(to: &mut Sink, meta: &str, payload: &str) -> io::Result<()> {
    to(format!("\x1b]72;{meta};{payload}\x1b\\").as_bytes())
}

fn send_data(to: &mut Sink, meta: &str, mut r: impl Read, cancel: &CancellationToken) -> Result<()> {
    let mut buf = vec![0u8; CHUNK];
    loop {
        if cancel.is_cancelled() {
            // Ошибка — чтобы приёмник не принял обрезанный файл за целый; отмена — потому что по одной
            // ошибке kitty перетаскивание не закрывает; конец данных — иначе он счёл бы продолжением
            // этого файла следующее сообщение.
            send(to, "t=E", "ECANCELED")?;
            abort(to);
            send(to, &format!("{meta}:m=0"), "")?;
            bail!("{CANCELLED}");
        }
        let mut n = 0;
        while n < CHUNK {
            match r.read(&mut buf[n..])? {
                0 => break,
                k => n += k,
            }
        }
        if n == 0 {
            break;
        }
        send(to, &format!("{meta}:m=1"), &B64.encode(&buf[..n]))?;
    }
    send(to, &format!("{meta}:m=0"), "")?;
    Ok(())
}

/// Поддерживает ли терминал протокол. Вызывать до запуска чтения ввода, в raw mode.
pub fn detect() -> bool {
    if std::env::var_os("TMUX").is_some() {
        return false; // tmux эти сообщения не пропускает
    }
    let mut o = io::stdout();
    if o.write_all(b"\x1b]72;t=q\x1b\\\x1b[c").and_then(|_| o.flush()).is_err() {
        return false;
    }
    let (start, mut got) = (Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_millis(700) {
        if wait_input(50) && read_input(&mut got) == 0 {
            break;
        }
        // на второй запрос отвечают все терминалы: если он пришёл первым, протокола нет
        let da = got.windows(3).position(|w| w == b"\x1b[?");
        if da.is_some_and(|i| got[i..].contains(&b'c')) {
            break;
        }
    }
    got.windows(8).any(|w| w == b"\x1b]72;t=q")
}

pub fn wait_input(ms: i32) -> bool {
    let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
    // SAFETY: один корректный pollfd на стеке
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

/// Сколько байтов прочитано; 0 — терминал закрыт.
pub fn read_input(to: &mut Vec<u8>) -> usize {
    let mut b = [0u8; 16 * 1024];
    // SAFETY: буфер принадлежит нам, длина передана верно
    let n = unsafe { libc::read(0, b.as_mut_ptr().cast(), b.len()) };
    if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
        return usize::MAX;
    }
    let n = n.max(0) as usize;
    to.extend_from_slice(&b[..n]);
    n
}

/// Идентификатор машины в виде, который сравнивает терминал: HMAC-SHA256.
fn machine_id() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        let raw = if cfg!(target_os = "macos") {
            let o = std::process::Command::new("ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output().ok()?;
            let s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.lines().find(|l| l.contains("IOPlatformUUID"))?.split('"').nth(3)?.to_string()
        } else {
            fs::read_to_string("/etc/machine-id").ok()?.trim_end().to_string()
        };
        Some(format!("1:{}", hmac(b"tty-dnd-protocol-machine-id", raw.as_bytes())))
    })
    .as_deref()
}

fn hmac(key: &[u8], msg: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let pad = |x: u8| (0..64).map(|i| key.get(i).copied().unwrap_or(0) ^ x).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    let h = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    h.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn enable() {
    let mut to = tty();
    let _ = send(&mut to, "t=a", URI);
    let id = machine_id().unwrap_or("");
    if !id.is_empty() {
        let _ = send(&mut to, "t=a:x=1", id);
    }
    let _ = send(&mut to, "t=o:x=1", id);
}

pub fn disable() {
    let mut to = tty();
    let _ = send(&mut to, "t=o:x=2", "");
    let _ = send(&mut to, "t=A", "");
}

/// Ответ на движение чужих файлов над окном.
pub fn answer(accept: bool, op: i64) {
    let _ = match accept {
        true => send(&mut tty(), &format!("t=m:o={op}:m=0"), URI),
        false => send(&mut tty(), "t=m:o=0", ""),
    };
}

/// Прервать начатое перетаскивание наружу.
pub fn abort(to: &mut Sink) {
    let _ = send(to, "t=E:y=-1", "");
}

/// Завершить приём: `op` — что сделано, 0 — ничего.
pub fn finish(op: i64) {
    let _ = send(&mut tty(), &format!("t=r:o={op}"), "");
}

pub fn has_files(mimes: &[u8]) -> bool {
    uri_index(mimes).is_some()
}

/// Номер списка файлов среди типов, с единицы.
pub fn uri_index(mimes: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(mimes).split_whitespace().position(|m| m == URI).map(|i| i + 1)
}

// ---- URI ----

pub fn to_uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.as_os_str().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => s.push(*b as char),
            _ => s += &format!("%{b:02X}"),
        }
    }
    // по косой черте в конце терминал узнаёт каталог
    if p.is_dir() && !fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink()) && !s.ends_with('/') {
        s.push('/');
    }
    s
}

pub fn uri_list(items: &[PathBuf]) -> String {
    items.iter().map(|p| to_uri(p) + "\r\n").collect()
}

/// `None` для строк не вида `file://`: номера строк при этом важно сохранить.
pub fn from_uri(s: &str) -> Option<PathBuf> {
    let r = s.strip_prefix("file://")?;
    let r = &r.as_bytes()[r.find('/')?..]; // имя узла не нужно
    let (mut out, mut i) = (Vec::new(), 0);
    while i < r.len() {
        let hex = r.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (r[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    while out.len() > 1 && out.last() == Some(&b'/') {
        out.pop();
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

fn parse_list(b: &[u8]) -> Vec<Option<PathBuf>> {
    let s = String::from_utf8_lossy(b);
    s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(from_uri).collect()
}

// ---- приём ----

pub struct Received {
    pub items: Vec<PathBuf>,
    /// Временный каталог с файлами, пришедшими с другой машины.
    pub staging: Option<PathBuf>,
}

struct Rx<'a> {
    to: Sink,
    from: &'a Receiver<Packet>,
    bytes: u64,
    last: Instant,
    progress: &'a dyn Fn(u64),
}

/// Что пришло на запрос: файл уже записан, у каталога — номер и имена.
enum Got {
    Leaf,
    Dir(i64, Vec<OsString>),
}

impl Rx<'_> {
    /// Ждёт ответ с нужными ключами; `f` получает расшифрованные куски и сам пакет.
    fn fetch(&mut self, req: &str, mine: &dyn Fn(&Packet) -> bool, f: &mut dyn FnMut(&Packet, &[u8]) -> Result<()>) -> Result<()> {
        send(&mut self.to, req, "")?;
        let mut inside = false; // у продолжений есть только `m`
        loop {
            let p = self.from.recv_timeout(Duration::from_secs(30)).context(tr!("терминал перестал передавать файлы", "the terminal stopped sending files"))?;
            if p.kind == 'R' {
                bail!("{}", trf!("терминал: {}", "terminal: {}", crate::preview::clean(&String::from_utf8_lossy(&p.data))));
            }
            let bare = p.keys.iter().all(|k| k.0 == 'm' || k.0 == 'i');
            if p.kind != 'r' || !(mine(&p) || inside && bare) {
                continue;
            }
            inside = true;
            let d = B64.decode(&p.data).context(tr!("повреждённые данные от терминала", "corrupted data from the terminal"))?;
            self.bytes += d.len() as u64;
            if self.last.elapsed() > Duration::from_millis(300) {
                self.last = Instant::now();
                (self.progress)(self.bytes);
            }
            f(&p, &d)?;
            if p.data.is_empty() && p.num('m') == 0 {
                return Ok(());
            }
        }
    }

    /// Получает один объект в `at`.
    fn object(&mut self, req: &str, mine: &dyn Fn(&Packet) -> bool, at: &Path) -> Result<Got> {
        let (mut kind, mut data, mut file) = (None, Vec::new(), None);
        self.fetch(req, mine, &mut |p, d| {
            let k = *kind.get_or_insert_with(|| p.num('X'));
            if k != 0 {
                if data.len() > 64 << 20 {
                    bail!("{}", tr!("слишком большой список файлов", "the file list is too long"));
                }
                data.extend_from_slice(d);
                return Ok(());
            }
            if file.is_none() {
                file = Some(File::options().write(true).create_new(true).open(at).with_context(|| at.display().to_string())?);
            }
            file.as_mut().expect("open").write_all(d).with_context(|| at.display().to_string())
        })?;
        match kind.unwrap_or(0) {
            0 => Ok(Got::Leaf),
            1 => {
                std::os::unix::fs::symlink(OsString::from_vec(data), at)?;
                Ok(Got::Leaf)
            }
            h => {
                fs::create_dir(at).with_context(|| at.display().to_string())?;
                let names = data.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| OsString::from_vec(n.to_vec())).collect();
                Ok(Got::Dir(h, names))
            }
        }
    }
}

/// Имя из чужого списка: без путей, чтобы файл не попал за пределы каталога.
fn safe_name(n: &[u8]) -> Result<()> {
    if n.is_empty() || n == b"." || n == b".." || n.contains(&b'/') || n.contains(&0) {
        bail!("{}", trf!("недопустимое имя в списке файлов: {}", "invalid name in the file list: {}", String::from_utf8_lossy(n).escape_debug()));
    }
    Ok(())
}

/// Получает сброшенные на окно файлы. Работает в своём потоке, пакеты приходят через `from`.
///
/// `confirm` вызывается до запроса содержимого с другой машины. Позже отменить приём нельзя: терминал
/// сразу ставит весь файл в очередь ввода, и нажатия клавиш оказываются за ним.
pub fn receive(
    idx: usize,
    dest: &Path,
    from: &Receiver<Packet>,
    to: Sink,
    confirm: &dyn Fn(Vec<String>) -> bool,
    progress: &dyn Fn(u64),
) -> Result<Received> {
    let mut rx = Rx { to, from, bytes: 0, last: Instant::now(), progress };
    let (mut list, mut remote) = (Vec::new(), false);
    let r = rx.fetch(&format!("t=r:x={idx}"), &|p| p.num('x') == idx as i64 && p.get('y').is_none(), &mut |p, d| {
        remote |= p.num('X') == 1;
        list.extend_from_slice(d);
        Ok(())
    });
    let r = r.and_then(|_| {
        let items = parse_list(&list);
        if !remote {
            let v: Vec<PathBuf> = items.into_iter().flatten().filter(|p| p.symlink_metadata().is_ok()).collect();
            if v.is_empty() {
                bail!("{}", tr!("перетащенных файлов нет на этой машине", "the dropped files are not on this machine"));
            }
            return Ok(Received { items: v, staging: None });
        }
        let names = items.iter().flatten().filter_map(|p| p.file_name());
        if !confirm(names.map(|n| crate::preview::clean(&n.to_string_lossy())).collect()) {
            bail!("{CANCELLED}");
        }
        let dir = easy_tui_core::naming::reserve(dest, ".easy-tui-drop".as_ref(), true)
            .with_context(|| dest.display().to_string())?;
        match download(&mut rx, idx, &items, &dir) {
            Ok(items) => Ok(Received { items, staging: Some(dir) }),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir); // каталог создан нами только что
                Err(e)
            }
        }
    });
    // при локальном переносе файлы ещё понадобятся, но источник их не трогает: мы просили копию
    let _ = send(&mut rx.to, &format!("t=r:o={}", r.is_ok() as u8), "");
    r
}

fn download(rx: &mut Rx, idx: usize, items: &[Option<PathBuf>], dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, i64, Vec<OsString>)> = VecDeque::new();
    for (i, p) in items.iter().enumerate() {
        let Some(name) = p.as_ref().and_then(|p| p.file_name()) else { continue };
        safe_name(name.as_bytes())?;
        // два файла с одним именем из разных папок
        let at = easy_tui_core::naming::unique_path(dir, name, false);
        let y = i as i64 + 1;
        let mine = |p: &Packet| p.num('x') == idx as i64 && p.num('y') == y && p.get('Y').is_none();
        if let Got::Dir(h, names) = rx.object(&format!("t=r:x={idx}:y={y}"), &mine, &at)? {
            queue.push_back((at.clone(), h, names));
        }
        out.push(at);
    }
    while let Some((at, h, names)) = queue.pop_front() {
        for (n, name) in names.iter().enumerate() {
            safe_name(name.as_bytes())?;
            let x = n as i64 + 1;
            let sub = at.join(name);
            let mine = |p: &Packet| p.num('Y') == h && p.num('x') == x;
            if let Got::Dir(h, names) = rx.object(&format!("t=r:Y={h}:x={x}"), &mine, &sub)? {
                queue.push_back((sub, h, names));
            }
        }
        send(&mut rx.to, &format!("t=r:Y={h}"), "")?;
    }
    if out.is_empty() {
        bail!("{}", tr!("среди перетащенного нет файлов", "nothing dropped is a file"));
    }
    Ok(out)
}

// ---- отдача ----

/// Начинает системное перетаскивание. Предлагается только копирование: исходные файлы не исчезнут.
pub fn start(items: &[PathBuf], label: &str) {
    let mut to = tty();
    let c = CancellationToken::new();
    let _ = send(&mut to, "t=o:o=1", URI);
    let _ = send_data(&mut to, "t=p:x=0", uri_list(items).as_bytes(), &c);
    // картинка у курсора: текст рисует сам терминал
    let _ = send_data(&mut to, "t=p:x=-1:y=0:X=1:Y=1:o=1024", label.as_bytes(), &c);
    let _ = send(&mut to, "t=P:x=-1", "");
}

/// Приёмник попросил список файлов.
pub fn serve_list(items: &[PathBuf]) {
    let _ = send_data(&mut tty(), "t=e:y=0", uri_list(items).as_bytes(), &CancellationToken::new());
}

/// Терминал на другой машине просит содержимое `n`-го объекта (с единицы).
pub fn serve(items: &[PathBuf], n: i64, to: &mut Sink, cancel: &CancellationToken) -> Result<()> {
    let r = (|| {
        let root = items.get((n - 1).max(0) as usize).context(tr!("нет такого файла", "no such file"))?;
        let mut next = 2i64; // 0 и 1 заняты: файл и симлинк
        let mut queue = VecDeque::new();
        put(to, &format!("t=k:x={n}"), root, &mut next, &mut queue, cancel)?;
        while let Some((dir, h, names)) = queue.pop_front() {
            for (i, name) in names.iter().enumerate() {
                let meta = format!("t=k:x={n}:Y={h}:y={}", i + 1);
                put(to, &meta, &dir.join(name), &mut next, &mut queue, cancel)?;
            }
        }
        Ok(())
    })();
    if r.is_err() && !cancel.is_cancelled() {
        let _ = send(to, "t=E", "EIO");
    }
    r
}

type Queue = VecDeque<(PathBuf, i64, Vec<OsString>)>;

fn put(to: &mut Sink, meta: &str, p: &Path, next: &mut i64, q: &mut Queue, cancel: &CancellationToken) -> Result<()> {
    let name = || p.display().to_string();
    let m = fs::symlink_metadata(p).with_context(name)?;
    if m.is_symlink() {
        let t = fs::read_link(p).with_context(name)?;
        return send_data(to, &format!("{meta}:X=1"), t.as_os_str().as_bytes(), cancel);
    }
    if m.is_dir() {
        let mut names: Vec<OsString> = Vec::new();
        for e in fs::read_dir(p).with_context(name)? {
            let e = e?;
            // сокеты, каналы и устройства передать нельзя
            if e.file_type().is_ok_and(|t| t.is_dir() || t.is_file() || t.is_symlink()) {
                names.push(e.file_name());
            }
        }
        let h = *next;
        *next += 1;
        let list = names.iter().map(|n| n.as_bytes()).collect::<Vec<_>>().join(&0);
        send_data(to, &format!("{meta}:X={h}"), &list[..], cancel)?;
        q.push_back((p.into(), h, names));
        return Ok(());
    }
    if !m.is_file() {
        bail!("{}", trf!("{}: не обычный файл", "{}: not a regular file", name()));
    }
    send_data(to, meta, File::open(p).with_context(name)?, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term_input::{drain, Input};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Arc, Mutex};

    fn tree() -> (tempfile::TempDir, Vec<PathBuf>) {
        let d = tempfile::tempdir().unwrap();
        let p = |s: &str| d.path().join("src").join(s);
        fs::create_dir_all(p("dir/in/пусто")).unwrap();
        fs::write(p("a b%#.txt"), vec![7u8; 10_000]).unwrap();
        fs::write(p("dir/in/f"), "deep").unwrap();
        fs::write(p("dir/zero"), "").unwrap();
        std::os::unix::fs::symlink("in", p("dir/link")).unwrap();
        let v = vec![p("a b%#.txt"), p("dir")];
        (d, v)
    }
    fn check(root: &Path) {
        assert_eq!(fs::read(root.join("a b%#.txt")).unwrap(), vec![7u8; 10_000]);
        assert_eq!(fs::read_to_string(root.join("dir/in/f")).unwrap(), "deep");
        assert_eq!(fs::read(root.join("dir/zero")).unwrap(), b"");
        assert_eq!(fs::read_link(root.join("dir/link")).unwrap(), Path::new("in"));
        assert!(root.join("dir/in/пусто").is_dir());
    }
    fn packets(b: &[u8]) -> Vec<Packet> {
        let v = drain(&mut b.to_vec(), false);
        v.into_iter().filter_map(|i| if let Input::Dnd(p) = i { Some(p) } else { None }).collect()
    }

    /// Терминал на другой машине: отвечает на `t=r` из настоящего дерева файлов.
    fn terminal(items: Vec<PathBuf>, tx: Sender<Packet>, done: Arc<Mutex<Option<i64>>>, evil: bool) -> Sink {
        let mut dirs: Vec<Vec<PathBuf>> = vec![vec![], vec![]];
        let send = move |tx: &Sender<Packet>, meta: String, data: &[u8]| {
            let mut first = true;
            for c in data.chunks(1000) {
                // продолжения приходят только с `m`, как разрешает протокол
                let m = if first { format!("{meta}:m=1") } else { "t=r:m=1".into() };
                first = false;
                tx.send(Packet::parse(format!("{m};{}", B64.encode(c)).as_bytes()).unwrap()).unwrap();
            }
            let m = if first { format!("{meta}:m=0") } else { "t=r:m=0".into() };
            tx.send(Packet::parse(format!("{m};").as_bytes()).unwrap()).unwrap();
        };
        Box::new(move |b| {
            for p in packets(b) {
                assert_eq!(p.kind, 'r');
                if let Some(o) = p.get('o') {
                    *done.lock().unwrap() = Some(o);
                    continue;
                }
                let (path, meta) = match (p.get('Y'), p.get('x'), p.get('y')) {
                    (Some(h), Some(x), _) => (dirs[h as usize][x as usize - 1].clone(), format!("t=r:Y={h}:x={x}")),
                    (Some(_), None, _) => continue,
                    (None, Some(x), Some(y)) => (items[y as usize - 1].clone(), format!("t=r:x={x}:y={y}")),
                    _ => {
                        send(&tx, "t=r:x=1:X=1".into(), uri_list(&items).as_bytes());
                        continue;
                    }
                };
                let m = fs::symlink_metadata(&path).unwrap();
                if m.is_symlink() {
                    send(&tx, format!("{meta}:X=1"), fs::read_link(&path).unwrap().as_os_str().as_bytes());
                } else if m.is_dir() {
                    let v: Vec<PathBuf> = fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()).collect();
                    let mut names: Vec<&[u8]> = v.iter().map(|p| p.file_name().unwrap().as_bytes()).collect();
                    if evil {
                        names[0] = b"../../evil";
                    }
                    let list = names.join(&0);
                    dirs.push(v.clone());
                    send(&tx, format!("{meta}:X={}", dirs.len() - 1), &list);
                } else {
                    send(&tx, meta, &fs::read(&path).unwrap());
                }
            }
            Ok(())
        })
    }

    #[test]
    fn receive_from_other_machine() {
        let (d, items) = tree();
        let dest = d.path().join("dst");
        fs::create_dir(&dest).unwrap();
        for evil in [false, true] {
            let (tx, rx) = channel();
            let done = Arc::new(Mutex::new(None));
            let r = receive(1, &dest, &rx, terminal(items.clone(), tx, done.clone(), evil), &|n| n == ["a b%#.txt", "dir"], &|_| {});
            if evil {
                assert!(r.err().unwrap().to_string().contains("invalid name"));
                assert_eq!(fs::read_dir(&dest).unwrap().count(), 0, "после ошибки ничего не осталось");
                assert!(!d.path().join("evil").exists());
            } else {
                let s = r.unwrap().staging.unwrap();
                check(&s);
                fs::remove_dir_all(s).unwrap();
            }
            assert_eq!(*done.lock().unwrap(), Some(!evil as i64));
        }
        // отказ до начала: содержимое не запрошено, на диске пусто
        let (tx, rx) = channel();
        let done = Arc::new(Mutex::new(None));
        let r = receive(1, &dest, &rx, terminal(items, tx, done.clone(), false), &|_| false, &|n| assert!(n < 1000));
        assert_eq!(r.err().unwrap().to_string(), CANCELLED);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        assert_eq!(*done.lock().unwrap(), Some(0));
    }

    #[test]
    fn receive_local_and_missing() {
        let (d, items) = tree();
        for (list, ok) in [(uri_list(&items), true), ("file:///no/such\r\nhttp://x/y\r\n".into(), false)] {
            let (tx, rx) = channel();
            let sink: Sink = Box::new(move |b| {
                for p in packets(b).iter().filter(|p| p.get('o').is_none()) {
                    assert_eq!(p.num('x'), 2);
                    tx.send(Packet::parse(format!("t=r:x=2:m=1;{}", B64.encode(&list)).as_bytes()).unwrap()).unwrap();
                    tx.send(Packet::parse(b"t=r:x=2:m=0;").unwrap()).unwrap();
                }
                Ok(())
            });
            let r = receive(2, d.path(), &rx, sink, &|_| panic!("местные файлы не требуют вопроса"), &|_| {});
            assert_eq!(r.as_ref().is_ok(), ok);
            if let Ok(r) = r {
                assert!(r.staging.is_none());
                assert_eq!(r.items, items);
            }
        }
        // отмена: отправитель пакетов исчез
        let (tx, rx) = channel();
        drop(tx);
        assert!(receive(1, d.path(), &rx, Box::new(|_| Ok(())), &|_| true, &|_| {}).is_err());
    }

    /// Что отдали одному концу, то принимает другой: формат совпадает с точностью до `k` и `r`.
    #[test]
    fn serve_whole_tree() {
        let (d, items) = tree();
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        for n in 1..=2 {
            let l = log.clone();
            let mut sink: Sink = Box::new(move |b| {
                assert!(b.len() < 4096 + 64);
                l.lock().unwrap().extend_from_slice(b);
                Ok(())
            });
            serve(&items, n, &mut sink, &CancellationToken::new()).unwrap();
        }
        let mut dirs = std::collections::HashMap::new();
        for p in packets(&log.lock().unwrap()) {
            let at = match p.get('Y') {
                Some(h) => {
                    let (d, names): &(PathBuf, Vec<u8>) = &dirs[&(p.num('x'), h)];
                    d.join(OsString::from_vec(names.split(|b| *b == 0).nth(p.num('y') as usize - 1).unwrap().to_vec()))
                }
                None => out.join(items[p.num('x') as usize - 1].file_name().unwrap()),
            };
            let data = B64.decode(&p.data).unwrap();
            match p.num('X') {
                0 => File::options().append(true).create(true).open(at).unwrap().write_all(&data).unwrap(),
                1 if !data.is_empty() => std::os::unix::fs::symlink(OsString::from_vec(data), at).unwrap(),
                1 => {}
                h => {
                    let _ = fs::create_dir(&at);
                    dirs.entry((p.num('x'), h)).or_insert((at, vec![])).1.extend(data);
                }
            }
        }
        check(&out);
        // отмена: ошибка, отмена и закрытие последовательности, без данных
        let (c, l) = (CancellationToken::new(), Arc::new(Mutex::new(Vec::new())));
        c.cancel();
        let l2 = l.clone();
        let mut sink: Sink = Box::new(move |b| {
            l2.lock().unwrap().extend_from_slice(b);
            Ok(())
        });
        assert!(serve(&items, 1, &mut sink, &c).is_err());
        let v: Vec<_> = packets(&l.lock().unwrap()).iter().map(|p| (p.kind, p.get('y'), p.get('m'))).collect();
        assert_eq!(v, [('E', None, None), ('E', Some(-1), None), ('k', None, Some(0))]);
        assert!(serve(&items, 9, &mut (Box::new(|_: &[u8]| Ok(())) as Sink), &CancellationToken::new()).is_err());
    }

    #[test]
    fn uris_and_hmac() {
        for p in ["/a b/ё%#?.txt", "/x"] {
            assert_eq!(from_uri(&to_uri(Path::new(p))).unwrap(), Path::new(p));
        }
        assert_eq!(from_uri("file://host/a%20b/").unwrap(), Path::new("/a b"));
        assert_eq!(from_uri("file:///a%zz%").unwrap(), Path::new("/a%zz%"));
        assert_eq!(uri_index(b"text/plain text/uri-list "), Some(2));
        // контрольный пример HMAC-SHA256 из RFC 4231
        assert_eq!(hmac(b"Jefe", b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }
}
