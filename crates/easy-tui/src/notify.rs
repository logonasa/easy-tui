//! Уведомление системы о том, что долгая операция закончилась.
//!
//! Терминал, который умеет показывать уведомления, делает это сам: так они работают и по SSH.
//! В остальных случаях — средствами системы.
use crate::tasks_ui::{amount, lasts};
use easy_tui_core::tasks::{Kind, Status, Task};
use easy_tui_core::{tr, trf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;

pub struct Notice {
    pub title: String,
    pub body: String,
}

/// Что сказать о законченной операции; об отменённой — ничего.
pub fn about(t: &Task, uploading: bool) -> Option<Notice> {
    let what = match t.status() {
        Status::Failed(e) => {
            let why = e.lines().next().unwrap_or("").to_string();
            return Some(Notice { title: tr!("easy-tui: ошибка", "easy-tui: error").into(), body: format!("{}: {why}", t.title) });
        }
        Status::Interrupted(e) => {
            let body = trf!("{}: {e}. Копирование можно продолжить", "{}: {e}. You can resume the copy", t.title);
            return Some(Notice { title: tr!("easy-tui: копирование прервано", "easy-tui: copy interrupted").into(), body });
        }
        Status::Done => match t.kind {
            Kind::Copy => tr!("скопировано", "copied"),
            Kind::Move => tr!("перемещено", "moved"),
            Kind::Trash => tr!("в корзине", "moved to trash"),
            Kind::Delete => tr!("удалено", "deleted"),
            Kind::Compress => tr!("архив готов", "archive ready"),
            Kind::Convert => tr!("преобразовано", "converted"),
            Kind::Replace => tr!("текст заменён", "text replaced"),
            Kind::Extract => tr!("распаковано", "extracted"),
            Kind::Undo => tr!("действие отменено", "undone"),
            Kind::Test => tr!("накопитель исправен", "the drive is fine"),
            Kind::Restore => tr!("возвращено из корзины", "restored from the trash"),
            #[cfg(unix)]
            Kind::Perms => tr!("права изменены", "permissions changed"),
        },
        _ => return None,
    };
    let size = if t.in_bytes() { format!("{} ", amount(t.progress.done.load(Relaxed))) } else { String::new() };
    let mut body = trf!("{}, {size}за {}", "{}, {size}in {}", t.title, lasts(t.elapsed()));
    if uploading {
        body += tr!("; выгружается в облако", "; now uploading to the cloud");
    }
    Some(Notice { title: format!("easy-tui: {what}"), body })
}

/// Управляющие символы из имени файла испортили бы сообщение терминалу.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect()
}

/// Сообщение для терминала; `None` — он уведомлений не показывает.
fn osc(term: &str, program: &str, tmux: bool, ssh: bool, n: &Notice) -> Option<Vec<u8>> {
    if tmux {
        return None; // tmux такие сообщения не пропускает
    }
    let (t, b) = (plain(&n.title), plain(&n.body));
    let s = if term.contains("kitty") {
        format!("\x1b]99;i=easy-tui:d=0;{t}\x1b\\\x1b]99;i=easy-tui:p=body;{b}\x1b\\")
    } else if term.contains("ghostty") || program == "ghostty" || program == "WezTerm" {
        format!("\x1b]777;notify;{};{b}\x1b\\", t.replace(';', ","))
    } else if program == "iTerm.app" || ssh && term != "linux" {
        // по SSH название терминала не приходит; кто сообщения не знает, его пропустит
        format!("\x1b]9;{t}. {b}\x07")
    } else {
        return None;
    };
    Some(s.into_bytes())
}

/// Показывает уведомление. Возвращает то, что надо вывести в терминал.
pub fn send(n: Notice) -> Option<Vec<u8>> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let has = |k: &str| !var(k).is_empty();
    let ssh = has("SSH_CONNECTION") || has("SSH_TTY");
    if let Some(v) = osc(&var("TERM"), &var("TERM_PROGRAM"), has("TMUX"), ssh, &n) {
        return Some(v);
    }
    if !ssh {
        std::thread::spawn(move || native(&n));
    }
    None
}

fn native(n: &Notice) {
    let mut c;
    if cfg!(target_os = "macos") {
        c = Command::new("/usr/bin/osascript");
        c.args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run"]);
        c.args([plain(&n.title), plain(&n.body)]);
    } else if cfg!(windows) {
        c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", TOAST]);
        c.env("EASY_TUI_TITLE", plain(&n.title)).env("EASY_TUI_BODY", plain(&n.body));
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // без окна
    } else {
        let Some(bin) = easy_tui_core::proc::which("notify-send") else { return };
        c = Command::new(bin);
        c.args(["-a", "easy-tui", "--"]).args([plain(&n.title), plain(&n.body)]);
    }
    let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Тексты приходят через переменные: в команду чужие имена файлов не подставляются.
const TOAST: &str = "$ErrorActionPreference = 'Stop'; \
[void][Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]; \
$x = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
$t = $x.GetElementsByTagName('text'); \
[void]$t.Item(0).AppendChild($x.CreateTextNode($env:EASY_TUI_TITLE)); \
[void]$t.Item(1).AppendChild($x.CreateTextNode($env:EASY_TUI_BODY)); \
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe'; \
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($x))";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_message() {
        let n = Notice { title: "easy-tui: a;b".into(), body: "имя\x1b]0;x\x07\n".into() };
        let f = |t, p, x, s| osc(t, p, x, s, &n).map(|v| String::from_utf8(v).unwrap());
        assert_eq!(f("xterm-ghostty", "", false, false).unwrap(), "\x1b]777;notify;easy-tui: a,b;имя ]0;x  \x1b\\");
        assert!(f("xterm-kitty", "", false, true).unwrap().starts_with("\x1b]99;"));
        assert!(f("xterm-256color", "iTerm.app", false, false).unwrap().starts_with("\x1b]9;easy-tui"));
        assert!(f("xterm-256color", "", false, true).is_some());
        assert!(f("xterm-256color", "Apple_Terminal", false, false).is_none());
        assert!(f("xterm-kitty", "", true, false).is_none() && f("linux", "", false, true).is_none());
    }
}
