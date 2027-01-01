//! Порядок в папке: какие файлы по каким папкам разложить. Здесь только план, переносит `fsops::put_into`.
use crate::{entry, places, tr, trf, CancellationToken};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Datelike, Local, NaiveDate};
use serde::Deserialize;
use std::fs;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub folder: String,
    #[serde(default)]
    pub ext: Vec<String>,
    #[serde(default)]
    pub name: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default)]
    pub keep_days: u32,
    #[serde(rename = "rule", default)]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    /// Куда: полный путь папки.
    pub folder: PathBuf,
    /// Часть пути папки, которая у файлов группы разная: формат, месяц.
    pub sub: String,
}

/// Файлы одного правила.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub name: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub groups: Vec<Group>,
    /// Появились недавно.
    pub fresh: usize,
    /// Ещё скачиваются.
    pub unfinished: usize,
    /// Ни одно правило не подошло.
    pub other: usize,
}

/// Правила из `tidy.toml`; файла нет — встроенные.
pub fn rules(dir: &Path) -> Result<Rules> {
    let p = dir.join("tidy.toml");
    let text = match fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::config::shipped()[3].to_string(),
        Err(e) => return Err(e).with_context(|| p.display().to_string()),
    };
    let r: Rules = toml::from_str(&text).map_err(|e| {
        let line = text[..e.span().map_or(0, |s| s.start.min(text.len()))].matches('\n').count() + 1;
        anyhow!("{}", trf!("ошибка в tidy.toml, строка {line}: {}", "error in tidy.toml, line {line}: {}", e.message()))
    })?;
    for x in &r.rules {
        let f = Path::new(&x.folder);
        if x.folder.trim().is_empty() || f.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("{}", trf!("ошибка в tidy.toml: папка «{}» не подходит", "error in tidy.toml: folder “{}” cannot be used", x.folder));
        }
    }
    Ok(r)
}

fn plain(s: &str) -> Vec<char> {
    s.nfc().flat_map(char::to_lowercase).collect()
}

