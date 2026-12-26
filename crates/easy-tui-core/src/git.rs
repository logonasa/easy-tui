//! Состояние git для списка файлов.
//!
//! Команда запускается просто при входе в папку, а настройки чужого репозитория могут велеть
//! git выполнить любую программу. Поэтому всё, что запускает программы, здесь отключено.
use crate::{proc, CancellationToken};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    /// Имя в папке → `M` `A` `D` `R` `U` `?`; у каталога — самое важное из содержимого.
    pub marks: HashMap<String, char>,
    /// Вся папка ещё не добавлена в git.
    pub untracked: bool,
}

impl Status {
    pub fn mark(&self, name: &str) -> Option<char> {
        self.marks.get(name).copied().or(self.untracked.then_some('?'))
    }
}

/// Корень репозитория, в котором лежит папка. Внутри самого `.git` — `None`.
pub fn root(dir: &Path) -> Option<PathBuf> {
    if dir.components().any(|c| c == Component::Normal(".git".as_ref())) {
        return None;
    }
    dir.ancestors().find(|a| a.join(".git").exists()).map(Path::to_path_buf)
}

fn git(bin: &Path, dir: &Path) -> Command {
    let mut k = Command::new(bin);
    k.arg("-C").arg(dir).args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"]);
    // неполный клон не должен докачивать объекты: это тоже запуск команд
    k.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "none").env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        k.env_remove(v);
    }
    k
}

/// Имена фильтров, заданных в самом репозитории (не пользователем).
fn local_filters(text: &str) -> Vec<String> {
    let mut v = vec![];
    let mut it = text.split('\0');
    while let (Some(scope), Some(kv)) = (it.next(), it.next()) {
        let key = kv.split('\n').next().unwrap_or("");
        let low = key.to_lowercase();
        if matches!(scope, "local" | "worktree") && low.starts_with("filter.") {
            if let Some(i) = key.rfind('.').filter(|i| *i > 7) {
                v.push(key[7..i].to_string());
            }
        }
    }
    v.sort();
    v.dedup();
    v
}

