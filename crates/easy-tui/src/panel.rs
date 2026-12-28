//! Файловая панель: список, курсор, выделение, фильтр.
use easy_tui_core::entry::{self, Entry, Sort};
use easy_tui_core::selection::Selection;
use easy_tui_core::CancellationToken;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

pub struct Panel {
    pub id: u64,
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    /// Индексы видимых записей: с учётом фильтра и скрытых файлов.
    pub view: Vec<usize>,
    pub cursor: usize,
    pub offset: usize,
    pub sel: Selection,
    pub sort: Sort,
    /// Порядок, который был до входа в корзину.
    pub sort_before: Option<Sort>,
    pub filter: String,
    pub search: String,
    pub show_hidden: bool,
    /// Номер последнего запроса: ответы на прошлые отбрасываются.
    pub gen: u64,
    pub cancel: CancellationToken,
    pub loading: bool,
    /// На какой файл встать после загрузки.
    pub focus: Option<PathBuf>,
    pub dir_mtime: Option<SystemTime>,
    /// Где стоял курсор в уже посещённых каталогах.
    pub memory: HashMap<PathBuf, PathBuf>,
    pub git: Option<easy_tui_core::git::Status>,
    /// Папка, для которой git сейчас работает, и когда спросить его снова.
    pub git_busy: Option<(PathBuf, CancellationToken)>,
    pub git_next: Instant,
}

impl Panel {
    pub fn new(id: u64, path: PathBuf, sort: Sort, show_hidden: bool) -> Panel {
        Panel {
            id,
            path,
            entries: vec![],
            view: vec![],
            cursor: 0,
            offset: 0,
            sel: Selection::default(),
            sort,
            sort_before: None,
            filter: String::new(),
            search: String::new(),
            show_hidden,
            gen: 0,
            cancel: CancellationToken::new(),
            loading: false,
            focus: None,
            dir_mtime: None,
            memory: HashMap::new(),
            git: None,
            git_busy: None,
            git_next: Instant::now(),
        }
    }

    pub fn current(&self) -> Option<&Entry> {
        self.view.get(self.cursor).map(|i| &self.entries[*i])
    }

    /// Выделенные файлы в порядке списка, а без выделения — файл под курсором.
    pub fn targets(&self) -> Vec<PathBuf> {
        if self.sel.is_empty() {
            return self.current().map(|e| e.path.clone()).into_iter().collect();
        }
        self.entries.iter().filter(|e| self.sel.contains(&e.path)).map(|e| e.path.clone()).collect()
    }

    pub fn rebuild(&mut self) {
        let cur = self.focus.clone().or_else(|| self.current().map(|e| e.path.clone()));
        let f = self.filter.to_lowercase();
        self.view = (0..self.entries.len())
            .filter(|i| {
                let e = &self.entries[*i];
                (self.show_hidden || !e.hidden) && (f.is_empty() || e.name.to_lowercase().contains(&f))
            })
            .collect();
        let at = cur.and_then(|p| self.view.iter().position(|i| self.entries[*i].path == p));
        if at.is_some() {
            self.focus = None;
        }
        self.cursor = at.unwrap_or(self.cursor).min(self.view.len().saturating_sub(1));
    }

    pub fn resort(&mut self) {
        let cur = self.current().map(|e| e.path.clone());
        entry::sort(&mut self.entries, self.sort);
        self.view.clear();
        if self.focus.is_none() {
            self.focus = cur;
        }
        self.rebuild();
        self.focus = None;
    }

    pub fn set_entries(&mut self, path: PathBuf, entries: Vec<Entry>) {
        if path != self.path {
            if let Some(e) = self.current() {
                self.memory.insert(self.path.clone(), e.path.clone());
            }
            if self.focus.is_none() {
                self.focus = self.memory.get(&path).cloned();
            }
            self.path = path;
            self.git = None;
            self.git_next = Instant::now();
            self.sel.clear();
            self.filter.clear();
            self.search.clear();
            self.cursor = 0;
            self.offset = 0;
        } else if self.focus.is_none() {
            self.focus = self.current().map(|e| e.path.clone());
        }
        self.entries = entries;
        self.view.clear();
        self.rebuild();
        self.focus = None;
        if !self.sel.is_empty() {
            let have: std::collections::HashSet<&Path> = self.entries.iter().map(|e| e.path.as_path()).collect();
            self.sel.retain(|p| have.contains(p));
        }
        self.loading = false;
    }

