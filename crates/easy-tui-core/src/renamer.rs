//! Массовое переименование: новые имена по заданным правилам и проверка, что они никому не мешают.
use crate::naming::split_name;
use crate::rename::valid_name;
use crate::CancellationToken;
use chrono::{DateTime, Local, NaiveDate};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Number {
    #[default]
    No,
    End,
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    First,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rule {
    pub find: String,
    /// Чем заменить найденное; если искать нечего, заменяет всё имя.
    pub with: String,
    pub before: String,
    pub after: String,
    pub number: Number,
    pub case: Case,
}

/// Файл и то, что о нём нужно для имени.
#[derive(Debug, Clone)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub date: Option<NaiveDate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// Такое имя нельзя дать файлу.
    Bad,
    /// Такое же получается у другого файла из списка.
    Twice,
    /// Так уже называется файл, которого нет в списке.
    Taken,
}

/// Имена, занятые файлами не из списка.
pub type Taken = HashSet<(PathBuf, String)>;

/// Где большие и малые буквы в именах не различаются, `А` и `а` — одно имя.
fn key(n: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        use unicode_normalization::UnicodeNormalization;
        n.nfc().flat_map(char::to_lowercase).collect()
    } else {
        n.to_string()
    }
}

/// Читает даты и соседние имена. `None` — среди имён есть не в UTF-8.
pub fn load(v: &[PathBuf], cancel: &CancellationToken) -> Option<(Vec<Item>, Taken)> {
    let mut items = Vec::with_capacity(v.len());
    for p in v {
        if cancel.is_cancelled() {
            return None;
        }
        let name = p.file_name()?.to_str()?.to_string();
        let m = std::fs::symlink_metadata(p).ok();
        let day = m.as_ref().and_then(|m| m.modified().ok()).map(|t| DateTime::<Local>::from(t).date_naive());
        // из облака ради даты пришлось бы качать каждый снимок
        let shot = if crate::storage::is_remote(p) { None } else { crate::tidy::taken(p) };
        let date = shot.or(day);
        items.push(Item { path: p.clone(), name, is_dir: p.is_dir(), date });
    }
    let own: HashSet<&Path> = v.iter().map(|p| p.as_path()).collect();
    let dirs: HashSet<&Path> = v.iter().filter_map(|p| p.parent()).collect();
    let mut taken = Taken::new();
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if !own.contains(e.path().as_path()) {
                taken.insert((d.to_path_buf(), key(&e.file_name().to_string_lossy())));
            }
        }
    }
    Some((items, taken))
}

fn fill(t: &str, i: &Item, stem: &str, number: &str) -> String {
    let mut out = String::new();
    let mut rest = t;
    while let Some(a) = rest.find('{') {
        out.push_str(&rest[..a]);
        rest = &rest[a..];
        let Some(b) = rest.find('}') else { break };
        match &rest[1..b] {
            "дата" | "date" => out.push_str(&i.date.map_or(String::new(), |d| d.format("%Y-%m-%d").to_string())),
            "год" | "year" => out.push_str(&i.date.map_or(String::new(), |d| d.format("%Y").to_string())),
            "папка" | "folder" => out.push_str(&i.path.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy()),
            "имя" | "name" => out.push_str(stem),
            "№" | "номер" | "n" => out.push_str(number),
            // незнакомое остаётся как напечатано
            _ => out.push_str(&rest[..=b]),
        }
        rest = &rest[b + 1..];
    }
    out + rest
}

impl Rule {
    /// Новое имя файла с порядковым номером `n` (с нуля) из `total`. Расширение не меняется.
    pub fn name(&self, i: &Item, n: usize, total: usize) -> String {
        let (stem, ext) = split_name(&i.name, i.is_dir);
        let number = format!("{:0w$}", n + 1, w = total.to_string().len().max(2));
        let f = |t: &str| fill(t, i, stem, &number);
        let s = match (self.find.is_empty(), self.with.is_empty()) {
            (false, _) => stem.replace(&self.find, &f(&self.with)),
            (true, false) => f(&self.with),
            (true, true) => stem.to_string(),
        };
        let s = match self.case {
            Case::Keep => s,
            Case::Lower => s.to_lowercase(),
            Case::Upper => s.to_uppercase(),
            Case::First => {
                let mut c = s.chars();
                c.next().map_or(String::new(), |a| a.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect())
            }
        };
        let s = format!("{}{s}{}", f(&self.before), f(&self.after));
        let s = match (self.number, s.trim()) {
            (Number::No, s) => s.to_string(),
            (_, "") => number.clone(),
            (Number::End, s) => format!("{s} {number}"),
            (Number::Start, s) => format!("{number} {s}"),
        };
        if *self == Rule::default() {
            return i.name.clone();
        }
        s + ext
    }

