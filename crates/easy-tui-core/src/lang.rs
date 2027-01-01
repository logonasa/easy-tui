//! Язык интерфейса: русский или английский. Обе версии строки стоят рядом, в месте использования.
use std::sync::atomic::{AtomicBool, Ordering};

static RUSSIAN: AtomicBool = AtomicBool::new(false);

pub fn russian() -> bool {
    RUSSIAN.load(Ordering::Relaxed)
}

pub fn set(ru: bool) {
    RUSSIAN.store(ru, Ordering::Relaxed);
}

/// Строка на текущем языке.
#[macro_export]
macro_rules! tr {
    ($ru:expr, $en:expr) => {
        if $crate::lang::russian() { $ru } else { $en }
    };
}

/// То же для `format!`.
#[macro_export]
macro_rules! trf {
    ($ru:literal, $en:literal $($arg:tt)*) => {
        if $crate::lang::russian() { format!($ru $($arg)*) } else { format!($en $($arg)*) }
    };
}

/// Язык по коду вида `ru_RU.UTF-8`; `None` — код ни о чём не говорит.
fn parse(s: &str) -> Option<bool> {
    let s = s.trim().to_lowercase();
    let code = s.split(['_', '-', '.', '@', ':']).next().unwrap_or("");
    (!matches!(code, "" | "c" | "posix")).then_some(code == "ru")
}

