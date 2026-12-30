//! Сетевые и облачные хранилища. Подключаются как обычный каталог, поэтому с ними работает вся программа.
//! Протоколы и облака — через rclone (один фоновый процесс, управление по локальному HTTP с одноразовым паролем),
//! NFS — системной командой mount.
use crate::{tr, trf};
use crate::lang::label;
use crate::places::{Place, Space};
use crate::proc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

// ---- виды подключений ----

pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub secret: bool,
    pub required: bool,
    /// Непусто — выбор из списка: значение и подпись.
    pub choice: &'static [(&'static str, &'static str)],
}

pub enum How {
    /// Тип хранилища в rclone.
    Rclone(&'static str),
    Nfs,
    /// Полный мастер rclone: остальные виды.
    Wizard,
}

pub struct Kind {
    pub title: &'static str,
    pub hint: &'static str,
    pub fields: &'static [Field],
    pub how: How,
}

const fn f(key: &'static str, label: &'static str) -> Field {
    Field { key, label, secret: false, required: false, choice: &[] }
}
const fn req(key: &'static str, label: &'static str) -> Field {
    Field { required: true, ..f(key, label) }
}
const fn pw(key: &'static str, label: &'static str) -> Field {
    Field { secret: true, ..f(key, label) }
}
const fn pwr(key: &'static str, label: &'static str) -> Field {
    Field { secret: true, required: true, ..f(key, label) }
}

const TOKEN: Field = f("token", "Токен");
const BROWSER: &str = "Enter — вход через браузер на этом компьютере. По SSH: на своём компьютере выполните \
     rclone authorize \"@\" и вставьте ответ в «Токен».";

pub const KINDS: &[Kind] = &[
    Kind {
        title: "S3 / MinIO",
        hint: "Без адреса — Amazon S3. MinIO и другие: https://сервер:9000. Без бакета видны все.",
        fields: &[
            f("endpoint", "Адрес"),
            req("access_key_id", "Ключ доступа"),
            pwr("secret_access_key", "Секретный ключ"),
            f("region", "Регион"),
            f("root", "Бакет"),
        ],
        how: How::Rclone("s3"),
    },
    Kind {
        title: "SMB — папки Windows, Samba, NAS",
        hint: "Без имени общей папки видны все. Гость: пользователь guest, пароль пустой.",
        fields: &[
            req("host", "Сервер"),
            f("root", "Общая папка"),
            f("user", "Пользователь"),
            pw("pass", "Пароль"),
            f("domain", "Домен"),
            f("port", "Порт"),
        ],
        how: How::Rclone("smb"),
    },
    Kind {
        title: "NFS",
        hint: "Монтирует система, поэтому могут понадобиться права администратора (sudo).",
        fields: &[req("host", "Сервер"), req("path", "Каталог"), f("options", "Параметры")],
        how: How::Nfs,
    },
    Kind {
        title: "SFTP (SSH)",
        hint: "Без пароля и ключа берутся ключи из ssh-agent.",
        fields: &[
            req("host", "Сервер"),
            f("user", "Пользователь"),
            pw("pass", "Пароль"),
            f("key_file", "Файл ключа"),
            pw("key_file_pass", "Пароль ключа"),
            f("root", "Каталог"),
            f("port", "Порт"),
        ],
        how: How::Rclone("sftp"),
    },
    Kind {
        title: "FTP / FTPS",
        hint: "Обычный FTP передаёт пароль открытым текстом, по возможности выбирайте шифрование.",
        fields: &[
            req("host", "Сервер"),
            f("user", "Пользователь"),
            pw("pass", "Пароль"),
            Field { choice: &[("explicit", "FTPS, явное"), ("implicit", "FTPS, неявное"), ("", "нет")], ..f("tls", "Шифрование") },
            f("root", "Каталог"),
            f("port", "Порт"),
        ],
        how: How::Rclone("ftp"),
    },
    Kind {
        title: "WebDAV, Nextcloud, ownCloud",
        hint: "Nextcloud: https://сервер/remote.php/dav/files/ИМЯ, лучше с паролем приложения.",
        fields: &[req("url", "Адрес"), f("user", "Пользователь"), pw("pass", "Пароль")],
        how: How::Rclone("webdav"),
    },
    Kind {
        title: "Google Drive",
        hint: "Общий ключ rclone Google отключает, нужен свой Client ID: rclone.org/drive/#making-your-own-client-id",
        fields: &[f("client_id", "Client ID"), pw("client_secret", "Client secret"), TOKEN],
        how: How::Rclone("drive"),
    },
    Kind {
        title: "OneDrive, SharePoint",
        hint: "Личный и рабочий. Для SharePoint укажите адрес сайта: https://фирма.sharepoint.com/sites/имя",
        fields: &[f("site", "Сайт"), TOKEN],
        how: How::Rclone("onedrive"),
    },
    Kind { title: "Dropbox", hint: BROWSER, fields: &[TOKEN], how: How::Rclone("dropbox") },
    Kind { title: "Яндекс Диск", hint: BROWSER, fields: &[TOKEN], how: How::Rclone("yandex") },
    Kind {
        title: "Облако Mail.ru",
        hint: "Нужен пароль для внешних приложений: Почта → Настройки → Безопасность.",
        fields: &[req("user", "Почта"), pwr("pass", "Пароль")],
        how: How::Rclone("mailru"),
    },
    Kind { title: "Box", hint: BROWSER, fields: &[TOKEN], how: How::Rclone("box") },
    Kind { title: "pCloud", hint: BROWSER, fields: &[TOKEN], how: How::Rclone("pcloud") },
    Kind {
        title: "MEGA",
        hint: "Код двухфакторного входа — только если он включён.",
        fields: &[req("user", "Почта"), pwr("pass", "Пароль"), f("2fa", "Код")],
        how: How::Rclone("mega"),
    },
    Kind {
        title: "Backblaze B2",
        hint: "Ключ приложения из раздела Application Keys.",
        fields: &[req("account", "Key ID"), pwr("key", "Ключ"), f("root", "Бакет")],
        how: How::Rclone("b2"),
    },
    Kind {
        title: "Azure Blob",
        hint: "Имя учётной записи хранения и её ключ доступа.",
        fields: &[req("account", "Аккаунт"), pwr("key", "Ключ"), f("root", "Контейнер")],
        how: How::Rclone("azureblob"),
    },
    Kind {
        title: "Другое: ещё десятки видов (мастер rclone, на английском)",
        hint: "",
        fields: &[],
        how: How::Wizard,
    },
];

impl Kind {
    pub fn hint(&self) -> String {
        match self.how {
            How::Rclone(t) => label(self.hint).replace('@', t),
            _ => label(self.hint).into(),
        }
    }
    /// Вход через браузер или токен.
    pub fn oauth(&self) -> bool {
        self.fields.iter().any(|f| f.key == "token")
    }
}

/// Имя подключения: оно же имя каталога, поэтому без разделителей и точек по краям.
pub fn valid_name(s: &str) -> bool {
    let ok = |c: char| c.is_alphanumeric() || " _-.+@".contains(c);
    !s.is_empty() && s.chars().count() <= 60 && s.chars().all(ok) && !s.starts_with(['-', ' ', '.']) && !s.ends_with([' ', '.'])
}

/// Поля формы → параметры rclone и ответы на его вопросы.
fn params(t: &str, v: &BTreeMap<String, String>) -> (Map<String, Value>, BTreeMap<&'static str, String>) {
    let get = |k: &str| v.get(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut p = Map::new();
    for (k, s) in v {
        if !["root", "token", "tls", "site"].contains(&k.as_str()) && !s.is_empty() {
            // пробелы по краям пароля могут быть его частью
            let secret = k.contains("pass") || k.contains("secret");
            p.insert(k.clone(), json!(if secret { s.as_str() } else { s.trim() }));
        }
    }
    let mut set = |k: &str, s: &str| {
        p.insert(k.into(), json!(s));
    };
    match t {
        "s3" if get("endpoint").is_some() => set("provider", "Other"),
        "s3" => {
            set("provider", "AWS");
            if get("region").is_none() {
                set("region", "us-east-1");
            }
        }
        "ftp" => match get("tls").as_deref() {
            Some("explicit") => set("explicit_tls", "true"),
            Some("implicit") => set("tls", "true"),
            _ => {}
        },
        "webdav" => {
            let url = get("url").unwrap_or_default();
            set("vendor", if url.contains("/remote.php/") { "nextcloud" } else { "other" });
        }
        "drive" => set("scope", "drive"),
        "sftp" => {
            if let Some(k) = get("key_file") {
                let k = crate::places::expand_home(&k);
                set("key_file", &k);
            }
        }
        _ => {}
    }
    let mut a = BTreeMap::new();
    let token = get("token");
    a.insert("config_is_local", if token.is_some() { "false" } else { "true" }.to_string());
    if let Some(t) = token {
        a.insert("config_token", t);
    }
    a.insert("config_shared_client_id", "true".into());
    if let Some(s) = get("site") {
        a.insert("config_type", "url".into());
        a.insert("config_site_url", s);
    }
    (p, a)
}

// ---- фоновый rclone ----

struct Daemon {
    child: Child,
    addr: String,
    auth: String,
    /// Адрес для входа, если браузер не открылся сам.
    link: Arc<Mutex<Option<String>>>,
}

/// Доступ к запущенному rclone; можно пользоваться из любого потока.
#[derive(Clone)]
struct Rc {
    addr: String,
    auth: String,
}

fn random() -> Res<String> {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn base64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

impl Daemon {
    fn start(bin: &Path) -> Res<Daemon> {
        let pass = random()?;
        let mut c = Command::new(bin);
        c.args(["rcd", "--rc-addr", "127.0.0.1:0", "--ask-password=false", "--log-level", "NOTICE"])
            .env("RCLONE_RC_USER", "easy-tui")
            .env("RCLONE_RC_PASS", &pass)
            .env_remove("RCLONE_RC_NO_AUTH")
            .env_remove("RCLONE_RC_HTPASSWD")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // Ctrl+C во внешней программе не должен задеть хранилища
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // без окна
        let mut child = c.spawn().map_err(|e| trf!("rclone не запустился: {e}", "rclone did not start: {e}"))?;
        let err = child.stderr.take().expect("stderr is piped");
        let link = Arc::new(Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel();
        let l = link.clone();
        std::thread::spawn(move || {
            for s in BufReader::new(err).lines().map_while(Result::ok) {
                let url = s.split_whitespace().find(|w| w.starts_with("http://127.0.0.1:"));
                match url {
                    Some(u) if s.contains("remote control") => {
                        let _ = tx.send(Ok(u.trim_start_matches("http://").trim_end_matches('/').to_string()));
                    }
                    Some(u) if u.contains("/auth?") => *l.lock().unwrap() = Some(u.to_string()),
                    _ if s.contains("CRITICAL") || s.contains("Failed") => {
                        let _ = tx.send(Err(s));
                    }
                    _ => {}
                }
            }
        });
        let addr = match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(a)) => a,
            r => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match r {
                    Ok(Err(e)) => format!("rclone: {e}"),
                    _ => tr!("rclone не ответил", "rclone did not respond").into(),
                });
            }
        };
        Ok(Daemon { child, addr, auth: base64(&format!("easy-tui:{pass}")), link })
    }
    fn rc(&self) -> Rc {
        Rc { addr: self.addr.clone(), auth: self.auth.clone() }
    }
}