/// `*` — любые знаки, `?` — один.
fn like(p: &[char], s: &[char]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < s.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == s[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((a, b)) = star {
            star = Some((a, b + 1));
            (i, j) = (a + 1, b + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

impl Rule {
    fn fits(&self, name: &str, ext: &str) -> bool {
        (self.ext.is_empty() || self.ext.iter().any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext)))
            && (self.name.is_empty() || self.name.iter().any(|n| like(&plain(n), &plain(name))))
    }
}

/// Дата съёмки из самого снимка.
pub(crate) fn taken(p: &Path) -> Option<NaiveDate> {
    let mut f = BufReader::new(fs::File::open(p).ok()?);
    let e = exif::Reader::new().read_from_container(&mut f).ok()?;
    let v = [exif::Tag::DateTimeOriginal, exif::Tag::DateTime].iter().find_map(|t| e.get_field(*t, exif::In::PRIMARY))?;
    let exif::Value::Ascii(a) = &v.value else { return None };
    let d = exif::DateTime::from_ascii(a.first()?).ok()?;
    // у камеры без настроенных часов дата бессмысленная
    (1990..=Local::now().year() + 1).contains(&(d.year as i32)).then(|| NaiveDate::from_ymd_opt(d.year as i32, d.month as u32, d.day.max(1) as u32)).flatten()
}

/// Имя папки для формата: у одного формата бывает несколько расширений.
fn format(ext: &str) -> String {
    match ext {
        "" => tr!("Без расширения", "No extension").into(),
        "jpeg" | "jfif" => "JPG".into(),
        "heif" => "HEIC".into(),
        "tif" => "TIFF".into(),
        "aif" => "AIFF".into(),
        "mpeg" => "MPG".into(),
        "htm" => "HTML".into(),
        "yml" => "YAML".into(),
        x => x.to_uppercase(),
    }
}

/// Папка внутри `dir`. Если мы уже в «Документах», а правило ведёт в «Документы/PDF», вторые «Документы» не нужны.
fn inside(dir: &Path, folder: &str) -> PathBuf {
    let parts: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
    let here: Vec<Vec<char>> = dir.iter().map(|s| plain(&s.to_string_lossy())).collect();
    let n = (1..=parts.len()).rev().find(|n| here.ends_with(&parts[..*n].iter().map(|s| plain(s)).collect::<Vec<_>>())).unwrap_or(0);
    dir.join(parts[n..].iter().collect::<PathBuf>())
}

const PARTIAL: &[&str] = &["crdownload", "part", "partial", "download", "opdownload", "aria2", "!ut", "tmp"];

/// Составляет план. `today` — сегодняшнее число, `fresh` — раскладывать и недавние файлы.
pub fn plan(dir: &Path, r: &Rules, today: NaiveDate, fresh: bool, cancel: &CancellationToken) -> Result<Plan> {
    let mut plan = Plan { groups: r.rules.iter().map(|x| Group { name: group(&x.folder), items: vec![] }).collect(), ..Default::default() };
    let mut files = vec![];
    for e in fs::read_dir(dir)? {
        let e = e?;
        // ссылки и папки остаются, скрытое — тоже
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(m) = e.metadata() else { continue };
        if m.is_file() && !name.starts_with('.') && !matches!(name.to_lowercase().as_str(), "desktop.ini" | "thumbs.db") {
            files.push((name, e.path(), m));
        }
    }
    files.sort_by(|a, b| entry::natural_cmp(&a.0, &b.0));
    let names: std::collections::HashSet<String> = files.iter().map(|f| f.0.to_lowercase()).collect();
    for (name, path, m) in files {
        if cancel.is_cancelled() {
            bail!("cancelled");
        }
        let ext = Path::new(&name).extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let low = name.to_lowercase();
        // Firefox держит рядом с будущим файлом его часть
        if PARTIAL.contains(&ext.as_str()) || ["part", "aria2", "crdownload"].iter().any(|x| names.contains(&format!("{low}.{x}"))) {
            plan.unfinished += 1;
            continue;
        }
        let Some(i) = r.rules.iter().position(|x| x.fits(&name, &ext)) else {
            plan.other += 1;
            continue;
        };
        // скачанный файл может нести дату с сервера, поэтому важно и когда он появился здесь
        let day = |t: std::io::Result<SystemTime>| t.ok().map(|t| DateTime::<Local>::from(t).date_naive());
        let (changed, born) = (day(m.modified()), day(m.created()));
        let last = changed.max(born);
        if !fresh && last.is_some_and(|d| today.signed_duration_since(d).num_days() < r.keep_days as i64) {
            plan.fresh += 1;
            continue;
        }
        let rule = &r.rules[i].folder;
        let when = || taken(&path).or(changed).map_or((today.year(), today.month()), |d| (d.year(), d.month()));
        let (y, mo) = if rule.contains("{year}") || rule.contains("{month}") { when() } else { (0, 0) };
        let fill = |s: &str| s.replace("{ext}", &format(&ext)).replace("{year}", &format!("{y:04}")).replace("{month}", &format!("{mo:02}"));
        let folder = match rule.strip_prefix("~/") {
            Some(s) => places::home().join(fill(s)),
            None if Path::new(rule).is_absolute() => fill(rule).into(),
            None => inside(dir, &fill(rule)),
        };
        if folder == dir {
            plan.other += 1;
            continue;
        }
        let sub = rule.find('{').map_or(String::new(), |n| fill(&rule[rule[..n].rfind('/').map_or(0, |i| i + 1)..]));
        plan.groups[i].items.push(Item { path, size: m.len(), folder, sub });
    }
    for g in &mut plan.groups {
        g.items.sort_by(|a, b| a.sub.cmp(&b.sub));
    }
    plan.groups.retain(|g| !g.items.is_empty());
    Ok(plan)
}

/// Название группы: путь папки до первой части, которая у файлов разная.
fn group(folder: &str) -> String {
    let fixed: Vec<&str> = folder.split('/').take_while(|s| !s.contains('{')).collect();
    if fixed.is_empty() { folder.into() } else { fixed.join("/") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsops::{self, Ctx, Progress};
    use std::sync::Mutex;
    use std::time::Duration;

    fn shipped() -> Rules {
        toml::from_str(include_str!("../../../config/ru/tidy.toml")).unwrap()
    }

    /// JPEG только с датой съёмки.
    fn photo(date: &str) -> Vec<u8> {
        let mut t = b"II*\0\x08\0\0\0\x01\0\x32\x01\x02\0\x14\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        t.extend(date.as_bytes());
        t.push(0);
        let mut v = b"\xff\xd8\xff\xe1".to_vec();
        v.extend(((t.len() + 8) as u16).to_be_bytes());
        v.extend(b"Exif\0\0");
        v.extend(t);
        v.extend(b"\xff\xd9");
        v
    }

    #[test]
    fn patterns() {
        let f = |p: &str, s: &str| like(&plain(p), &plain(s));
        assert!(f("*счет*", "Мой СЧЕТ 5.pdf") && f("*", "") && f("a?c*", "ABCD") && f("*й*", "и\u{306}од"));
        assert!(!f("счет*", "мой счет") && !f("a?c", "ac") && f("*a*b", "xaybzb") && !f("", "a"));
        assert_eq!([group("Фото/{year}-{month}"), group("{year}/x"), group("~/a/b")], ["Фото", "{year}/x", "~/a/b"]);
    }

    #[test]
    fn plans_moves_and_undoes() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Загрузки");
        fs::create_dir_all(d.join("Документы/PDF")).unwrap();
        fs::create_dir(d.join("папка.pdf")).unwrap();
        fs::write(d.join("a.jpg"), photo("2024:03:09 10:00:00")).unwrap();
        for f in ["b.PNG", "Договор.pdf", "Документы/PDF/Договор.pdf", "фильм.mkv", "фильм.mkv.part", "x.zip.crdownload", "что-то", ".скрытый.pdf", "счёт 1.pdf"] {
            fs::write(d.join(f), f).unwrap();
        }
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000); // ноябрь 2023
        fs::OpenOptions::new().write(true).open(d.join("b.PNG")).unwrap().set_modified(old).unwrap();
        let mut r = shipped();
        r.rules.insert(0, Rule { folder: "Счета".into(), ext: vec!["pdf".into()], name: vec!["*СЧЁТ*".into()] });
        let c = CancellationToken::new();
        let today = Local::now().date_naive();
        let p = plan(&d, &r, today, false, &c).unwrap();
        // macOS вместе с датой изменения сдвигает в прошлое и дату создания: там b.PNG уже не сегодняшний
        let old = usize::from(cfg!(target_os = "macos"));
        assert_eq!((p.groups.len(), p.fresh, p.unfinished, p.other), (old, 4 - old, 3, 1), "сегодняшние не трогаем: {p:?}");
        let tomorrow = plan(&d, &r, today + chrono::Days::new(1), false, &c).unwrap();
        let p = plan(&d, &r, today, true, &c).unwrap();
        assert_eq!(p, tomorrow);
        let got: Vec<_> = p.groups.iter().map(|g| (g.name.as_str(), g.items.iter().map(|i| (i.path.file_name().unwrap().to_str().unwrap(), i.sub.as_str())).collect::<Vec<_>>())).collect();
        assert_eq!(got, [("Счета", vec![("счёт 1.pdf", "")]), ("Фото", vec![("a.jpg", "JPG/2024-03"), ("b.PNG", "PNG/2023-11")]), ("Документы", vec![("Договор.pdf", "PDF")])]);

        let v: Vec<_> = p.groups.iter().flat_map(|g| &g.items).map(|i| (i.path.clone(), i.folder.clone())).collect();
        let (progress, undo) = (Progress::default(), Mutex::new(vec![]));
        let ctx = Ctx { cancel: &c, progress: &progress, verify_content: false, undo: &undo, plan: None, trail: None };
        let out = fsops::put_into(&v, &ctx).unwrap();
        assert_eq!(out.len(), 4);
        assert_eq!(fs::read_to_string(d.join("Документы/PDF/Договор_1.pdf")).unwrap(), "Договор.pdf", "занятое имя не затирается");
        assert!(d.join("Фото/PNG/2023-11/b.PNG").exists() && d.join("Фото/JPG/2024-03/a.jpg").exists() && !d.join("a.jpg").exists());
        assert!(plan(&d, &r, today, true, &c).unwrap().groups.is_empty(), "второй раз раскладывать нечего");

        let steps = std::mem::take(&mut *undo.lock().unwrap());
        crate::undo::run(steps, &ctx).unwrap();
        assert!(d.join("a.jpg").exists() && d.join("Договор.pdf").exists());
        assert!(!d.join("Фото").exists() && !d.join("Счета").exists(), "созданные папки убраны");
        assert_eq!(fs::read_to_string(d.join("Документы/PDF/Договор.pdf")).unwrap(), "Документы/PDF/Договор.pdf");
    }

    #[test]
    fn sorts_by_format() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Загрузки");
        fs::create_dir_all(d.join("Документы/PDF")).unwrap();
        let names = ["a.pdf", "b.DOC", "c.docx", "d.xlsx", "e.md", "f.py", "g.sh", "h.mp3", "i.FLAC", "j.zip", "k.7z", "l.dmg", "m.mkv", "n.unknown", "o.json", "p.yml"];
        for f in names {
            fs::write(d.join(f), f).unwrap();
            fs::write(d.join("Документы").join(f), f).unwrap();
            fs::write(d.join("Документы/PDF").join(f), f).unwrap();
        }
        let (r, c, today) = (shipped(), CancellationToken::new(), Local::now().date_naive());
        let to = |dir: &Path, name: &str| {
            let p = plan(dir, &r, today, true, &c).unwrap();
            let i = p.groups.iter().flat_map(|g| &g.items).find(|i| i.path.ends_with(name))?;
            Some(i.folder.strip_prefix(&d).unwrap().to_str().unwrap().replace('\\', "/"))
        };
        let got: Vec<_> = names.iter().map(|n| to(&d, n).unwrap_or_default()).collect();
        assert_eq!(got, ["Документы/PDF", "Документы/DOC", "Документы/DOCX", "Документы/XLSX", "Документы/MD", "Скрипты/PY", "Скрипты/SH", "Музыка/MP3", "Музыка/FLAC", "Архивы", "Архивы", "Программы/DMG", "Видео/MKV", "", "Данные/JSON", "Данные/YAML"]);
        // внутри уже разложенной папки вторая такая же не появляется
        assert_eq!(to(&d.join("Документы"), "c.docx").unwrap(), "Документы/DOCX");
        assert_eq!(to(&d.join("Документы"), "f.py").unwrap(), "Документы/Скрипты/PY");
        assert_eq!(to(&d.join("Документы/PDF"), "a.pdf"), None, "файл уже на месте");
        assert_eq!([format("jpeg"), format("tif"), format("heif"), format("webp")], ["JPG", "TIFF", "HEIC", "WEBP"]);
    }

    /// Одно расширение не должно попадать в два правила.
    #[test]
    fn shipped_rules_do_not_overlap() {
        for text in [include_str!("../../../config/ru/tidy.toml"), include_str!("../../../config/tidy.toml")] {
            let r: Rules = toml::from_str(text).unwrap();
            let mut seen = std::collections::HashSet::new();
            for e in r.rules.iter().flat_map(|r| &r.ext) {
                assert!(seen.insert(e.clone()), "{e} встречается дважды");
            }
        }
    }

    #[test]
    fn bad_rules_are_explained() {
        let t = tempfile::tempdir().unwrap();
        assert!(!rules(t.path()).unwrap().rules.is_empty());
        for (s, why) in [("[[rule]]\nfolder = \"../x\"", "../x"), ("\n[[rule]]\nfolder = \"x\"\nfoldr = 1", " 4: ")] {
            fs::write(t.path().join("tidy.toml"), s).unwrap();
            let e = format!("{:#}", rules(t.path()).unwrap_err());
            assert!(e.contains(why), "{e}");
        }
    }
}
