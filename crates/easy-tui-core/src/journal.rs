//! Журнал отмены на диске: действия можно вернуть и после перезапуска.
//! Окон может быть несколько, поэтому файл меняется под блокировкой, а отменить одно действие дважды нельзя.
use crate::state::{self, lock};
use crate::undo::Step;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const KEEP: usize = 50;
/// Месяц: дальше файлы на диске уже другие.
const MAX_AGE: i64 = 30 * 24 * 3600;
/// Смена прав у миллиона файлов на диск не пишется, она отменяется только до выхода.
const MAX_ENTRY: usize = 4 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    id: String,
    /// Секунды Unix.
    pub time: i64,
    /// Сколько раз отмена уже не удалась.
    pub tries: u8,
    pub steps: Vec<Step>,
    #[serde(skip)]
    saved: bool,
    /// Осталось от прошлого запуска.
    #[serde(skip)]
    pub old: bool,
}

pub enum Taken {
    Entry(Entry),
    /// Это действие уже отменили в другом окне.
    Gone,
    Empty,
}

pub struct Journal {
    file: Option<PathBuf>,
    entries: Vec<Entry>,
    count: u64,
}

pub fn default_file() -> Option<PathBuf> {
    state::file("undo.json")
}

fn read(p: &Path) -> Vec<Entry> {
    let Ok(text) = fs::read_to_string(p) else { return vec![] };
    let v: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap_or_default();
    let now = crate::undo::now();
    // запись от другой версии программы не должна испортить остальные
    v.into_iter()
        .filter_map(|x| serde_json::from_value::<Entry>(x).ok())
        .filter(|e| now - e.time < MAX_AGE)
        .map(|e| Entry { saved: true, old: true, ..e })
        .collect()
}

fn write(p: &Path, v: &[Entry]) -> std::io::Result<()> {
    state::write(p, &serde_json::to_vec(v)?)
}

impl Journal {
    pub fn load(file: Option<PathBuf>) -> Journal {
        let entries = file.as_deref().map(read).unwrap_or_default();
        Journal { file, entries, count: 0 }
    }

    pub fn last(&self) -> Option<&Entry> {
        self.entries.last()
    }

    /// Последнее действие, кроме удалений, которые уже вернули из самой корзины.
    pub fn last_useful(&mut self) -> Option<&Entry> {
        let back = |s: &Step| matches!(s, Step::Trashed { was, .. } if was.symlink_metadata().is_ok());
        while self.entries.last().is_some_and(|e| e.steps.iter().all(back)) {
            self.take();
        }
        self.entries.last()
    }

    pub fn push(&mut self, steps: Vec<Step>, tries: u8) {
        // то, что не вернулось дважды, больше не загораживает более ранние действия
        if steps.is_empty() || tries >= 2 {
            return;
        }
        self.count += 1;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let id = format!("{}-{nanos}-{}", std::process::id(), self.count);
        let mut e = Entry { id, time: crate::undo::now(), tries, steps, saved: false, old: false };
        // имя не в UTF-8 в JSON не записать: такое действие помнится только до выхода
        let fits = serde_json::to_vec(&e).is_ok_and(|v| v.len() <= MAX_ENTRY);
        if let Some((p, _guard)) = self.file.as_ref().filter(|_| fits).and_then(|p| Some((p, lock(p)?))) {
            let mut v = read(p);
            v.push(e.clone());
            v.drain(..v.len().saturating_sub(KEEP));
            e.saved = write(p, &v).is_ok();
        }
        self.entries.push(e);
        self.entries.drain(..self.entries.len().saturating_sub(KEEP));
    }

    /// Забирает последнее действие, чтобы его отменить.
    pub fn take(&mut self) -> Taken {
        let Some(e) = self.entries.pop() else { return Taken::Empty };
        let Some((p, _guard)) = self.file.as_ref().filter(|_| e.saved).and_then(|p| Some((p, lock(p)?))) else {
            return Taken::Entry(e);
        };
        let mut v = read(p);
        let n = v.len();
        v.retain(|x| x.id != e.id);
        if v.len() == n && n < KEEP {
            return Taken::Gone;
        }
        let _ = write(p, &v);
        Taken::Entry(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(n: &str) -> Vec<Step> {
        vec![Step::Moved { from: format!("/a/{n}").into(), to: format!("/b/{n}").into() }]
    }
    fn took(j: &mut Journal) -> Option<Vec<Step>> {
        match j.take() {
            Taken::Entry(e) => Some(e.steps),
            _ => None,
        }
    }

    #[test]
    fn survives_restart_and_two_windows() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/undo.json");
        let f = Some(p.clone());
        let mut a = Journal::load(f.clone());
        a.push(step("1"), 0);
        a.push(vec![Step::Trashed { was: "/я".into(), at: None, since: 5 }], 0);
        let mut b = Journal::load(f.clone());
        assert!(b.last().unwrap().old);
        a.push(step("3"), 0);
        assert_eq!(took(&mut b).unwrap(), [Step::Trashed { was: "/я".into(), at: None, since: 5 }]);
        // запись другого окна на месте, а отменённое второй раз не отменить
        assert_eq!(Journal::load(f.clone()).last().unwrap().steps, step("3"));
        assert_eq!(took(&mut a).unwrap(), step("3"));
        assert!(matches!(a.take(), Taken::Gone));
        assert_eq!(took(&mut a).unwrap(), step("1"));
        assert!(matches!(a.take(), Taken::Empty) && Journal::load(f.clone()).last().is_none());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::MetadataExt::mode(&fs::metadata(p).unwrap()) & 0o777, 0o600);
    }

    #[test]
    fn skips_what_is_back_in_place() {
        let d = tempfile::tempdir().unwrap();
        let (here, gone) = (d.path().join("here"), d.path().join("gone"));
        fs::write(&here, "").unwrap();
        let del = |v: &[&PathBuf]| v.iter().map(|p| Step::Trashed { was: (*p).clone(), at: None, since: 5 }).collect::<Vec<_>>();
        let mut j = Journal::load(None);
        j.push(step("1"), 0);
        j.push(del(&[&here, &gone]), 0);
        j.push(del(&[&here]), 0);
        // часть файлов ещё в корзине — действие остаётся
        assert_eq!(j.last_useful().unwrap().steps.len(), 2);
        fs::write(&gone, "").unwrap();
        assert_eq!(j.last_useful().unwrap().steps, step("1"));
    }

    #[test]
    fn tolerates_bad_file_and_no_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("undo.json");
        fs::write(&p, format!(r#"[{{"id":"x","time":{0},"tries":0,"steps":[{{"Future":1}}]}},{{"id":"old","time":1,"tries":0,"steps":[]}}]"#, crate::undo::now())).unwrap();
        let mut j = Journal::load(Some(p.clone()));
        assert!(j.last().is_none());
        fs::write(&p, "мусор").unwrap();
        j.push(step("1"), 0);
        j.push(step("2"), 2);
        assert_eq!(Journal::load(Some(p)).last().unwrap().steps, step("1"));
        let mut m = Journal::load(None);
        for i in 0..60 {
            m.push(step(&i.to_string()), 0);
        }
        assert_eq!((m.entries.len(), took(&mut m).unwrap()), (KEEP, step("59")));
    }
}