impl Rc {
    fn call(&self, path: &str, body: Value, timeout: Duration) -> Res<Value> {
        let net = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => tr!("хранилище не ответило вовремя", "the storage did not respond in time").to_string(),
            _ => trf!("связь с rclone: {e}", "connection to rclone: {e}"),
        };
        let mut s = TcpStream::connect(&self.addr).map_err(net)?;
        s.set_read_timeout(Some(timeout)).map_err(net)?;
        let body = body.to_string();
        // HTTP/1.0: ответ приходит целиком до закрытия соединения
        let head = format!(
            "POST /{path} HTTP/1.0\r\nAuthorization: Basic {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            self.auth,
            body.len()
        );
        s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.as_bytes())).map_err(net)?;
        let mut v = Vec::new();
        s.read_to_end(&mut v).map_err(net)?;
        let at = v.windows(4).position(|w| w == b"\r\n\r\n").ok_or(tr!("rclone: непонятный ответ", "rclone: unexpected response"))?;
        let ok = v.split(|b| *b == b' ').nth(1) == Some(b"200");
        let j: Value = serde_json::from_slice(&v[at + 4..]).map_err(|e| format!("rclone: {e}"))?;
        if ok {
            return Ok(j);
        }
        Err(explain(j["error"].as_str().unwrap_or(tr!("неизвестная ошибка", "unknown error"))))
    }
}

