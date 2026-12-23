//! Якорная модель выделения, как в проводниках ОС.
//!
//! Выделение — объединение трёх слоёв:
//! * `sticky` — отмечено вручную через `Space`, переживает обычное движение курсора;
//! * `base`   — зафиксированные диапазоны (`Ctrl+a`, прошлые `Shift`-диапазоны);
//! * `range`  — текущий диапазон от якоря до курсора, пересчитывается на каждый `Shift+↑/↓`.
//!
//! Слои хранят пути, а не индексы, поэтому пересортировка и обновление каталога
//! выделение не сбивают.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Default, Debug, Clone)]
pub struct Selection {
    sticky: HashSet<PathBuf>,
    base: HashSet<PathBuf>,
    range: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
}

impl Selection {
    pub fn contains(&self, p: &Path) -> bool {
        self.sticky.contains(p) || self.base.contains(p) || self.range.contains(p)
    }

    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn is_empty(&self) -> bool {
        self.sticky.is_empty() && self.base.is_empty() && self.range.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        let base = self.base.iter().filter(|p| !self.sticky.contains(*p));
        let range = self
            .range
            .iter()
            .filter(|p| !self.sticky.contains(*p) && !self.base.contains(*p));
        self.sticky.iter().chain(base).chain(range)
    }

    /// `Esc`.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// `Ctrl+a`.
    pub fn select_all(&mut self, items: impl IntoIterator<Item = PathBuf>) {
        self.commit();
        self.base.extend(items);
    }

    /// `Shift+↑/↓`: курсор идёт `from → to`, диапазон натянут между якорем и `to`.
    pub fn extend(&mut self, items: &[&Path], from: usize, to: usize) {
        if items.is_empty() {
            return;
        }
        let last = items.len() - 1;
        let (from, to) = (from.min(last), to.min(last));
        let known = self
            .anchor
            .as_ref()
            .and_then(|a| items.iter().position(|p| *p == a.as_path()));
        let anchor = known.unwrap_or_else(|| {
            // якоря нет или файл исчез: начинаем новый диапазон, старый сохраняем
            self.commit();
            self.anchor = Some(items[from].to_path_buf());
            from
        });
        let (a, b) = (anchor.min(to), anchor.max(to));
        self.range = items[a..=b].iter().map(|p| p.to_path_buf()).collect();
    }

    /// `Ctrl+↑/↓`: курсор уходит, выделенное остаётся, следующий `Shift` начнёт новый диапазон.
    pub fn commit(&mut self) {
        self.base.extend(self.range.drain());
        self.anchor = None;
    }

    /// Обычное движение: сбрасывает диапазоны, но не отметки `Space`.
    pub fn plain_move(&mut self, clear: bool) {
        if clear {
            self.base.clear();
            self.range.clear();
            self.anchor = None;
        } else {
            self.commit();
        }
    }

    /// `Space`.
    pub fn toggle(&mut self, p: &Path) {
        self.commit();
        if self.contains(p) {
            self.sticky.remove(p);
            self.base.remove(p);
        } else {
            self.sticky.insert(p.to_path_buf());
        }
    }

    /// Забывает исчезнувшие файлы.
    pub fn retain(&mut self, exists: impl Fn(&Path) -> bool) {
        for s in [&mut self.sticky, &mut self.base, &mut self.range] {
            s.retain(|p| exists(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<PathBuf> {
        (0..10).map(|i| PathBuf::from(format!("f{i}"))).collect()
    }
    fn got(s: &Selection) -> Vec<String> {
        let mut v: Vec<_> = s.iter().map(|p| p.display().to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn shift_grows_shrinks_and_crosses_anchor() {
        let f = files();
        let r: Vec<&Path> = f.iter().map(|p| p.as_path()).collect();
        let mut s = Selection::default();
        s.extend(&r, 3, 4);
        s.extend(&r, 4, 5);
        assert_eq!(got(&s), ["f3", "f4", "f5"]);
        s.extend(&r, 5, 4);
        assert_eq!(got(&s), ["f3", "f4"]);
        s.extend(&r, 4, 3);
        s.extend(&r, 3, 2);
        assert_eq!(got(&s), ["f2", "f3"]);
    }

    #[test]
    fn ctrl_skips_and_shift_starts_new_range() {
        let f = files();
        let r: Vec<&Path> = f.iter().map(|p| p.as_path()).collect();
        let mut s = Selection::default();
        s.extend(&r, 0, 1);
        s.commit(); // Ctrl+↓ ×3: курсор 1 → 4
        s.commit();
        s.commit();
        assert_eq!(got(&s), ["f0", "f1"]);
        s.extend(&r, 4, 5);
        s.extend(&r, 5, 6);
        assert_eq!(got(&s), ["f0", "f1", "f4", "f5", "f6"]);
        // сужение второго диапазона не трогает первый
        s.extend(&r, 6, 5);
        assert_eq!(got(&s), ["f0", "f1", "f4", "f5"]);
    }

    #[test]
    fn select_all_plain_move_and_esc() {
        let f = files();
        let mut s = Selection::default();
        s.select_all(f.clone());
        assert_eq!(s.len(), 10);
        s.plain_move(false);
        assert_eq!(s.len(), 10);
        s.plain_move(true);
        assert!(s.is_empty());
        s.select_all(f);
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn space_marks_survive_plain_move() {
        let f = files();
        let r: Vec<&Path> = f.iter().map(|p| p.as_path()).collect();
        let mut s = Selection::default();
        s.toggle(&f[1]);
        s.extend(&r, 3, 4);
        s.plain_move(true);
        assert_eq!(got(&s), ["f1"]);
        s.toggle(&f[1]);
        assert!(s.is_empty());
    }

    #[test]
    fn range_follows_files_after_resort() {
        let f = files();
        let mut r: Vec<&Path> = f.iter().map(|p| p.as_path()).collect();
        let mut s = Selection::default();
        s.extend(&r, 2, 3);
        r.reverse(); // f3 теперь на 6, f2 на 7
        assert_eq!(got(&s), ["f2", "f3"]);
        s.extend(&r, 6, 5);
        assert_eq!(got(&s), ["f2", "f3", "f4"]);
    }

    #[test]
    fn overlapping_layers_count_once() {
        let f = files();
        let r: Vec<&Path> = f.iter().map(|p| p.as_path()).collect();
        let mut s = Selection::default();
        s.toggle(&f[0]);
        s.extend(&r, 0, 1);
        s.commit();
        s.extend(&r, 1, 2);
        assert_eq!(s.len(), 3);
        s.retain(|p| p != Path::new("f0"));
        assert_eq!(got(&s), ["f1", "f2"]);
    }
}
