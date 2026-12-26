//! Чем открыть файл: `open.toml`, затем встроенные правила.
use easy_tui_core::{tr, trf};
use easy_tui_core::config::{Config, ExecMode, Open, RunMode};
use easy_tui_core::entry::Entry;
use easy_tui_core::proc::{first, split_command, which};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, PartialEq)]
pub enum Launch {
    Run(RunMode, Vec<String>),
    AskExec,
    Fail(String),
}

pub fn editor(open: &Open) -> Option<Vec<String>> {
    let env = |k| std::env::var(k).unwrap_or_default();
    for c in [open.editor.clone(), env("VISUAL"), env("EDITOR")] {
        let v = split_command(&c);
        if v.first().is_some_and(|b| which(b).is_some()) {
            return Some(v);
        }
    }
    let list: &[&str] = if cfg!(windows) { &["nvim", "vim", "notepad"] } else { &["nvim", "vim", "vi", "nano"] };
    first("", list).map(|p| vec![p.display().to_string()])
}

pub fn libreoffice(cfg: &Config) -> Option<PathBuf> {
    first(&cfg.tools.libreoffice, &["libreoffice", "soffice"]).or_else(|| {
        ["/Applications/LibreOffice.app/Contents/MacOS/soffice", "C:\\Program Files\\LibreOffice\\program\\soffice.exe"]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    })
}

pub fn system(path: &str) -> Launch {
    if cfg!(windows) {
        // explorer получает путь одним аргументом; `cmd /c start` разобрал бы в нём & и %
        return Launch::Run(RunMode::Detach, vec!["explorer".into(), path.into()]);
    }
    let names: &[&str] = if cfg!(target_os = "macos") { &["open"] } else { &["xdg-open", "gio"] };
    match first("", names) {
        Some(b) if b.ends_with("gio") => Launch::Run(RunMode::Detach, vec!["gio".into(), "open".into(), path.into()]),
        Some(b) => Launch::Run(RunMode::Detach, vec![b.display().to_string(), path.into()]),
        None => Launch::Fail(tr!("нет программы для этого файла: установите xdg-utils или добавьте правило в open.toml", "no app for this file: install xdg-utils or add a rule to open.toml").into()),
    }
}

fn head(p: &Path) -> Vec<u8> {
    let mut v = Vec::new();
    if p.is_file() {
        if let Ok(f) = std::fs::File::open(p) {
            let _ = f.take(4096).read_to_end(&mut v);
        }
    }
    v
}

pub fn plan(e: &Entry, cfg: &Config, open: &Open) -> Launch {
    let path = e.path.display().to_string();
    let ext = e.ext();
    let mime = mime_guess::from_path(&e.path).first_raw().unwrap_or("");
    if let Some(r) = open.rules.iter().find(|r| r.matches(&ext, mime)) {
        let mut v = split_command(&r.command);
        if v.is_empty() {
            return Launch::Fail(trf!("пустая команда для .{ext} в open.toml", "empty command for .{ext} in open.toml"));
        }
        if v.iter().any(|a| a.contains("{}")) {
            v.iter_mut().for_each(|a| *a = a.replace("{}", &path));
        } else {
            v.push(path);
        }
        return Launch::Run(r.mode, v);
    }
    let h = head(&e.path);
    // бита x мало: на смонтированных FAT и NTFS он стоит у всех файлов
    let program = [&b"#!"[..], b"\x7fELF", b"MZ", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"].iter().any(|m| h.starts_with(m));
    if e.is_exec && (program || cfg!(windows)) {
        return match open.exec_mode {
            ExecMode::Ask => Launch::AskExec,
            ExecMode::EmbeddedTerminal => Launch::Run(RunMode::Terminal, vec![path]),
            ExecMode::SuspendTui => Launch::Run(RunMode::Suspend, vec![path]),
        };
    }
    const OFFICE: &[&str] = &["docx", "doc", "odt", "xlsx", "xls", "ods", "pptx", "ppt", "odp", "rtf"];
    if OFFICE.contains(&ext.as_str()) {
        return match libreoffice(cfg) {
            Some(b) => Launch::Run(RunMode::Detach, vec![b.display().to_string(), path]),
            None => system(&path),
        };
    }
    let binary = h.contains(&0) || ext == "pdf";
    let top = mime.split('/').next().unwrap_or("");
    if binary || (["image", "video", "audio"].contains(&top) && !["ts", "svg"].contains(&ext.as_str())) {
        return system(&path);
    }
    match editor(open) {
        Some(mut v) => {
            v.push(path);
            Launch::Run(RunMode::Suspend, v)
        }
        None => Launch::Fail(tr!("редактор не найден: задайте $EDITOR или editor в open.toml", "no editor found: set $EDITOR or editor in open.toml").into()),
    }
}

pub fn detach(argv: &[String], cwd: &Path) -> std::io::Result<()> {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0); // Ctrl+C и выход не заденут программу
    let mut k = c.spawn()?;
    std::thread::spawn(move || k.wait()); // без wait остался бы зомби
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn plans() {
        let d = tempfile::tempdir().unwrap();
        let mk = |n: &str, body: &[u8], mode: u32| {
            let p = d.path().join(n);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            Entry::read(p).unwrap()
        };
        let cfg = Config::default();
        let mut open: Open =
            toml_open("editor = \"sh -x\"\n[[rule]]\next = [\"pdf\"]\ncommand = \"viewer --file={} -n\"\n");
        let path = |n: &str| d.path().join(n).display().to_string();
        let txt = mk("a b.txt", b"hi", 0o755);
        assert_eq!(plan(&txt, &cfg, &open), Launch::Run(RunMode::Suspend, vec!["sh".into(), "-x".into(), path("a b.txt")]));
        let pdf = mk("x.PDF", b"%PDF", 0o644);
        assert_eq!(
            plan(&pdf, &cfg, &open),
            Launch::Run(RunMode::Detach, vec!["viewer".into(), format!("--file={}", path("x.PDF")), "-n".into()])
        );
        let sh = mk("run", b"#!/bin/sh\n", 0o755);
        assert_eq!(plan(&sh, &cfg, &open), Launch::AskExec);
        open.exec_mode = ExecMode::EmbeddedTerminal;
        assert_eq!(plan(&sh, &cfg, &open), Launch::Run(RunMode::Terminal, vec![path("run")]));
    }
    fn toml_open(s: &str) -> Open {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("open.toml"), s).unwrap();
        easy_tui_core::config::load(d.path()).unwrap().open
    }
}