/// Частые ошибки — по-русски и с советом, остальные как есть.
fn explain(e: &str) -> String {
    let l = e.to_lowercase();
    let has = |v: &[&str]| v.iter().any(|x| l.contains(x));
    let s = if has(&["winfsp"]) {
        tr!("нужен WinFsp: winget install WinFsp.WinFsp, затем перезапустите easy-tui", "WinFsp is required: winget install WinFsp.WinFsp, then restart easy-tui")
    } else if has(&["fusermount", "/dev/fuse", "failed to mount fuse", "cgofuse"]) {
        tr!("не удалось подключить каталог: нужен FUSE (Linux: пакет fuse3; FreeBSD: kldload fusefs)", "could not mount the folder: FUSE is required (Linux: fuse3 package; FreeBSD: kldload fusefs)")
    } else if has(&["invalidaccesskeyid", "signaturedoesnotmatch", "logon", "unable to authenticate", "530 ", "401", "unauthorized", "login incorrect"]) {
        tr!("сервер не принял имя, ключ или пароль", "the server rejected the user name, key or password")
    } else if has(&["accessdenied", "access is denied", "permission denied", "403"]) {
        tr!("сервер отказал в доступе", "the server denied access")
    } else if has(&["no such host", "server misbehaving"]) {
        tr!("сервер с таким адресом не найден", "no server found at this address")
    } else if has(&["connection refused"]) {
        tr!("сервер не принимает соединение: проверьте адрес и порт", "the server refused the connection: check the address and port")
    } else if has(&["i/o timeout", "deadline exceeded", "no route to host", "network is unreachable"]) {
        tr!("сервер не отвечает", "the server does not respond")
    } else if has(&["certificate"]) {
        tr!("сертификат сервера не прошёл проверку", "the server certificate could not be verified")
    } else {
        return e.chars().take(300).collect();
    };
    let tail: String = e.rsplit(": ").next().unwrap_or("").chars().take(120).collect();
    format!("{s} ({tail})")
}

// ---- сохранённые подключения ----

/// Только то, чего нет в настройках rclone.
#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
struct Saved {
    /// С какого каталога открывать подключение rclone: бакет, общая папка.
    roots: BTreeMap<String, String>,
    nfs: BTreeMap<String, Nfs>,
}

#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Nfs {
    pub host: String,
    pub path: String,
    pub options: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub kind: String,
    pub nfs: bool,
    pub mounted: bool,
}

/// Что делать дальше с NFS: команда, которой нужны права.
pub struct NfsCommand {
    pub argv: Vec<String>,
    pub dir: PathBuf,
    pub sudo: bool,
}

#[derive(Clone)]
struct Mount {
    dir: PathBuf,
    fs: String,
    /// Тип хранилища в rclone.
    kind: String,
    uploads: u64,
    failed: u64,
    /// Файлы, которые не выгружаются с нескольких попыток.
    stuck: Vec<String>,
}

/// С какой попытки считать, что файл застрял, а не просто моргнула сеть: это примерно через минуту.
const STUCK_AFTER: u64 = 5;

/// Каталоги подключённых хранилищ, в корне которых бывают только бакеты.
static BUCKETS_ONLY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Почему сюда нельзя положить файл. Без этого он навсегда остался бы в очереди выгрузки.
pub fn refuses_files(dir: &Path) -> Option<&'static str> {
    BUCKETS_ONLY.lock().unwrap().iter().any(|p| p == dir).then(|| {
        tr!("в корне S3 лежат только бакеты: зайдите в бакет и вставьте туда", "the top level of S3 holds only buckets: open a bucket and paste there")
    })
}

fn apply_limit(rc: &Rc, rate: u64) {
    let v = if rate == 0 { "off".to_string() } else { format!("{rate}B") };
    let _ = rc.call("core/bwlimit", json!({"rate": v}), Duration::from_secs(5));
}

/// Застрявшие файлы из ответа `vfs/queue`.
fn stuck(j: &Value) -> Vec<String> {
    let list = j["queue"].as_array().into_iter().flatten();
    list.filter(|x| x["tries"].as_u64() >= Some(STUCK_AFTER)).filter_map(|x| x["name"].as_str().map(String::from)).collect()
}

pub struct Storage {
    file: PathBuf,
    /// Путь к rclone из настроек; пусто — поиск в PATH.
    bin: String,
    daemon: Mutex<Option<Daemon>>,
    /// Отдельный процесс на время создания: вход через браузер можно прервать, не задев подключённое.
    maker: Mutex<Option<Daemon>>,
    mounts: Mutex<BTreeMap<String, Mount>>,
    /// Вид и место подключённых хранилищ; спрашивать их можно долго.
    sizes: Mutex<BTreeMap<PathBuf, Size>>,
    measuring: Mutex<()>,
    /// Лимит скорости для всех облаков, 0 — нет.
    limit: AtomicU64,
}

#[derive(Clone)]
struct Size {
    kind: String,
    space: Space,
    at: Instant,
}

/// Как часто спрашивать хранилище о свободном месте.
const SIZE_EVERY: Duration = Duration::from_secs(60);

/// Короткое имя вида хранилища для боковой панели.
fn short(kind: &str) -> &str {
    match kind {
        "smb" => "SMB",
        "s3" => "S3",
        "sftp" => "SFTP",
        "ftp" => "FTP",
        "webdav" => "WebDAV",
        "drive" => "Drive",
        "onedrive" => "OneDrive",
        "dropbox" => "Dropbox",
        "google cloud storage" => "GCS",
        "azureblob" => "Azure",
        "b2" => "B2",
        "yandex" => "Yandex",
        "mailru" => "Mail.ru",
        "mega" => "MEGA",
        "nfs" => "NFS",
        k => k,
    }
}