/// Язык системы. Неизвестный — английский.
pub fn system() -> bool {
    let env = ["EASY_TUI_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()));
    env.as_deref().and_then(parse).or_else(native).unwrap_or(false)
}

/// Программа, открытая не из терминала, переменных с языком не получает.
#[cfg(target_os = "macos")]
fn native() -> Option<bool> {
    let o = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLanguages"]).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout).into_owned();
    parse(s.trim_matches(|c: char| !c.is_alphanumeric()).split([',', '"']).next()?)
}
#[cfg(windows)]
fn native() -> Option<bool> {
    // SAFETY: функция без параметров; младшие 10 бит — основной язык, 0x19 — русский
    Some(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff == 0x19)
}
#[cfg(not(any(windows, target_os = "macos")))]
fn native() -> Option<bool> {
    None
}

/// `language` из `config.toml`. При `auto` русские пояснения в файле значат, что программой уже пользуются по-русски.
pub fn choose(setting: &str, config_text: &str) -> bool {
    match setting {
        "ru" => true,
        "en" => false,
        _ => config_text.contains(|c| matches!(c, 'а'..='я' | 'А'..='Я')) || system(),
    }
}

/// Перевод подписи из постоянных таблиц: действия, виды хранилищ, меню.
pub fn label(ru: &'static str) -> &'static str {
    if russian() { ru } else { english(ru) }
}

pub fn english(ru: &'static str) -> &'static str {
    LABELS.iter().find(|x| x.0 == ru).map_or(ru, |x| x.1)
}

const LABELS: &[(&str, &str)] = &[
    ("Навигация", "Navigation"),
    ("Вверх", "Up"),
    ("Вниз", "Down"),
    ("Родительский каталог", "Parent folder"),
    ("Войти в каталог", "Enter folder"),
    ("В начало списка", "Go to the top"),
    ("В конец списка", "Go to the bottom"),
    ("На страницу вверх", "Page up"),
    ("На страницу вниз", "Page down"),
    ("Открыть файл или каталог", "Open file or folder"),
    ("Окна", "Windows"),
    ("Новая файловая панель", "New file panel"),
    ("Следующая панель", "Next panel"),
    ("Предыдущая панель", "Previous panel"),
    ("Закрыть панель", "Close panel"),
    ("Боковая панель: каталоги, Pinned, Disks", "Sidebar: folders, Pinned, Disks"),
    ("Окно Clipboard: фокус, затем скрыть", "Clipboard window: focus, then hide"),
    ("Окно Processes", "Processes window"),
    ("Лимит скорости копирования", "Copy speed limit"),
    ("Встроенный терминал", "Built-in terminal"),
    ("Терминал на весь экран и обратно", "Toggle full-screen terminal"),
    ("Вернуться из терминала в easy-tui", "Return from the terminal to easy-tui"),
    ("Превью на весь экран и обратно", "Toggle full-screen preview"),
    ("Окно превью шире", "Wider preview"),
    ("Окно превью уже", "Narrower preview"),
    ("Прокрутить превью или PDF вперёд", "Scroll preview or PDF forward"),
    ("Прокрутить превью или PDF назад", "Scroll preview or PDF back"),
    ("Файловые операции", "File operations"),
    ("Вырезать", "Cut"),
    ("Копировать", "Copy"),
    ("Вставить; о совпавших именах спросить", "Paste, asking about taken names"),
    ("Править текст в превью", "Edit text in the preview"),
    ("Очистить корзину", "Empty the trash"),
    ("Корзина", "Trash"),
    ("Вставить без замены (суффикс _1)", "Paste, keeping both (adds _1)"),
    ("Создать файл или каталог (имя/)", "New file or folder (name/)"),
    ("Переименовать; несколько — в редакторе", "Rename; several files open in the editor"),
    ("В корзину", "Move to trash"),
    ("Удалить навсегда", "Delete permanently"),
    ("Скопировать путь в системный буфер", "Copy path to the system clipboard"),
    ("Выделение", "Selection"),
    ("Выделить всё", "Select all"),
    ("Расширить выделение вверх", "Extend selection up"),
    ("Расширить выделение вниз", "Extend selection down"),
    ("Вверх, не трогая выделение", "Up, keeping the selection"),
    ("Вниз, не трогая выделение", "Down, keeping the selection"),
    ("Отметить один файл", "Toggle one file"),
    ("Снять выделение, закрыть окно", "Clear selection, close window"),
    ("Поиск и сортировка", "Search and sorting"),
    ("Поиск по дереву через fzf", "Find files with fzf"),
    ("Живой фильтр списка", "Filter the list as you type"),
    ("Поиск в текущей папке", "Search in the current folder"),
    ("Следующее совпадение", "Next match"),
    ("Предыдущее совпадение", "Previous match"),
    ("Найти текст внутри файлов", "Search inside files"),
    ("Заменить текст в файлах", "Replace text in files"),
    ("Найти файлы по виду, размеру и дате", "Find files by kind, size and date"),
    ("Переименовать по правилам", "Rename by rules"),
    ("Сортировка: время изменения", "Sort by modification time"),
    ("Сортировка: время создания", "Sort by creation time"),
    ("Сортировка: размер", "Sort by size"),
    ("Сортировка: имя", "Sort by name"),
    ("Архивы", "Archives"),
    ("Сжать через 7-Zip", "Compress with 7-Zip"),
    ("Распаковать через 7-Zip", "Extract with 7-Zip"),
    ("Отменить последнее действие", "Undo the last action"),
    ("Музыка", "Music"),
    ("Плеер: перемотка, громкость, повтор", "Player: seek, volume, repeat"),
    ("Музыка: пауза и продолжение", "Music: pause and resume"),
    ("Следующая песня", "Next song"),
    ("Предыдущая песня", "Previous song"),
    ("Инструменты", "Tools"),
    ("Что занимает место", "Disk usage"),
    ("Контрольные суммы SHA-256", "SHA-256 checksums"),
    ("Скопировать новое в другую панель", "Copy new files to the other panel"),
    ("Найти одинаковые файлы", "Find duplicate files"),
    ("Права и владелец", "Permissions and owner"),
    ("Сравнить два файла или файл с git", "Compare two files, or a file with git"),
    ("Частые папки", "Frequent folders"),
    ("Настроить клавиши и свои команды", "Edit keys and your own commands"),
    ("Свои команды", "Your commands"),
    ("Безопасно извлечь флешку или диск", "Safely eject a drive"),
    ("Кто держит файл или диск", "What is using a file or drive"),
    ("Прошлые версии файла", "Previous versions of a file"),
    ("Снимок папки: что изменилось", "Folder snapshot: what has changed"),
    ("Навести порядок: разложить файлы по папкам", "Tidy up: sort files into folders"),
    ("Преобразовать видео, фото или звук", "Convert video, photos or audio"),
    ("Проверить флешку: скорость и объём", "Test a drive: speed and capacity"),
    ("Открыть как папку, без распаковки", "Open as a folder, without extracting"),
    ("Распаковать…", "Extract…"),
    ("Открыть в другой программе", "Open in another app"),
    ("Переходы", "Go to"),
    ("Домашний каталог", "Home folder"),
    ("Каталог загрузок", "Downloads folder"),
    ("Хранилища: S3, SMB, NFS, SFTP, облака", "Storage: S3, SMB, NFS, SFTP, clouds"),
    ("Каталог конфигурации", "Configuration folder"),
    ("Перейти по пути", "Go to a path"),
    ("К цели симлинка", "Follow symlink"),
    ("Служебные", "Other"),
    ("Закрепить или открепить каталог", "Pin or unpin folder"),
    ("Скрытые файлы", "Hidden files"),
    ("Перечитать каталог", "Refresh folder"),
    ("Все команды и клавиши", "All commands and keys"),
    ("Выйти", "Quit"),
    ("Переместить", "Move"),
    ("Отмена", "Cancel"),
    ("Токен", "Token"),
    ("Enter — вход через браузер на этом компьютере. По SSH: на своём компьютере выполните rclone authorize \"@\" и вставьте ответ в «Токен».", "Enter signs in with the browser on this computer. Over SSH: run rclone authorize \"@\" on your own computer and paste the result into “Token”."),
    ("Без адреса — Amazon S3. MinIO и другие: https://сервер:9000. Без бакета видны все.", "Leave the address empty for Amazon S3. MinIO and others: https://server:9000. Without a bucket you see all of them."),
    ("Адрес", "Address"),
    ("Ключ доступа", "Access key"),
    ("Секретный ключ", "Secret key"),
    ("Регион", "Region"),
    ("Бакет", "Bucket"),
    ("SMB — папки Windows, Samba, NAS", "SMB: Windows shares, Samba, NAS"),
    ("Без имени общей папки видны все. Гость: пользователь guest, пароль пустой.", "Without a share name you see all of them. Guest access: user guest, empty password."),
    ("Сервер", "Server"),
    ("Общая папка", "Share"),
    ("Пользователь", "User"),
    ("Пароль", "Password"),
    ("Домен", "Domain"),
    ("Порт", "Port"),
    ("Монтирует система, поэтому могут понадобиться права администратора (sudo).", "Mounted by the system, so administrator rights (sudo) may be needed."),
    ("Каталог", "Folder"),
    ("Параметры", "Options"),
    ("Без пароля и ключа берутся ключи из ssh-agent.", "Without a password or key file, keys come from ssh-agent."),
    ("Файл ключа", "Key file"),
    ("Пароль ключа", "Key password"),
    ("Обычный FTP передаёт пароль открытым текстом, по возможности выбирайте шифрование.", "Plain FTP sends the password unencrypted, so choose encryption if the server supports it."),
    ("FTPS, явное", "FTPS, explicit"),
    ("FTPS, неявное", "FTPS, implicit"),
    ("нет", "none"),
    ("Шифрование", "Encryption"),
    ("Nextcloud: https://сервер/remote.php/dav/files/ИМЯ, лучше с паролем приложения.", "Nextcloud: https://server/remote.php/dav/files/USER, preferably with an app password."),
    ("Общий ключ rclone Google отключает, нужен свой Client ID: rclone.org/drive/#making-your-own-client-id", "Google is retiring the shared rclone key, so you need your own Client ID: rclone.org/drive/#making-your-own-client-id"),
    ("Личный и рабочий. Для SharePoint укажите адрес сайта: https://фирма.sharepoint.com/sites/имя", "Personal and work accounts. For SharePoint enter the site address: https://company.sharepoint.com/sites/name"),
    ("Сайт", "Site"),
    ("Яндекс Диск", "Yandex Disk"),
    ("Облако Mail.ru", "Mail.ru Cloud"),
    ("Нужен пароль для внешних приложений: Почта → Настройки → Безопасность.", "Needs a password for external apps: Mail → Settings → Security."),
    ("Почта", "Email"),
    ("Код двухфакторного входа — только если он включён.", "Two-factor code: only if it is turned on."),
    ("Код", "Code"),
    ("Ключ приложения из раздела Application Keys.", "An application key from the Application Keys page."),
    ("Ключ", "Key"),
    ("Имя учётной записи хранения и её ключ доступа.", "Storage account name and its access key."),
    ("Аккаунт", "Account"),
    ("Контейнер", "Container"),
    ("Другое: ещё десятки видов (мастер rclone, на английском)", "Other: dozens more (rclone setup wizard)"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects() {
        assert_eq!(parse("ru_RU.UTF-8"), Some(true));
        assert_eq!(parse("ru"), Some(true));
        assert_eq!(parse("en_US.UTF-8"), Some(false));
        assert_eq!((parse("C.UTF-8"), parse("POSIX"), parse("")), (None, None, None));
        assert!(choose("ru", "") && !choose("en", "# Привет") && choose("auto", "# Привет"));
    }

    #[test]
    fn tables_are_translated() {
        let ru = |s: &str| s.contains(|c| matches!(c, 'а'..='я' | 'А'..='Я'));
        let mut v = vec![];
        for a in crate::keymap::ACTIONS {
            v.extend([a.category, a.desc]);
        }
        for k in crate::storage::KINDS {
            v.extend([k.title, k.hint]);
            for f in k.fields {
                v.push(f.label);
                v.extend(f.choice.iter().map(|c| c.1));
            }
        }
        for s in v {
            assert!(!ru(s) || LABELS.iter().any(|x| x.0 == s && !ru(x.1)), "нет перевода: {s}");
        }
    }
}
