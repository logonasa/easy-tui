//! Частые папки: где бывают чаще и недавно, те выше.
use crate::state::{self, lock};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const KEEP: usize = 1000;
/// Сумма посещений, после которой старые папки начинают забываться.
const TOTAL: f64 = 5000.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub path: PathBuf,
    visits: f64,
    /// Секунды Unix.
    last: i64,
}

pub fn default_file() -> Option<PathBuf> {
    state::file("folders.json")
}

impl Folder {
    fn weight(&self, now: i64) -> f64 {
        self.visits
            * match now - self.last {
                i64::MIN..3600 => 4.0,
                3600..86_400 => 2.0,
                86_400..604_800 => 1.0,
                _ => 0.4,
            }
    }
}

pub fn read(p: &Path) -> Vec<Folder> {
    fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Меняет файл под замком: окон easy-tui может быть несколько.
fn change(p: &Path, f: impl FnOnce(&mut Vec<Folder>)) {
    let Some(_guard) = lock(p) else { return };
    let mut v = read(p);
    f(&mut v);
    if let Ok(b) = serde_json::to_vec(&v) {
        let _ = state::write(p, &b);
    }
}

pub fn visit(p: &Path, dir: &Path) {
    if dir.to_str().is_none() {
        return;
    }
    let now = crate::undo::now();
    change(p, |v| {
        match v.iter_mut().find(|f| f.path == dir) {
            Some(f) => (f.visits, f.last) = (f.visits + 1.0, now),
            None => v.push(Folder { path: dir.into(), visits: 1.0, last: now }),
        }
        if v.iter().map(|f| f.visits).sum::<f64>() > TOTAL {
            v.iter_mut().for_each(|f| f.visits *= 0.9);
            v.retain(|f| f.visits >= 0.5);
        }
        if v.len() > KEEP {
            v.sort_by(|a, b| b.weight(now).total_cmp(&a.weight(now)));
            v.truncate(KEEP);
        }
    });
}

pub fn forget(p: &Path, dir: &Path) {
    change(p, |v| v.retain(|f| f.path != dir));
}

/// Варианты запроса: как набрано, забытая английская раскладка и русские буквы вместо латинских.
fn variants(q: &str) -> Vec<String> {
    let q = q.to_lowercase();
    let mut v = vec![q.clone()];
    if q.chars().any(|c| ('а'..='ё').contains(&c)) {
        v.push(q.chars().map(|c| crate::keymap::from_cyrillic(c).unwrap_or(c)).collect());
        v.push(q.chars().map(sound).collect());
    }
    v
}

fn sound(c: char) -> String {
    const RU: &str = "абвгдеёжзийклмнопрстуфхцчшщъыьэюя";
    const EN: &str = "a b v g d e e zh z i y k l m n o p r s t u f h c ch sh sch _ y _ e yu ya";
    match RU.chars().position(|r| r == c).and_then(|i| EN.split(' ').nth(i)) {
        Some("_") => String::new(),
        Some(s) => s.into(),
        None => c.into(),
    }
}

/// Насколько папка подходит под слова запроса; `None` — не подходит.
fn fits(path: &str, words: &[&str]) -> Option<f64> {
    let low = path.to_lowercase();
    let start = low.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let mut at = 0;
    for (n, w) in words.iter().enumerate() {
        // последнее слово ищем с конца: им обычно называют саму папку
        let i = if n + 1 == words.len() { low[at..].rfind(w) } else { low[at..].find(w) }?;
        at += i + w.len();
    }
    let last = words.last()?;
    let name = &low[start..];
    Some(match name {
        n if n == *last => 8.0,
        n if n.starts_with(last) => 4.0,
        n if n.contains(last) => 2.0,
        _ => 0.5,
    })
}

/// Подходящие папки, лучшие сверху. Слова ищутся по порядку: «use dist» находит `/home/user/easy-tui/dist`.
pub fn search(v: &[Folder], query: &str, now: i64) -> Vec<PathBuf> {
    let q = variants(query);
    let q: Vec<Vec<&str>> = q.iter().map(|s| s.split_whitespace().collect()).collect();
    let mut out: Vec<(f64, &Folder)> = v
        .iter()
        .filter_map(|f| {
            let s = f.path.to_str()?;
            let k = if q[0].is_empty() { 1.0 } else { q.iter().filter_map(|w| fits(s, w)).fold(0.0, f64::max) };
            (k > 0.0).then(|| (k * f.weight(now), f))
        })
        .collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    out.into_iter().map(|x| x.1.path.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_forgets() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("folders.json");
        for p in ["/a", "/b", "/a"] {
            visit(&f, Path::new(p));
        }
        let v = read(&f);
        assert_eq!(search(&v, "", crate::undo::now()), [PathBuf::from("/a"), "/b".into()]);
        forget(&f, Path::new("/a"));
        assert_eq!(read(&f).len(), 1);
        std::fs::write(&f, "не json").unwrap();
        assert!(read(&f).is_empty());
    }

    #[test]
    fn finds_by_a_few_letters() {
        let now = 1_000_000_000;
        let f = |p: &str, visits: f64, age: i64| Folder { path: p.into(), visits, last: now - age };
        let v = [
            f("/home/user/easy-tui", 9.0, 100),
            f("/home/user/easy-tui/dist", 3.0, 100),
            f("/home/user/Документы", 1.0, 100),
            f("/srv/dist-old", 30.0, 9_000_000),
        ];
        let first = |q: &str| search(&v, q, now).first().map(|p| p.display().to_string());
        for q in ["dist", "дист", "вшые", "use dist", "DIST"] {
            assert_eq!(first(q).as_deref(), Some("/home/user/easy-tui/dist"), "{q}");
        }
        assert_eq!(first("easy").as_deref(), Some("/home/user/easy-tui"));
        assert_eq!(first("доку").as_deref(), Some("/home/user/Документы"));
        assert_eq!(first("dist use"), None);
        assert_eq!(first("").as_deref(), Some("/home/user/easy-tui"));
    }
}