/// Объектные хранилища растут без предела.
fn no_limit(kind: &str) -> bool {
    matches!(kind, "s3" | "google cloud storage" | "azureblob" | "b2" | "swift" | "oracleobjectstorage" | "qingstor" | "storj")
}

/// Ответ `operations/about`: любого из чисел может не быть.
fn about(j: &Value) -> Space {
    let n = |k: &str| j[k].as_u64();
    match (n("used"), n("free"), n("total")) {
        (used, free, Some(total)) if total > 0 && (used.is_some() || free.is_some()) => {
            let used = used.unwrap_or_else(|| total.saturating_sub(free.unwrap_or(0)));
            Space::Known { used, free: free.unwrap_or_else(|| total.saturating_sub(used)), total }
        }
        (Some(used), Some(free), _) => Space::Known { used, free, total: used.saturating_add(free) },
        (Some(used), ..) => Space::Used(used),
        _ => Space::Unknown,
    }
}

/// Где появляются хранилища. Каталог внутри домашнего: в Ubuntu AppArmor разрешает FUSE только там.
pub fn root() -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(|| crate::places::home().join(".cache"));
    base.join("easy-tui").join("mnt")
}

/// Путь внутри хранилища: чтение идёт по сети, корзины нет.
pub fn is_remote(p: &Path) -> bool {
    p.starts_with(root()) && p != root()
}