    /// Новые имена всех файлов и что с ними не так.
    pub fn plan(&self, v: &[Item], taken: &Taken) -> Vec<(String, Option<Trouble>)> {
        let names: Vec<String> = v.iter().enumerate().map(|(n, i)| self.name(i, n, v.len())).collect();
        let place = |i: &Item, n: &str| (i.path.parent().unwrap_or(Path::new("")).to_path_buf(), key(n));
        let mut count: HashMap<(PathBuf, String), usize> = HashMap::new();
        for (i, n) in v.iter().zip(&names) {
            *count.entry(place(i, n)).or_default() += 1;
        }
        let check = |i: &Item, n: &str| {
            let (_, ext) = split_name(&i.name, i.is_dir);
            let at = place(i, n);
            match n {
                n if n == i.name && count[&at] == 1 => None,
                n if !valid_name(n) || n == ext => Some(Trouble::Bad),
                _ if count[&at] > 1 => Some(Trouble::Twice),
                _ if taken.contains(&at) => Some(Trouble::Taken),
                _ => None,
            }
        };
        let bad: Vec<_> = v.iter().zip(&names).map(|(i, n)| check(i, n)).collect();
        names.into_iter().zip(bad).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(v: &[&str]) -> Vec<Item> {
        let date = NaiveDate::from_ymd_opt(2026, 12, 5);
        v.iter().map(|n| Item { path: Path::new("/фото/Море").join(n), name: n.to_string(), is_dir: false, date }).collect()
    }
    fn names(r: &Rule, v: &[&str]) -> Vec<String> {
        r.plan(&items(v), &Taken::new()).into_iter().map(|x| x.0).collect()
    }

    #[test]
    fn makes_names() {
        let v = ["IMG_0101.jpg", "IMG_0102.tar.gz", ".bashrc"];
        let r = Rule { find: "IMG_".into(), with: "Отпуск ".into(), ..Default::default() };
        assert_eq!(names(&r, &v), ["Отпуск 0101.jpg", "Отпуск 0102.tar.gz", ".bashrc"]);
        let r = Rule { with: "{папка} {дата}".into(), number: Number::End, ..Default::default() };
        assert_eq!(names(&r, &v[..2]), ["Море 2026-12-05 01.jpg", "Море 2026-12-05 02.tar.gz"]);
        let r = Rule { before: "{n}_".into(), after: " {год} {чужое} {".into(), case: Case::Lower, ..Default::default() };
        assert_eq!(names(&r, &v[..1]), ["01_img_0101 2026 {чужое} {.jpg"]);
        let r = Rule { case: Case::First, ..Default::default() };
        assert_eq!(names(&r, &["оТЧЁТ.Doc"]), ["Отчёт.Doc"]);
        assert_eq!(names(&Rule::default(), &[" a .txt"]), [" a .txt"]);
        let r = Rule { find: "a".into(), number: Number::Start, ..Default::default() };
        assert_eq!(names(&r, &["a.txt"; 1]), ["01.txt"]);
        assert!(names(&Rule { number: Number::Start, ..Default::default() }, &["x"; 120])[7].starts_with("008 "));
    }

    #[test]
    fn notices_trouble() {
        let v = items(&["a.txt", "b.txt", "c.txt"]);
        let taken: Taken = [(PathBuf::from("/фото/Море"), key("new.txt"))].into();
        let t = |r: Rule| r.plan(&v, &taken).into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(t(Rule::default()), [None; 3]);
        assert_eq!(t(Rule { with: "x".into(), ..Default::default() }), [Some(Trouble::Twice); 3]);
        assert_eq!(t(Rule { find: "a".into(), with: "new".into(), ..Default::default() }), [Some(Trouble::Taken), None, None]);
        assert_eq!(t(Rule { find: "a".into(), with: "b".into(), ..Default::default() }), [Some(Trouble::Twice), Some(Trouble::Twice), None]);
        assert_eq!(t(Rule { find: "a".into(), with: "x/y".into(), ..Default::default() })[0], Some(Trouble::Bad));
        assert_eq!(t(Rule { find: "a".into(), ..Default::default() })[0], Some(Trouble::Bad), "пустое имя");
    }

    #[test]
    fn reads_neighbours() {
        let d = tempfile::tempdir().unwrap();
        for n in ["a.txt", "b.txt"] {
            std::fs::write(d.path().join(n), "").unwrap();
        }
        let (v, taken) = load(&[d.path().join("a.txt")], &CancellationToken::new()).unwrap();
        assert!(v[0].date.is_some() && !v[0].is_dir);
        assert_eq!(taken, [(d.path().to_path_buf(), "b.txt".to_string())].into());
    }
}
