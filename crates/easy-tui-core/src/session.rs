//! Открытые панели: с них программа начинает в следующий раз.
use crate::entry::SortBy;
use crate::state;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub path: PathBuf,
    /// Файл под курсором.
    pub file: Option<PathBuf>,
    pub sort: SortBy,
    pub invert: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub tabs: Vec<Tab>,
    pub active: usize,
}

/// Больше панелей руками не открывают: файл испорчен.
const MAX: usize = 50;

pub fn default_file() -> Option<PathBuf> {
    state::file("panels.json")
}

impl Session {
    pub fn load(p: &Path) -> Session {
        let mut s: Session = std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        s.tabs.truncate(MAX);
        s.active = s.active.min(s.tabs.len().saturating_sub(1));
        s
    }

    /// Имя не в UTF-8 в JSON не записать: такие панели пропускаются.
    pub fn save(&self, p: &Path) -> std::io::Result<()> {
        let mut s = self.clone();
        for t in &mut s.tabs {
            t.file = t.file.take().filter(|f| f.to_str().is_some());
        }
        let before = s.tabs.iter().take(self.active).filter(|t| t.path.to_str().is_none()).count();
        s.active -= before;
        s.tabs.retain(|t| t.path.to_str().is_some());
        state::write(p, &serde_json::to_vec(&s)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_garbage() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("sub").join("panels.json");
        assert_eq!(Session::load(&f), Session::default());
        let tab = |p: &str| Tab { path: p.into(), file: Some(format!("{p}/я").into()), sort: SortBy::Size, invert: true, hidden: false };
        let s = Session { tabs: vec![tab("/a"), tab("/b")], active: 1 };
        s.save(&f).unwrap();
        assert_eq!(Session::load(&f), s);
        std::fs::write(&f, "{\"tabs\": 5}").unwrap();
        assert_eq!(Session::load(&f), Session::default());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = Tab { path: std::ffi::OsStr::from_bytes(b"/\xff").into(), ..tab("/x") };
            Session { tabs: vec![bad, tab("/b")], active: 1 }.save(&f).unwrap();
            let s = Session::load(&f);
            assert_eq!((s.tabs.len(), s.active), (1, 0));
        }
    }
}