/// Каталог — точка монтирования (или остаток оборванной).
#[cfg(unix)]
fn mounted_at(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (p.metadata(), p.parent().map(|x| x.metadata())) {
        (Ok(a), Some(Ok(b))) => a.dev() != b.dev(),
        (Err(e), _) => e.raw_os_error() == Some(libc::ENOTCONN) || e.raw_os_error() == Some(libc::EIO),
        _ => false,
    }
}
#[cfg(not(unix))]
fn mounted_at(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

fn mounted_dirs() -> Vec<PathBuf> {
    root().read_dir().into_iter().flatten().flatten().map(|e| e.path()).filter(|p| mounted_at(p)).collect()
}

pub fn is_mounted(p: &Path) -> bool {
    mounted_at(p)
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl Storage {
    pub fn new(config_dir: &Path, bin: &str) -> Storage {
        Storage { file: config_dir.join("storage.toml"), bin: bin.into(), daemon: Default::default(), maker: Default::default(), mounts: Default::default(), sizes: Default::default(), measuring: Default::default(), limit: AtomicU64::new(0) }
    }

    pub fn rclone(&self) -> Res<PathBuf> {
        proc::first(&self.bin, &["rclone"]).ok_or_else(|| {
            let how = if cfg!(windows) {
                "winget install Rclone.Rclone"
            } else if cfg!(target_os = "macos") {
                "brew install rclone"
            } else {
                tr!("установите пакет rclone или скачайте с rclone.org", "install the rclone package or download it from rclone.org")
            };
            trf!("нужен rclone: {how}", "rclone is required: {how}")
        })
    }

    fn rc(&self) -> Res<Rc> {
        let bin = self.rclone()?;
        let mut d = self.daemon.lock().unwrap();
        if let Some(x) = d.as_mut() {
            if matches!(x.child.try_wait(), Ok(None)) {
                return Ok(x.rc());
            }
            self.mounts.lock().unwrap().retain(|_, m| m.fs.is_empty());
        }
        let n = Daemon::start(&bin)?;
        let rc = n.rc();
        *d = Some(n);
        apply_limit(&rc, self.limit.load(Relaxed));
        Ok(rc)
    }

    fn saved(&self) -> Res<Saved> {
        match std::fs::read_to_string(&self.file) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", self.file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
            Err(e) => Err(format!("{}: {e}", self.file.display())),
        }
    }

    fn save(&self, s: &Saved) -> Res<()> {
        let text = toml::to_string(s).map_err(|e| e.to_string())?;
        crate::config::write_atomic(&self.file, &text).map_err(|e| format!("{e:#}"))
    }

    /// Сохранённые подключения, включая настроенные в самом rclone. Второе значение — почему список неполный.
    pub fn list(&self) -> Res<(Vec<Item>, Option<String>)> {
        let saved = self.saved()?;
        let mut v: Vec<Item> = saved
            .nfs
            .keys()
            .map(|n| Item { name: n.clone(), kind: "nfs".into(), nfs: true, mounted: mounted_at(&root().join(n)) })
            .collect();
        let note = match self.rc().and_then(|rc| rc.call("config/dump", json!({}), Duration::from_secs(15))) {
            Ok(j) => {
                for (name, o) in j.as_object().into_iter().flatten() {
                    let kind = o["type"].as_str().unwrap_or("?").to_string();
                    let mounted = mounted_at(&root().join(name));
                    v.push(Item { name: name.clone(), kind, nfs: false, mounted });
                }
                None
            }
            Err(e) => Some(e),
        };
        v.sort_by_key(|i| (!i.mounted, i.name.to_lowercase()));
        Ok((v, note))
    }

    /// Ссылка для входа в облако, пока rclone её ждёт.
    pub fn link(&self) -> Option<String> {
        self.maker.try_lock().ok()?.as_ref()?.link.lock().unwrap().clone()
    }

    /// Создаёт подключение и проверяет его. Не вышло — следов не остаётся.
    pub fn create(&self, name: &str, k: &Kind, v: &BTreeMap<String, String>) -> Res<()> {
        if !valid_name(name) {
            return Err(tr!("имя: буквы, цифры, пробел и знаки _ - . + @", "name: letters, digits, spaces and _ - . + @").into());
        }
        if let Some(f) = k.fields.iter().find(|f| f.required && v.get(f.key).is_none_or(|s| s.trim().is_empty())) {
            return Err(trf!("заполните поле «{}»", "fill in “{}”", label(f.label)));
        }
        let mut saved = self.saved()?;
        if saved.nfs.contains_key(name) {
            return Err(tr!("такое имя уже занято", "this name is already taken").into());
        }
        let t = match k.how {
            How::Rclone(t) => t,
            How::Nfs => {
                let g = |k: &str| v.get(k).map(|s| s.trim().to_string()).unwrap_or_default();
                let n = Nfs { host: g("host"), path: g("path"), options: g("options") };
                if n.host.starts_with('-') || n.options.starts_with('-') || !n.path.starts_with('/') {
                    return Err(tr!("каталог NFS начинается с /", "an NFS path starts with /").into());
                }
                saved.nfs.insert(name.into(), n);
                return self.save(&saved);
            }
            How::Wizard => return Ok(()),
        };
        self.cancel();
        let d = Daemon::start(&self.rclone()?)?;
        let rc = d.rc();
        *self.maker.lock().unwrap() = Some(d);
        let r = self.create_with(&rc, name, t, v, &mut saved);
        self.cancel();
        r
    }

    fn create_with(&self, rc: &Rc, name: &str, t: &str, v: &BTreeMap<String, String>, saved: &mut Saved) -> Res<()> {
        let short = Duration::from_secs(20);
        let old = rc.call("config/listremotes", json!({}), short)?;
        if old["remotes"].as_array().is_some_and(|r| r.iter().any(|x| x == name)) {
            return Err(tr!("такое имя уже занято", "this name is already taken").into());
        }
        let (mut p, answers) = params(t, v);
        if t == "sftp" {
            known_host(&mut p);
        }
        let root = v.get("root").map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty());
        let r = self.talk(rc, name, t, p, &answers).and_then(|_| {
            let fs = format!("{name}:{}", root.as_deref().unwrap_or(""));
            let q = json!({"fs": fs, "remote": "", "opt": {"noModTime": true, "noMimeType": true},
                "_config": {"LowLevelRetries": 1, "Retries": 1, "ConnectTimeout": 10_000_000_000u64}});
            rc.call("operations/list", q, Duration::from_secs(60)).map(|_| ())
        });
        if let Err(e) = r {
            // прерванный вход завершает и сам процесс, поэтому через основной
            let _ = self.rc().and_then(|rc| rc.call("config/delete", json!({"name": name}), short));
            return Err(e);
        }
        if let Some(r) = root {
            saved.roots.insert(name.into(), r);
            self.save(saved)?;
        }
        Ok(())
    }

    /// Диалог настройки rclone: на его вопросы отвечаем из формы или соглашаемся с предложенным.
    fn talk(&self, rc: &Rc, name: &str, t: &str, p: Map<String, Value>, answers: &BTreeMap<&str, String>) -> Res<()> {
        // вход в браузере может занять минуты
        let long = Duration::from_secs(300);
        let mut r = rc.call(
            "config/create",
            json!({"name": name, "type": t, "parameters": p, "opt": {"obscure": true, "nonInteractive": true}}),
            long,
        )?;
        for _ in 0..40 {
            if let Some(e) = r["Error"].as_str().filter(|e| !e.is_empty()) {
                return Err(explain(e));
            }
            let state = r["State"].as_str().unwrap_or("").to_string();
            if state.is_empty() {
                return Ok(());
            }
            let o = &r["Option"];
            let q = o["Name"].as_str().unwrap_or("");
            let a = answers.get(q).cloned().or_else(|| {
                let d = o["DefaultStr"].as_str().filter(|s| !s.is_empty());
                d.or_else(|| o["Examples"][0]["Value"].as_str()).map(String::from)
            });
            r = rc.call(
                "config/update",
                json!({"name": name, "parameters": {},
                    "opt": {"continue": true, "nonInteractive": true, "state": state, "result": a.unwrap_or_default()}}),
                long,
            )?;
        }
        Err(tr!("rclone задаёт слишком много вопросов, воспользуйтесь пунктом «Другое»", "rclone asks too many questions, use “Other” instead").into())
    }

    /// Прервать создание подключения.
    pub fn cancel(&self) {
        if let Some(mut d) = self.maker.lock().unwrap().take() {
            let _ = d.child.kill();
            let _ = d.child.wait();
        }
    }

    /// Готовит каталог: пустой и не занятый остатком прошлого запуска. `true` — хранилище уже подключено.
    fn prepare(&self, name: &str) -> Res<(PathBuf, bool)> {
        let dir = root().join(name);
        let io = |e: std::io::Error| format!("{}: {e}", dir.display());
        std::fs::create_dir_all(root()).map_err(io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(root(), PermissionsExt::from_mode(0o700));
        }
        if mounted_at(&dir) {
            if dir.read_dir().is_ok() {
                return Ok((dir, true));
            }
            force_unmount(&dir);
        }
        if cfg!(windows) {
            // WinFsp создаёт каталог сам
            let _ = std::fs::remove_dir(&dir);
        } else {
            std::fs::create_dir_all(&dir).map_err(io)?;
            if dir.read_dir().map_err(io)?.next().is_some() {
                return Err(trf!("каталог {} не пуст", "folder {} is not empty", dir.display()));
            }
        }
        Ok((dir, false))
    }

    /// Подключает хранилище rclone и возвращает его каталог.
    pub fn connect(&self, name: &str) -> Res<PathBuf> {
        if !valid_name(name) {
            return Err(tr!("имя этого подключения не годится для каталога, переименуйте его в rclone config", "this name cannot be used for a folder, rename the connection with rclone config").into());
        }
        let (dir, ready) = self.prepare(name)?;
        if ready {
            return Ok(dir);
        }
        let rc = self.rc()?;
        let types = rc.call("mount/types", json!({}), Duration::from_secs(10))?;
        let has = |t: &str| types["mountTypes"].as_array().is_some_and(|v| v.iter().any(|x| x == t));
        // macFUSE на маке обычно нет, а nfsmount обходится без него
        let kind = if cfg!(target_os = "macos") && has("nfsmount") { "nfsmount" } else { "" };
        let fs = format!("{name}:{}", self.saved()?.roots.get(name).map_or("", |s| s));
        let sec = |n: u64| n * 1_000_000_000;
        let q = json!({
            "fs": fs, "mountPoint": dir, "mountType": kind,
            "vfsOpt": {"CacheMode": 3, "WriteBack": sec(1), "DirCacheTime": sec(15), "CacheMaxAge": sec(86400),
                "CacheMaxSize": 10u64 << 30},
            "mountOpt": {"DeviceName": name, "VolumeName": name},
        });
        let r = rc.call("mount/mount", q, Duration::from_secs(60));
        if let Err(e) = r {
            let _ = std::fs::remove_dir(&dir);
            return Err(e);
        }
        let j = rc.call("config/get", json!({"name": name}), Duration::from_secs(10)).unwrap_or_default();
        let kind = j["type"].as_str().unwrap_or("").to_string();
        if no_limit(&kind) && fs.ends_with(':') {
            BUCKETS_ONLY.lock().unwrap().push(dir.clone());
        }
        self.mounts.lock().unwrap().insert(name.into(), Mount { dir: dir.clone(), fs, kind, uploads: 0, failed: 0, stuck: vec![] });
        Ok(dir)
    }

    pub fn nfs_connect(&self, name: &str) -> Res<Option<NfsCommand>> {
        if cfg!(windows) {
            return Err(tr!("NFS в Windows подключайте как сетевой диск: компонент «Клиент для NFS»", "on Windows, map NFS as a network drive with the “Client for NFS” feature").into());
        }
        let n = self.saved()?.nfs.get(name).cloned().ok_or(tr!("нет такого подключения", "no such connection"))?;
        let (dir, ready) = self.prepare(name)?;
        if ready {
            return Ok(None);
        }
        if cfg!(target_os = "linux") && !["/sbin/mount.nfs", "/usr/sbin/mount.nfs"].iter().any(|p| Path::new(p).exists()) {
            return Err(tr!("нужен клиент NFS: пакет nfs-common (Debian, Ubuntu) или nfs-utils (Fedora, Alpine)", "an NFS client is required: nfs-common (Debian, Ubuntu) or nfs-utils (Fedora, Alpine)").into());
        }
        let mut opt = match (n.options.as_str(), std::env::consts::OS) {
            ("", "macos") => "resvport,soft".to_string(),
            // пропавший сервер не должен вешать программу навсегда
            ("", "linux") => "soft,timeo=100,retrans=3".into(),
            ("", _) => "soft".into(),
            (o, _) => o.into(),
        };
        opt.retain(|c| !c.is_whitespace());
        let mut argv = args(&["mount", "-t", "nfs", "-o", &opt]);
        let host = if n.host.contains(':') && !n.host.starts_with('[') { format!("[{}]", n.host) } else { n.host };
        argv.push(format!("{host}:{}", n.path));
        argv.push(dir.display().to_string());
        Ok(Some(privileged(argv, dir)))
    }

    /// Отключает. Для NFS возвращает команду. `force` — не ждать выгрузки: она продолжится при следующем подключении.
    pub fn disconnect(&self, name: &str, nfs: bool, force: bool) -> Res<Option<NfsCommand>> {
        let dir = root().join(name);
        if nfs {
            let c = privileged(args(&["umount", &dir.display().to_string()]), dir);
            return Ok(Some(c));
        }
        self.poll();
        let Some(m) = self.mounts.lock().unwrap().get(name).cloned() else {
            // другое окно или остаток аварийно закрытого
            if !force {
                return Err(tr!("подключено другим окном easy-tui. Нажмите x ещё раз, чтобы отключить и там", "connected by another easy-tui window. Press x again to disconnect it there too").into());
            }
            force_unmount(&dir);
            if mounted_at(&dir) {
                return Err(tr!("не отключилось: каталог занят", "not disconnected: the folder is in use").into());
            }
            let _ = std::fs::remove_dir(&dir);
            return Ok(None);
        };
        if m.uploads > 0 && !force {
            return Err(trf!("ещё выгружаются файлы: {}. Нажмите x ещё раз, чтобы не ждать", "files still uploading: {}. Press x again to disconnect anyway", m.uploads));
        }
        self.unmount(&m)?;
        self.mounts.lock().unwrap().remove(name);
        Ok(None)
    }

    fn unmount(&self, m: &Mount) -> Res<()> {
        let rc = self.daemon.lock().unwrap().as_ref().map(|d| d.rc()).ok_or(tr!("rclone уже завершён", "rclone has already exited"))?;
        let r = rc.call("mount/unmount", json!({"mountPoint": m.dir}), Duration::from_secs(20));
        if r.is_err() && mounted_at(&m.dir) {
            return Err(tr!("каталог занят: закройте в нём файлы и терминалы", "the folder is in use: close its files and terminals").into());
        }
        let _ = std::fs::remove_dir(&m.dir);
        BUCKETS_ONLY.lock().unwrap().retain(|p| *p != m.dir);
        Ok(())
    }

    /// Удаляет сохранённое подключение, файлы на сервере не трогает.
    pub fn forget(&self, name: &str, nfs: bool) -> Res<()> {
        if mounted_at(&root().join(name)) {
            return Err(tr!("сначала отключите: x", "disconnect it first: x").into());
        }
        let mut s = self.saved()?;
        if nfs {
            s.nfs.remove(name);
        } else {
            self.rc()?.call("config/delete", json!({"name": name}), Duration::from_secs(15))?;
            s.roots.remove(name);
        }
        self.save(&s)
    }

    /// Обновляет счётчики выгрузки. Вызывать не из потока интерфейса.
    pub fn poll(&self) {
        let rc = match self.daemon.lock().unwrap().as_ref() {
            Some(d) => d.rc(),
            None => return,
        };
        let list: Vec<(String, String)> =
            self.mounts.lock().unwrap().iter().map(|(n, m)| (n.clone(), m.fs.clone())).collect();
        for (name, fs) in list {
            let Ok(j) = rc.call("vfs/stats", json!({"fs": fs}), Duration::from_secs(5)) else { continue };
            let n = |k: &str| j["diskCache"][k].as_u64().unwrap_or(0);
            let queue = if n("uploadsQueued") > 0 { rc.call("vfs/queue", json!({"fs": fs}), Duration::from_secs(5)).unwrap_or_default() } else { Value::Null };
            if let Some(m) = self.mounts.lock().unwrap().get_mut(&name) {
                m.uploads = n("uploadsInProgress") + n("uploadsQueued");
                m.failed = n("erroredFiles");
                m.stuck = stuck(&queue);
            }
        }
    }

    /// Файлов ждёт выгрузки во всех хранилищах.
    pub fn uploads(&self) -> u64 {
        self.mounts.lock().unwrap().values().map(|m| m.uploads).sum()
    }

    /// Сколько файлов ещё выгружается и сколько не получается выгрузить.
    pub fn progress(&self) -> (u64, u64) {
        self.mounts.lock().unwrap().values().fold((0, 0), |(going, bad), m| {
            let stuck = m.stuck.len() as u64;
            (going + m.uploads.saturating_sub(stuck), bad + m.failed.max(stuck))
        })
    }

    /// Путь внутри облака, куда файлы ещё выгружаются после копирования.
    pub fn is_cloud(&self, p: &Path) -> bool {
        self.mounts.lock().unwrap().values().any(|m| p.starts_with(&m.dir))
    }

    /// Лимит скорости обмена со всеми облаками, байт в секунду. Вызывать не из потока интерфейса.
    pub fn set_limit(&self, rate: u64) {
        self.limit.store(rate, Relaxed);
        let rc = self.daemon.lock().unwrap().as_ref().map(|d| d.rc());
        if let Some(rc) = rc {
            apply_limit(&rc, self.limit.load(Relaxed));
        }
    }

    pub fn busy(&self) -> bool {
        !self.mounts.lock().unwrap().is_empty()
    }

    /// Узнаёт вид и место там, где пора. Может ждать сеть. `true` — появились новые данные.
    pub fn measure(&self) -> bool {
        let Ok(_one) = self.measuring.try_lock() else { return false };
        let dirs = mounted_dirs();
        self.sizes.lock().unwrap().retain(|p, _| dirs.contains(p));
        let mut fresh = false;
        for dir in dirs {
            let old = self.sizes.lock().unwrap().get(&dir).cloned();
            if old.as_ref().is_some_and(|s| s.at.elapsed() < SIZE_EVERY) {
                continue;
            }
            let (kind, space) = self.ask(&dir, old.as_ref());
            fresh |= old.is_none_or(|o| o.kind != kind || o.space != space);
            self.sizes.lock().unwrap().insert(dir, Size { kind, space, at: Instant::now() });
        }
        fresh
    }

    fn ask(&self, dir: &Path, old: Option<&Size>) -> (String, Space) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let own = self.mounts.lock().unwrap().get(&name).cloned();
        let rc = self.daemon.lock().unwrap().as_ref().map(|d| d.rc());
        let (Some(m), Some(rc)) = (own, rc) else {
            let nfs = self.saved().is_ok_and(|s| s.nfs.contains_key(&name));
            // подключено другим окном: неизвестный размер rclone изображает петабайтом
            let real = |s: &Space| !matches!(s, Space::Known { total, .. } if !nfs && *total >= 1 << 50);
            return (if nfs { "NFS".into() } else { String::new() }, crate::places::measure(dir).filter(real).unwrap_or_default());
        };
        let space = if no_limit(&m.kind) {
            Space::NoLimit
        } else {
            // сеть моргнула — прежние числа лучше, чем никаких
            let was = old.map_or(Space::Unknown, |o| o.space);
            rc.call("operations/about", json!({"fs": m.fs}), Duration::from_secs(20)).map_or(was, |j| about(&j))
        };
        (m.kind, space)
    }

    /// Для боковой панели: подключённые хранилища, в том числе NFS и другого окна.
    pub fn places(&self) -> Vec<Place> {
        let sizes = self.sizes.lock().unwrap().clone();
        let mut v: Vec<Place> = mounted_dirs()
            .into_iter()
            .map(|p| {
                let (kind, space) = sizes.get(&p).map_or((String::new(), Space::Wait), |s| (short(&s.kind).into(), s.space));
                Place { name: p.file_name().unwrap_or_default().to_string_lossy().into_owned(), path: p, kind, space, problem: None }
            })
            .collect();
        for p in &mut v {
            if let Some(m) = self.mounts.lock().unwrap().get(&p.name) {
                if let Some(f) = m.stuck.first() {
                    let more = if m.stuck.len() > 1 { trf!(" и ещё {}", " and {} more", m.stuck.len() - 1) } else { String::new() };
                    let why = if !f.contains('/') && refuses_files(&m.dir).is_some() {
                        tr!("в корне S3 файлы не хранятся: перенесите его в бакет или удалите", "S3 cannot keep files at the top level: move it to a bucket or delete it")
                    } else {
                        tr!("проверьте имя файла, права и место в хранилище", "check the file name, your permissions and free space")
                    };
                    p.problem = Some(trf!("{}: не выгружается «{f}»{more}; {why}", "{}: cannot upload “{f}”{more}; {why}", p.name));
                }
                let going = m.uploads.saturating_sub(m.stuck.len() as u64);
                let bad = m.failed.max(m.stuck.len() as u64);
                if going > 0 {
                    p.name = format!("{} ↑{going}", p.name);
                }
                if bad > 0 {
                    p.name = format!("{} !{bad}", p.name);
                }
            }
        }
        v.sort_by(|a, b| a.path.cmp(&b.path));
        v
    }

    /// Выход из программы: отключает всё своё и завершает rclone. NFS остаётся, им распоряжается система.
    pub fn shutdown(&self) {
        self.cancel();
        let list: Vec<Mount> = std::mem::take(&mut *self.mounts.lock().unwrap()).into_values().collect();
        for m in &list {
            if self.unmount(m).is_err() {
                force_unmount(&m.dir);
                let _ = std::fs::remove_dir(&m.dir);
            }
        }
        let Some(mut d) = self.daemon.lock().unwrap().take() else { return };
        let _ = d.rc().call("core/quit", json!({}), Duration::from_secs(2));
        let until = Instant::now() + Duration::from_secs(3);
        while matches!(d.child.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = d.child.kill();
        let _ = d.child.wait();
    }
}