pub fn status(bin: &Path, dir: &Path, cancel: &CancellationToken) -> Option<Status> {
    let root = root(dir)?;
    let run = |k: &mut Command| proc::output(k, cancel, Duration::from_secs(10), 16 << 20).ok();
    let conf = run(git(bin, dir).args(["config", "--list", "--show-scope", "-z"]))?;
    let mut k = git(bin, dir);
    for f in local_filters(&String::from_utf8_lossy(&conf)) {
        // `=` в имени сломал бы разбор `-c`
        if f.contains('=') {
            return None;
        }
        for (name, val) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            k.arg("-c").arg(format!("filter.{f}.{name}={val}"));
        }
    }
    let out = run(k.args(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=normal", "--ignore-submodules=all", "--", "."]))?;
    Some(parse(&String::from_utf8_lossy(&out), dir.strip_prefix(&root).ok()?))
}

/// Содержимое файла в последнем коммите. `None` — там его нет.
/// `cat-file` отдаёт сохранённое как есть, без фильтров и программ сравнения из настроек репозитория.
pub fn committed(bin: &Path, file: &Path, limit: u64, cancel: &CancellationToken) -> Option<Vec<u8>> {
    let dir = file.parent()?;
    root(dir)?;
    let name = format!("HEAD:./{}", file.file_name()?.to_str()?);
    let v = proc::output(git(bin, dir).args(["cat-file", "blob", &name]), cancel, Duration::from_secs(10), limit + 1).ok()?;
    (v.len() as u64 <= limit).then_some(v)
}

fn rank(c: char) -> u8 {
    match c {
        'U' => 5,
        'M' | 'R' => 4,
        'D' => 3,
        'A' => 2,
        _ => 1,
    }
}

/// `here` — папка относительно корня репозитория.
fn parse(text: &str, here: &Path) -> Status {
    let mut s = Status::default();
    let mut it = text.split('\0');
    while let Some(l) = it.next() {
        if let Some(b) = l.strip_prefix("# branch.head ") {
            s.branch = b.trim_matches(['(', ')']).into();
        } else if let Some(ab) = l.strip_prefix("# branch.ab ") {
            let mut n = ab.split(' ').map(|x| x[1..].parse().unwrap_or(0));
            (s.ahead, s.behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
        }
        let xy = l.get(2..4).unwrap_or("..");
        let one = |xy: &str| {
            let c = xy.chars().find(|c| *c != '.').unwrap_or('M');
            match c {
                'A' | 'D' | 'R' => c,
                'C' => 'A',
                _ => 'M',
            }
        };
        let (path, mark) = match l.chars().next() {
            Some('1') => (l.splitn(9, ' ').nth(8), one(xy)),
            Some('2') => {
                it.next(); // прежнее имя
                (l.splitn(10, ' ').nth(9), one(xy))
            }
            Some('u') => (l.splitn(11, ' ').nth(10), 'U'),
            Some('?') => (l.get(2..), '?'),
            _ => continue,
        };
        let Some(path) = path.map(Path::new) else { continue };
        let Ok(rest) = path.strip_prefix(here) else {
            s.untracked |= mark == '?' && here.starts_with(path);
            continue;
        };
        let mut c = rest.components();
        let Some(Component::Normal(name)) = c.next() else {
            s.untracked |= mark == '?';
            continue;
        };
        let deep = c.next().is_some();
        // удалённый или новый файл внутри каталога для самого каталога — изменение
        let mark = if deep && mark != 'U' { 'M' } else { mark };
        let e = s.marks.entry(name.to_string_lossy().into_owned()).or_insert(mark);
        if rank(mark) > rank(*e) {
            *e = mark;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        let t = "# branch.oid 1\0# branch.head main\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 a a sub/x y.txt\0\
            1 A. N... 0 1 1 a a sub/dir/new\0\
            2 R. N... 1 1 1 a a R100 sub/to\0sub/from\0\
            u UU N... 1 1 1 1 a a a sub/конфликт\0? sub/fresh\0? other/\0";
        let s = parse(t, Path::new("sub"));
        assert_eq!((s.branch.as_str(), s.ahead, s.behind), ("main", 2, 1));
        let m = |n: &str| s.mark(n);
        assert_eq!((m("x y.txt"), m("dir"), m("to"), m("конфликт"), m("fresh"), m("clean")), (Some('M'), Some('M'), Some('R'), Some('U'), Some('?'), None));
        assert!(parse("? other/\0", Path::new("other/deep")).mark("any") == Some('?'));
        assert_eq!(local_filters("global\0filter.lfs.clean\nx\0local\0filter.Evil.a.clean\nsh\0local\0core.bare\nfalse\0"), ["Evil.a"]);
    }

    /// Чужой репозиторий не может запустить программу через свои настройки.
    #[cfg(unix)]
    #[test]
    fn hostile_config_does_not_run() {
        let Some(bin) = proc::which("git") else {
            eprintln!("пропущено: git не установлен");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let (repo, trap) = (d.path().join("r"), d.path().join("trap"));
        let sh = |a: &[&str]| {
            let o = Command::new(&bin).arg("-C").arg(&repo).args(a).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        std::fs::create_dir(&repo).unwrap();
        sh(&["init", "-q", "-b", "main"]);
        for n in ["a", "b"] {
            std::fs::write(repo.join(n), "one").unwrap();
        }
        sh(&["add", "."]);
        sh(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"]);
        let cmd = format!("touch {}; cat", trap.display());
        std::fs::write(repo.join(".gitattributes"), "* filter=evil\n").unwrap();
        sh(&["config", "filter.evil.clean", &cmd]);
        sh(&["config", "filter.evil.process", &cmd]);
        sh(&["config", "core.fsmonitor", &cmd]);
        std::fs::write(repo.join("a"), "two").unwrap();
        // приманка рабочая: обычный git status её запускает
        let _ = Command::new(&bin).arg("-C").arg(&repo).arg("status").output();
        assert!(trap.exists());
        std::fs::remove_file(&trap).unwrap();
        std::fs::write(repo.join("a"), "six").unwrap();
        let s = status(&bin, &repo, &CancellationToken::new()).unwrap();
        assert!(!trap.exists(), "выполнилась команда из настроек репозитория");
        assert_eq!((s.branch.as_str(), s.mark("a"), s.mark("b"), s.mark(".gitattributes")), ("main", Some('M'), None, Some('?')));
        let old = |n: &str| committed(&bin, &repo.join(n), 100, &CancellationToken::new());
        assert_eq!((old("a").as_deref(), old(".gitattributes")), (Some(&b"one"[..]), None));
        assert!(!trap.exists() && committed(&bin, &repo.join("a"), 2, &CancellationToken::new()).is_none());
        assert!(status(&bin, &repo.join(".git"), &CancellationToken::new()).is_none());
    }
}