    fn step(&self, d: isize) -> usize {
        let last = self.view.len().saturating_sub(1) as isize;
        (self.cursor as isize + d).clamp(0, last) as usize
    }

    pub fn go(&mut self, to: usize, clear: bool) {
        self.sel.plain_move(clear);
        self.cursor = to.min(self.view.len().saturating_sub(1));
    }
    pub fn by(&mut self, d: isize, clear: bool) {
        self.go(self.step(d), clear);
    }
    pub fn skip(&mut self, d: isize) {
        self.sel.commit();
        self.cursor = self.step(d);
    }
    pub fn extend(&mut self, d: isize) {
        let to = self.step(d);
        let paths: Vec<&Path> = self.view.iter().map(|i| self.entries[*i].path.as_path()).collect();
        self.sel.extend(&paths, self.cursor, to);
        self.cursor = to;
    }

    pub fn is_match(&self, e: &Entry) -> bool {
        !self.search.is_empty() && e.name.to_lowercase().contains(&self.search.to_lowercase())
    }

    /// Следующее совпадение по кругу. `here` — засчитывать и строку под курсором.
    pub fn find(&mut self, back: bool, here: bool) -> bool {
        let n = self.view.len();
        for i in (if here { 0 } else { 1 })..=n {
            let k = if back { (self.cursor + n - i) % n.max(1) } else { (self.cursor + i) % n.max(1) };
            if self.view.get(k).is_some_and(|x| self.is_match(&self.entries[*x])) {
                self.sel.commit();
                self.cursor = k;
                return true;
            }
        }
        false
    }

    /// Держит курсор в окне высотой `h`.
    pub fn scroll(&mut self, h: usize) {
        let pad = if h > 8 { 3 } else { 0 };
        if self.cursor < self.offset + pad {
            self.offset = self.cursor.saturating_sub(pad);
        }
        if self.cursor + pad >= self.offset + h {
            self.offset = (self.cursor + pad + 1).saturating_sub(h);
        }
        self.offset = self.offset.min(self.view.len().saturating_sub(h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use easy_tui_core::entry::SortBy;

    fn panel(names: &[&str]) -> (tempfile::TempDir, Panel) {
        let d = tempfile::tempdir().unwrap();
        for n in names {
            std::fs::write(d.path().join(n), n).unwrap();
        }
        let sort = Sort { by: SortBy::Name, invert: false, dirs_first: true };
        let mut p = Panel::new(1, "/".into(), sort, false);
        load(&mut p, d.path());
        (d, p)
    }
    fn load(p: &mut Panel, d: &Path) {
        let mut v = entry::read_dir(d, &CancellationToken::new()).unwrap();
        entry::sort(&mut v, p.sort);
        p.set_entries(d.into(), v);
    }

    #[test]
    fn cursor_and_selection_survive_reload() {
        let (d, mut p) = panel(&["a", "b", "c", "d", ".h"]);
        assert_eq!(p.view.len(), 4);
        p.by(1, true);
        p.extend(1);
        assert_eq!((p.cursor, p.targets().len()), (2, 2));
        std::fs::remove_file(d.path().join("b")).unwrap();
        std::fs::write(d.path().join("aa"), "").unwrap();
        load(&mut p, d.path());
        assert_eq!(p.current().unwrap().name, "c");
        assert_eq!(p.targets(), [d.path().join("c")]);
    }

    #[test]
    fn filter_and_search() {
        let (_d, mut p) = panel(&["Foo.txt", "bar", "foo2", "zoo"]);
        p.filter = "FOO".into();
        p.rebuild();
        assert_eq!(p.view.len(), 2);
        p.filter.clear();
        p.rebuild();
        p.search = "oo".into();
        p.go(0, true);
        assert!(p.find(false, false));
        let first = p.cursor;
        assert!(p.find(false, false) && p.cursor != first);
        assert!(p.find(true, false) && p.cursor == first);
        p.search = "нет".into();
        assert!(!p.find(false, true));
    }

    #[test]
    fn empty_panel_is_safe() {
        let (_d, mut p) = panel(&[]);
        p.by(5, true);
        p.extend(1);
        p.skip(-1);
        p.find(true, false);
        p.scroll(10);
        assert!(p.current().is_none() && p.targets().is_empty());
    }
}