fn privileged(mut argv: Vec<String>, dir: PathBuf) -> NfsCommand {
    // SAFETY: geteuid не имеет условий
    #[cfg(unix)]
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = true;
    if !root {
        let su = if proc::which("sudo").is_some() { "sudo" } else { "doas" };
        argv.insert(0, su.into());
    }
    NfsCommand { argv, dir, sudo: !root }
}

/// Остаток аварийно закрытого easy-tui или занятый каталог: отцепляем, не дожидаясь.
fn force_unmount(dir: &Path) {
    let d = dir.display().to_string();
    let tries: &[&[&str]] = &[&["fusermount3", "-uz", &d], &["fusermount", "-uz", &d], &["umount", "-f", &d]];
    for t in tries {
        let ok = Command::new(t[0]).args(&t[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if ok.is_ok_and(|s| s.success()) {
            return;
        }
    }
}

/// Ключ сервера, уже известный ssh, проверяется и здесь.
fn known_host(p: &mut Map<String, Value>) {
    let host = p.get("host").and_then(|h| h.as_str()).unwrap_or("").to_string();
    let at = match p.get("port").and_then(|h| h.as_str()) {
        Some(n) if n != "22" => format!("[{host}]:{n}"),
        _ => host.clone(),
    };
    let file = crate::places::home().join(".ssh").join("known_hosts");
    if host.starts_with('-') || !file.is_file() {
        return;
    }
    let ok = Command::new("ssh-keygen").arg("-F").arg(at).arg("-f").arg(&file).stdin(Stdio::null()).output();
    if ok.is_ok_and(|o| o.status.success() && !o.stdout.is_empty()) {
        p.insert("known_hosts_file".into(), json!(file));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(v: &[(&str, &str)]) -> BTreeMap<String, String> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn finds_stuck_uploads() {
        let j = json!({"queue": [
            {"name": ".DS_Store", "tries": 9, "uploading": false},
            {"name": "b/new.bin", "tries": 0, "uploading": true},
            {"name": "b/slow net", "tries": 2, "uploading": false},
        ]});
        assert_eq!(stuck(&j), [".DS_Store"]);
        assert!(stuck(&Value::Null).is_empty() && refuses_files(Path::new("/x")).is_none());
    }

    #[test]
    fn limit_reaches_rclone() {
        let d = tempfile::tempdir().unwrap();
        let s = Storage::new(d.path(), "");
        if s.rclone().is_err() {
            return;
        }
        let now = |s: &Storage| s.rc().unwrap().call("core/bwlimit", json!({}), Duration::from_secs(5)).unwrap()["bytesPerSecond"].as_i64();
        s.set_limit(5 << 20); // rclone ещё не запущен
        assert_eq!(now(&s), Some(5 << 20));
        s.set_limit(1_500_000);
        assert_eq!(now(&s), Some(1_500_000));
        s.set_limit(0);
        assert_eq!(now(&s), Some(-1));
        s.shutdown();
    }

    #[test]
    fn understands_about() {
        let known = |used, free, total| Space::Known { used, free, total };
        for (j, want) in [
            (json!({"total": 100, "used": 30, "free": 70}), known(30, 70, 100)),
            (json!({"total": 100, "free": 60}), known(40, 60, 100)),
            (json!({"total": 100, "used": 30, "trashed": 5}), known(30, 70, 100)),
            (json!({"used": 30, "free": 10}), known(30, 10, 40)),
            (json!({"used": 30}), Space::Used(30)),
            (json!({"total": 100}), Space::Unknown),
            (json!({}), Space::Unknown),
        ] {
            assert_eq!(about(&j), want, "{j}");
        }
    }

    #[test]
    fn encodes_auth() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("easy:p", "ZWFzeTpw")] {
            assert_eq!(base64(a), b);
        }
    }

    #[test]
    fn names() {
        for s in ["nas", "Мой диск", "a.b-c_1@x"] {
            assert!(valid_name(s), "{s}");
        }
        for s in ["", "..", ".x", "a/b", "a:b", "-x", "a\\b", "x ", "a\nb"] {
            assert!(!valid_name(s), "{s}");
        }
    }

    #[test]
    fn form_to_rclone() {
        let (p, _) = params("s3", &map(&[("endpoint", " https://m:9000 "), ("secret_access_key", " s "), ("root", "b")]));
        assert_eq!((&p["provider"], &p["endpoint"], &p["secret_access_key"]), (&json!("Other"), &json!("https://m:9000"), &json!(" s ")));
        assert!(!p.contains_key("root"));
        let (p, _) = params("s3", &map(&[("endpoint", "")]));
        assert_eq!((&p["provider"], &p["region"]), (&json!("AWS"), &json!("us-east-1")));
        let (p, _) = params("ftp", &map(&[("tls", "explicit")]));
        assert_eq!((p.get("explicit_tls"), p.get("tls")), (Some(&json!("true")), None));
        let (p, _) = params("webdav", &map(&[("url", "https://c/remote.php/dav/files/a")]));
        assert_eq!(p["vendor"], "nextcloud");
        let (p, a) = params("onedrive", &map(&[("token", "{}"), ("site", "https://x/sites/a")]));
        assert!(p.is_empty());
        assert_eq!((a["config_is_local"].as_str(), a["config_token"].as_str(), a["config_type"].as_str()), ("false", "{}", "url"));
    }

    #[test]
    fn remote_paths() {
        assert!(is_remote(&root().join("nas/a")));
        assert!(!is_remote(&root()));
        assert!(!is_remote(&crate::places::home()));
    }

    #[test]
    fn nfs_is_saved_and_checked() {
        let d = tempfile::tempdir().unwrap();
        let s = Storage::new(d.path(), "");
        let k = KINDS.iter().find(|k| matches!(k.how, How::Nfs)).unwrap();
        assert!(s.create("n", k, &map(&[("host", "h")])).unwrap_err().contains("Folder"));
        assert!(s.create("n", k, &map(&[("host", "-o"), ("path", "/x")])).is_err());
        s.create("n", k, &map(&[("host", "h"), ("path", "/x")])).unwrap();
        assert!(s.create("n", k, &map(&[("host", "h"), ("path", "/x")])).unwrap_err().contains("taken"));
        assert_eq!(s.saved().unwrap().nfs["n"].path, "/x");
        s.forget("n", true).unwrap();
        assert_eq!(s.saved().unwrap(), Saved::default());
    }
}
