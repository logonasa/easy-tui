//! Утилиты, поставленные вместе с программой: `easy-tui.app` на macOS (там же открытие терминала по двойному щелчку)
//! и каталог `tools` рядом с `easy-tui.exe` на Windows.
use easy_tui_core::tr;
use std::path::{Path, PathBuf};

/// `…/X.app/Contents/Resources`, если программа лежит в `…/X.app/Contents/MacOS`.
fn resources(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.ends_with("Contents/MacOS") && app.extension().is_some_and(|e| e == "app")).then(|| contents.join("Resources"))
}

/// Встроенные утилиты идут последними: свои, более новые, у пользователя важнее.
fn with_tools(path: &std::ffi::OsStr, tools: PathBuf) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    if !dirs.contains(&tools) {
        dirs.push(tools);
    }
    std::env::join_paths(dirs).ok()
}

/// Windows: установщик кладёт утилиты в `tools\\bin` рядом с программой. Вызывать до запуска потоков.
pub fn start_windows() {
    let tools = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("tools").join("bin")));
    if let Some(t) = tools.filter(|t| t.is_dir()) {
        if let Some(p) = with_tools(&std::env::var_os("PATH").unwrap_or_default(), t) {
            std::env::set_var("PATH", p);
        }
    }
}

/// Вызывать до запуска потоков. Возвращает true, если открыт терминал и этому процессу пора выйти.
pub fn start() -> std::io::Result<bool> {
    // canonicalize — чтобы работала и ссылка вида /usr/local/bin/easy-tui
    let Some(res) = std::env::current_exe().and_then(|p| p.canonicalize()).ok().and_then(|p| resources(&p)) else {
        return Ok(false);
    };
    use std::io::IsTerminal;
    if std::env::args_os().len() == 1 && !std::io::stdin().is_terminal() && !std::io::stdout().is_terminal() {
        open_terminal(&res.join("easy-tui.command"))?;
        return Ok(true);
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    if let Some(p) = with_tools(&path, res.join("tools/bin")) {
        std::env::set_var("PATH", p);
    }
    Ok(false)
}

/// Сначала терминалы, которые показывают картинки; если их нет — программа по умолчанию для `.command`.
fn open_terminal(script: &Path) -> std::io::Result<()> {
    let home = easy_tui_core::places::home();
    let installed = |app: &str| Path::new("/Applications").join(app).exists() || home.join("Applications").join(app).exists();
    let known: [(&str, &str, &[&str]); 4] =
        [("iTerm.app", "iTerm", &[]), ("Ghostty.app", "Ghostty", &["-e"]), ("kitty.app", "kitty", &[]), ("WezTerm.app", "WezTerm", &["start", "--"])];
    for (app, name, args) in known {
        if !installed(app) {
            continue;
        }
        let mut c = std::process::Command::new("/usr/bin/open");
        if name == "iTerm" {
            c.args(["-a", name]).arg(script);
        } else {
            c.args(["-na", name, "--args"]).args(args).arg(script);
        }
        if c.status()?.success() {
            return Ok(());
        }
    }
    let ok = std::process::Command::new("/usr/bin/open").arg(script).status()?.success();
    ok.then_some(()).ok_or_else(|| std::io::Error::other(tr!("не удалось открыть терминал", "could not open a terminal")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn finds_resources_only_inside_app() {
        let r = resources(Path::new("/Applications/easy-tui.app/Contents/MacOS/easy-tui"));
        assert_eq!(r, Some("/Applications/easy-tui.app/Contents/Resources".into()));
        assert_eq!(resources(Path::new("/Users/a/.cargo/bin/easy-tui")), None);
        assert_eq!(resources(Path::new("/x/Contents/MacOS/easy-tui")), None);
        assert_eq!(resources(Path::new("/easy-tui")), None);
    }

    #[cfg(unix)]
    #[test]
    fn bundled_tools_go_last_and_once() {
        let a = with_tools("/opt/homebrew/bin:/bin".as_ref(), "/t/bin".into()).unwrap();
        assert_eq!(a, "/opt/homebrew/bin:/bin:/t/bin");
        assert_eq!(with_tools(&a, "/t/bin".into()).unwrap(), a);
    }
}
