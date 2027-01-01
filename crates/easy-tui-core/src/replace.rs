//! Замена текста в файлах: точечные правки, каждую из которых можно вернуть.
use crate::fsops::{self, Ctx};
use crate::{save, tr, trf, undo::Step};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

/// В строке `line` (с единицы), начиная с байта `at`, стоит `old`, должно стать `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub line: usize,
    pub at: usize,
    pub old: String,
    pub new: String,
}

/// Правки одного файла по порядку.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    pub path: PathBuf,
    pub edits: Vec<Edit>,
}

/// Новое содержимое и правки, которые вернут прежнее. `None` — на нужных местах уже другой текст.
fn patched(text: &[u8], edits: &[Edit]) -> Option<(Vec<u8>, Vec<Edit>)> {
    let (mut out, mut back) = (Vec::with_capacity(text.len()), Vec::with_capacity(edits.len()));
    let mut rest = edits.iter().peekable();
    for (i, l) in text.split_inclusive(|b| *b == b'\n').enumerate() {
        let (start, mut from) = (out.len(), 0);
        while let Some(e) = rest.next_if(|e| e.line == i + 1) {
            let end = e.at.checked_add(e.old.len())?;
            if e.at < from || l.get(e.at..end)? != e.old.as_bytes() {
                return None;
            }
            out.extend(&l[from..e.at]);
            back.push(Edit { line: e.line, at: out.len() - start, old: e.new.clone(), new: e.old.clone() });
            out.extend(e.new.as_bytes());
            from = end;
        }
        out.extend(&l[from..]);
    }
    rest.peek().is_none().then_some((out, back))
}

/// Правит файл целиком или не трогает вовсе. Возвращает обратную правку.
pub fn apply(p: &Patch, keep: usize) -> Result<Patch> {
    let changed = || trf!("«{}»: файл успел измениться, не тронут", "“{}” has changed meanwhile and was left alone", p.path.display());
    let now = fs::read(&p.path).with_context(|| p.path.display().to_string())?;
    let Some((new, back)) = patched(&now, &p.edits) else { bail!(changed()) };
    if !save::save(&p.path, &now, &new, false, keep).with_context(|| p.path.display().to_string())? {
        bail!(changed());
    }
    Ok(Patch { path: p.path.clone(), edits: back })
}

pub fn run(v: &[Patch], keep: usize, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    ctx.progress.total.store(v.len() as u64, Relaxed);
    let (mut out, mut errs) = (vec![], vec![]);
    for p in v {
        ctx.check()?;
        match apply(p, keep) {
            Ok(back) => {
                ctx.undo.lock().unwrap().push(Step::Edited(back));
                out.push(p.path.clone());
            }
            Err(e) => errs.push(format!("{e:#}")),
        }
        ctx.progress.done.fetch_add(1, Relaxed);
    }
    fsops::finish(errs)?;
    Ok(out)
}

pub fn about(p: &Patch) -> String {
    let name = |p: &Path| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
    trf!("вернуть текст: {} (замен: {})", "put the text back: {} (changes: {})", name(&p.path), p.edits.len())
}

pub fn title() -> &'static str {
    tr!("Вернуть прежний текст", "Undo replace")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(line: usize, at: usize, old: &str, new: &str) -> Edit {
        Edit { line, at, old: old.into(), new: new.into() }
    }

    #[test]
    fn changes_and_returns() {
        let t = "раз один раз\r\nдва\nраз".as_bytes();
        let v = [e(1, 0, "раз", "три"), e(1, 16, "раз", ""), e(3, 0, "раз", "четыре")];
        let (new, back) = patched(t, &v).unwrap();
        assert_eq!(String::from_utf8_lossy(&new), "три один \r\nдва\nчетыре");
        let (old, again) = patched(&new, &back).unwrap();
        assert_eq!((old.as_slice(), again.as_slice()), (t, &v[..]));
    }

    #[test]
    fn touches_only_the_known_text() {
        let t = b"abc\nabc\n";
        for bad in [vec![e(1, 1, "x", "y")], vec![e(3, 0, "abc", "")], vec![e(1, 2, "c\n\n", "")], vec![e(1, 0, "ab", "x"), e(1, 1, "b", "y")], vec![e(2, usize::MAX, "a", "b")]] {
            assert_eq!(patched(t, &bad), None, "{bad:?}");
        }
        // чужие байты вокруг остаются как были
        assert_eq!(patched(b"\xcf\xf0 a \xff", &[e(1, 3, "a", "b")]).unwrap().0, b"\xcf\xf0 b \xff");
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        fs::write(&p, "один").unwrap();
        let x = Patch { path: p.clone(), edits: vec![e(1, 0, "один", "два")] };
        let back = apply(&x, 0).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "два");
        assert!(apply(&x, 0).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "два");
        apply(&back, 0).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "один");
    }
}
