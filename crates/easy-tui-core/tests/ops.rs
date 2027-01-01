//! Файловые операции на настоящей ФС через настоящий планировщик.
use easy_tui_core::archive::{self, Compress, Extract, ExtractTo};
use easy_tui_core::fsops::Conflict::{self, *};
use easy_tui_core::tasks::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn manager() -> Manager {
    let o = Options { workers: 2, verify_content: true, seven_zip: archive::find_7z(""), copies: None };
    Manager::new(o, |_| {})
}
fn wait(t: &Arc<Task>) -> Status {
    let s = Instant::now();
    while t.active() {
        assert!(s.elapsed() < Duration::from_secs(30), "зависла: {}", t.title);
        std::thread::sleep(Duration::from_millis(3));
    }
    t.status()
}
fn paste(m: &mut Manager, items: &[PathBuf], dest: &Path, cut: bool, policy: Conflict) -> Status {
    wait(&m.submit(Job::Paste { items: items.to_vec(), dest: dest.into(), cut, policy, plan: None }))
}
fn put(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}
fn get(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap()
}
fn ls(p: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}
struct Dirs(#[allow(dead_code)] tempfile::TempDir, PathBuf, PathBuf);
fn dirs() -> Dirs {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    Dirs(d, a, b)
}

#[test]
fn copy_without_overwrite_adds_suffix() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("a.tar.gz"), "new");
    put(&d.1.join("dir/x"), "x");
    let items = [d.1.join("a.tar.gz"), d.1.join("dir")];
    for _ in 0..3 {
        assert_eq!(paste(&mut m, &items, &d.2, false, Rename), Status::Done);
    }
    assert_eq!(ls(&d.2), ["a.tar.gz", "a_1.tar.gz", "a_2.tar.gz", "dir", "dir_1", "dir_2"]);
    assert_eq!(get(d.2.join("dir_2/x")), "x");
}

#[test]
fn overwrite_replaces_files_and_merges_dirs() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("dir/same"), "new");
    put(&d.1.join("dir/deep/add"), "add");
    put(&d.2.join("dir/same"), "old");
    put(&d.2.join("dir/keep"), "keep");
    for cut in [false, true] {
        assert_eq!(paste(&mut m, &[d.1.join("dir")], &d.2, cut, Overwrite), Status::Done);
        assert_eq!(get(d.2.join("dir/same")), "new");
        assert_eq!(get(d.2.join("dir/keep")), "keep");
        assert_eq!(get(d.2.join("dir/deep/add")), "add");
    }
    assert!(ls(&d.1).is_empty(), "после перемещения источника нет");
    assert_eq!(ls(&d.2.join("dir")), ["deep", "keep", "same"], "временных файлов не осталось");
}

#[test]
fn move_with_suffix() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("f.txt"), "1");
    put(&d.1.join("dir/x"), "2");
    put(&d.2.join("f.txt"), "old");
    put(&d.2.join("dir/x"), "old");
    assert_eq!(paste(&mut m, &[d.1.join("f.txt"), d.1.join("dir")], &d.2, true, Rename), Status::Done);
    assert_eq!((get(d.2.join("f.txt")), get(d.2.join("f_1.txt"))), ("old".into(), "1".into()));
    assert_eq!((get(d.2.join("dir/x")), get(d.2.join("dir_1/x"))), ("old".into(), "2".into()));
    assert!(ls(&d.1).is_empty());
}

#[test]
fn pasting_onto_itself_is_safe() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("f.txt"), "data");
    assert_eq!(paste(&mut m, &[d.1.join("f.txt")], &d.1, true, Overwrite), Status::Done);
    assert_eq!(ls(&d.1), ["f.txt"]);
    assert_eq!(paste(&mut m, &[d.1.join("f.txt")], &d.1, false, Overwrite), Status::Done);
    assert_eq!(ls(&d.1), ["f.txt", "f_1.txt"]);
    assert_eq!(get(d.1.join("f.txt")), "data");
    // каталог внутрь себя
    put(&d.1.join("dir/sub/x"), "x");
    for cut in [false, true] {
        let s = paste(&mut m, &[d.1.join("dir")], &d.1.join("dir/sub"), cut, Overwrite);
        assert!(matches!(s, Status::Failed(e) if e.contains("inside itself")));
    }
    assert_eq!(get(d.1.join("dir/sub/x")), "x");
}

#[test]
fn type_mismatch_keeps_both() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("x"), "file");
    put(&d.2.join("x/inner"), "dir");
    assert!(matches!(paste(&mut m, &[d.1.join("x")], &d.2, true, Overwrite), Status::Failed(_)));
    assert_eq!((get(d.1.join("x")), get(d.2.join("x/inner"))), ("file".into(), "dir".into()));
}

#[cfg(unix)]
#[test]
fn links_modes_and_odd_names() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("dir/имя с 'кавычкой' *\n.sh"), "#!");
    let f = d.1.join("dir/имя с 'кавычкой' *\n.sh");
    fs::set_permissions(&f, fs::Permissions::from_mode(0o751)).unwrap();
    symlink("nowhere", d.1.join("dir/broken")).unwrap();
    symlink("..", d.1.join("dir/loop")).unwrap();
    assert_eq!(paste(&mut m, &[d.1.join("dir")], &d.2, false, Overwrite), Status::Done);
    let to = d.2.join("dir");
    assert_eq!(fs::read_link(to.join("broken")).unwrap(), Path::new("nowhere"));
    assert_eq!(fs::read_link(to.join("loop")).unwrap(), Path::new(".."));
    let (a, b) = (fs::metadata(&f).unwrap(), fs::metadata(to.join(f.file_name().unwrap())).unwrap());
    assert_eq!(b.permissions().mode() & 0o777, 0o751);
    assert_eq!(a.modified().unwrap(), b.modified().unwrap());
    // канал не подвешивает копирование, остальное копируется
    let fifo = d.1.join("dir/pipe");
    if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
        let s = paste(&mut m, &[d.1.join("dir")], &d.2, false, Rename);
        assert!(matches!(s, Status::Failed(e) if e.contains("special files")));
        assert!(d.2.join("dir_1/broken").symlink_metadata().is_ok());
    }
    // удаление убирает ссылку, а не её цель
    assert_eq!(wait(&m.submit(Job::Delete(vec![to]))), Status::Done);
    assert!(d.2.exists() && f.exists());
}

/// /dev/shm и временный каталог обычно на разных ФС — это и есть настоящий EXDEV.
#[cfg(target_os = "linux")]
#[test]
fn move_across_filesystems() {
    use std::os::unix::fs::MetadataExt;
    let (d, mut m) = (dirs(), manager());
    let Ok(shm) = tempfile::tempdir_in("/dev/shm") else { return };
    if fs::metadata(shm.path()).unwrap().dev() == fs::metadata(&d.1).unwrap().dev() {
        eprintln!("пропущено: одна файловая система");
        return;
    }
    put(&d.1.join("dir/deep/x"), &"z".repeat(700_000));
    put(&d.1.join("dir/empty"), "");
    put(&d.1.join("f"), "new");
    put(&shm.path().join("f"), "old");
    let s = paste(&mut m, &[d.1.join("dir"), d.1.join("f")], shm.path(), true, Overwrite);
    assert_eq!(s, Status::Done);
    assert!(ls(&d.1).is_empty());
    assert_eq!(get(shm.path().join("dir/deep/x")).len(), 700_000);
    assert_eq!(get(shm.path().join("f")), "new");
    assert_eq!(ls(shm.path()), ["dir", "f"]);
}

#[test]
fn cancel_leaves_no_garbage() {
    let (d, mut m) = (dirs(), manager());
    let big = d.1.join("big");
    fs::File::create(&big).unwrap().set_len(8 << 30).unwrap(); // разреженный
    put(&d.2.join("big"), "old");
    for policy in [Overwrite, Rename] {
        let t = m.submit(Job::Paste { items: vec![big.clone()], dest: d.2.clone(), cut: false, policy, plan: None });
        while t.progress.done.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            assert!(t.active());
            std::thread::yield_now();
        }
        t.cancel.cancel();
        assert_eq!(wait(&t), Status::Cancelled);
    }
    assert_eq!(ls(&d.2), ["big"]);
    assert_eq!(get(d.2.join("big")), "old");
}

#[test]
fn parallel_pastes_do_not_clobber() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("f.txt"), "x");
    let ts: Vec<_> = (0..12)
        .map(|_| m.submit(Job::Paste { items: vec![d.1.join("f.txt")], dest: d.2.clone(), cut: false, policy: Rename, plan: None }))
        .collect();
    assert!(ts.iter().all(|t| wait(t) == Status::Done));
    assert_eq!(ls(&d.2).len(), 12);
    assert_eq!(m.active(), 0);
    m.clear_finished();
    assert!(m.tasks.is_empty());
}

#[test]
fn compress_and_extract_with_7z() {
    if archive::find_7z("").is_none() {
        eprintln!("пропущено: 7z не установлен");
        return;
    }
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("dir/@список"), "a");
    put(&d.1.join("dir/б в.txt"), &"текст ".repeat(1000));
    put(&d.1.join("-dash"), "b");
    for f in archive::FORMATS {
        for password in [None, Some(if *f == "zip" { "p@ ss" } else { "п@ роль" }.to_string())] {
            if password.is_some() && f.starts_with("tar") {
                continue;
            }
            let c = m.submit(Job::Compress(Compress {
                dir: d.1.clone(),
                names: vec!["dir".into(), "-dash".into()],
                out_name: format!("out.{f}"),
                format: f.to_string(),
                level: 5,
                password: password.clone(),
            }));
            assert_eq!(wait(&c), Status::Done, "{f}");
            let arc = c.results()[0].clone();
            let x = |m: &mut Manager, to, overwrite, password: Option<String>| {
                let j = Extract { archive: arc.clone(), dest: d.2.clone(), to, overwrite, password };
                let t = m.submit(Job::Extract(j));
                (wait(&t), t.results())
            };
            if password.is_some() {
                for bad in [None, Some("нет".to_string())] {
                    let s = x(&mut m, ExtractTo::Subdir, false, bad).0;
                    assert!(matches!(&s, Status::Failed(e) if archive::needs_password(e)), "{f}: {s:?}");
                }
                assert!(ls(&d.2).is_empty(), "неудачная распаковка убрана: {:?}", ls(&d.2));
            }
            for want in ["out", "out_1"] {
                let (s, r) = x(&mut m, ExtractTo::Subdir, false, password.clone());
                assert_eq!(s, Status::Done, "{f}");
                // повторный архив сам называется out_1, поэтому сверяем только наличие имени
                assert!(r[0].file_name().unwrap().to_str().unwrap().starts_with(want));
                assert_eq!(get(r[0].join("dir/@список")), "a");
                assert_eq!(get(r[0].join("-dash")), "b");
                assert_eq!(get(r[0].join("dir/б в.txt")).len(), "текст ".len() * 1000);
            }
            assert_eq!(x(&mut m, ExtractTo::Here, true, password.clone()).0, Status::Done);
            fs::write(d.2.join("-dash"), "mine").unwrap();
            assert_eq!(x(&mut m, ExtractTo::Here, false, password.clone()).0, Status::Done);
            assert_eq!(get(d.2.join("-dash")), "mine", "без замены чужой файл цел");
            assert_eq!(get(d.2.join("-dash_1")), "b");
            for n in ls(&d.2) {
                let p = d.2.join(n);
                if p.is_dir() { fs::remove_dir_all(p).unwrap() } else { fs::remove_file(p).unwrap() }
            }
        }
    }
    assert!(!ls(&d.1).iter().any(|n| n.starts_with(".easy-tui")));
}

/// Корзина проверяется в отдельном XDG_DATA_HOME, чтобы не засорять настоящую.
#[cfg(target_os = "linux")]
#[test]
fn trash_keeps_file_restorable() {
    if std::env::var_os("EASY_TUI_TRASH_CHILD").is_none() {
        let home = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let s = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["trash_keeps_file_restorable", "--exact"])
            .env("EASY_TUI_TRASH_CHILD", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .status()
            .unwrap();
        assert!(s.success());
        return;
    }
    let home = PathBuf::from(std::env::var_os("EASY_TUI_TRASH_CHILD").unwrap());
    let f = home.join("в корзину.txt");
    put(&f, "old");
    let mut m0 = manager();
    assert_eq!(wait(&m0.submit(Job::Trash(vec![f.clone()]))), Status::Done);
    std::thread::sleep(Duration::from_millis(1100)); // корзина хранит время в секундах
    put(&f, "data");
    let mut m = manager();
    let t = m.submit(Job::Trash(vec![f.clone()]));
    assert_eq!(wait(&t), Status::Done);
    assert!(!f.exists());
    // место занято — ничего не затирается, а шаг остаётся в журнале
    put(&f, "mine");
    let u = m.submit(Job::Undo(t.take_undo()));
    assert!(matches!(wait(&u), Status::Failed(_)));
    assert_eq!(get(&f), "mine");
    fs::remove_file(&f).unwrap();
    assert_eq!(wait(&m.submit(Job::Undo(u.take_undo()))), Status::Done);
    assert_eq!(get(&f), "data", "вернулся последний удалённый, а не старый с тем же именем");
    fs::remove_file(&f).unwrap();
    assert!(matches!(wait(&m.submit(Job::Trash(vec![f]))), Status::Failed(_)));
}

#[test]
fn undo_moves_but_not_overwrites() {
    let (d, mut m) = (dirs(), manager());
    put(&d.1.join("f"), "1");
    put(&d.1.join("dir/x"), "2");
    let go = |m: &mut Manager, n: &str, policy| {
        let t = m.submit(Job::Paste { items: vec![d.1.join(n)], dest: d.2.clone(), cut: true, policy, plan: None });
        assert_eq!(wait(&t), Status::Done);
        t.take_undo()
    };
    let mut steps = go(&mut m, "f", Rename);
    steps.extend(go(&mut m, "dir", Overwrite));
    assert_eq!((ls(&d.1).len(), steps.len()), (0, 2));
    assert_eq!(wait(&m.submit(Job::Undo(steps))), Status::Done);
    assert_eq!((get(d.1.join("f")), get(d.1.join("dir/x"))), ("1".into(), "2".into()));
    assert!(ls(&d.2).is_empty());
    // замена и слияние необратимы, копирование отмена не трогает
    put(&d.2.join("f"), "чужой");
    put(&d.2.join("dir/y"), "3");
    assert!(go(&mut m, "f", Overwrite).is_empty() && go(&mut m, "dir", Overwrite).is_empty());
}

#[test]
fn choices_for_taken_names() {
    use easy_tui_core::clash::{Choice, Plan};
    for cut in [false, true] {
        let d = dirs();
        fs::create_dir_all(d.1.join("box/in")).unwrap();
        fs::create_dir_all(d.2.join("box/in")).unwrap();
        for n in ["box/keep", "box/both", "box/late", "box/in/over", "top"] {
            fs::write(d.1.join(n), "new").unwrap();
            fs::write(d.2.join(n), "old").unwrap();
        }
        fs::write(d.1.join("box/free"), "new").unwrap();
        let plan: Plan = [("box/keep", Choice::Skip), ("box/both", Choice::Both), ("box/in/over", Choice::Replace), ("top", Choice::Both)]
            .map(|(n, c)| (d.2.join(n), c))
            .into();
        let mut m = manager();
        let t = m.submit(Job::Paste { items: vec![d.1.join("box"), d.1.join("top")], dest: d.2.clone(), cut, policy: Overwrite, plan: Some(plan) });
        wait(&t);
        assert_eq!(t.status(), Status::Done);
        let read = |n: &str| fs::read_to_string(d.2.join(n)).unwrap_or_default();
        // о `late` решения нет: он появился после вопроса и не должен пропасть
        for (n, want) in [("box/keep", "old"), ("box/both", "old"), ("box/both_1", "new"), ("box/late", "old"), ("box/late_1", "new"),
            ("box/in/over", "new"), ("box/free", "new"), ("top", "old"), ("top_1", "new"), ("box/keep_1", "")] {
            assert_eq!(read(n), want, "{n}, cut: {cut}");
        }
        assert!(d.1.join("box/keep").exists());
        assert_eq!([d.1.join("box/free").exists(), d.1.join("box/in").exists(), d.1.join("top").exists()], [!cut; 3]);
        assert_eq!(t.ratio(), 1.0);
        assert!(fs::read_dir(&d.2).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".part")));
    }
}

fn copy(m: &mut Manager, item: PathBuf, dest: &Path) -> Arc<Task> {
    m.submit(Job::Paste { items: vec![item], dest: dest.into(), cut: false, policy: Rename, plan: None })
}
fn done(t: &Task) -> u64 {
    t.progress.done.load(std::sync::atomic::Ordering::Relaxed)
}
fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[test]
fn pause_frees_the_queue_and_resumes() {
    let d = dirs();
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
    fs::write(d.1.join("big"), &data).unwrap();
    put(&d.1.join("small"), "x");
    let mut m = Manager::new(Options { workers: 1, verify_content: false, seven_zip: None, copies: None }, |_| {});
    m.limit_all(4 << 20);
    let big = copy(&mut m, d.1.join("big"), &d.2);
    nap(150);
    m.pause(&big, true);
    nap(150);
    let was = done(&big);
    assert!(big.paused() && was > 0 && was < data.len() as u64);
    // вторая операция не ждёт ту, что на паузе
    let small = copy(&mut m, d.1.join("small"), &d.2);
    assert_eq!(wait(&small), Status::Done);
    nap(300);
    assert_eq!(done(&big), was, "на паузе ничего не копируется");
    // отложенная в очереди сама не начнётся, а отменяется сразу
    let held = { m.pause(&big, false); copy(&mut m, d.1.join("small"), &d.2) };
    m.pause(&held, true);
    m.limit_all(0);
    assert_eq!(wait(&big), Status::Done);
    assert_eq!(fs::read(d.2.join("big")).unwrap(), data);
    assert!(big.elapsed() < Duration::from_millis(1500), "пауза не считается работой");
    assert_eq!((big.progress.files.load(std::sync::atomic::Ordering::Relaxed), big.in_bytes()), (1, true));
    nap(100);
    assert_eq!(held.status(), Status::Queued);
    m.cancel(&held);
    assert_eq!(wait(&held), Status::Cancelled);
}

#[test]
fn limits_speed_and_cancels_on_pause() {
    let (d, mut m) = (dirs(), manager());
    fs::write(d.1.join("f"), vec![1u8; 2 << 20]).unwrap();
    m.limit_all(2 << 20);
    let at = Instant::now();
    assert_eq!(wait(&copy(&mut m, d.1.join("f"), &d.2)), Status::Done);
    let s = at.elapsed().as_secs_f64();
    assert!((0.9..2.5).contains(&s), "2 МБ при 2 МБ/с: {s}");
    let t = copy(&mut m, d.1.join("f"), &d.2);
    nap(100);
    m.pause(&t, true);
    m.cancel(&t);
    assert_eq!(wait(&t), Status::Cancelled);
    assert_eq!(ls(&d.2), ["f"], "недописанный файл убран");
}

#[test]
fn pauses_archiving() {
    if archive::find_7z("").is_some() {
        pauses_with(manager());
    }
}

/// 7z из p7zip на macOS и в Linux бывает скриптом, который запускает настоящий архиватор.
#[cfg(unix)]
#[test]
fn pauses_archiver_behind_a_script() {
    use std::os::unix::fs::PermissionsExt;
    let Some(z) = archive::find_7z("") else { return };
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("7z");
    fs::write(&f, format!("#!/bin/sh\n\"{}\" \"$@\"\nexit $?\n", z.display())).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    let new = || Manager::new(Options { workers: 2, verify_content: false, seven_zip: Some(f.clone()), copies: None }, |_| {});
    pauses_with(new());
    // отмена останавливает и того, кого запустил скрипт
    let (d, mut m) = (dirs(), new());
    fs::write(d.1.join("f"), noise(24_000_000, 3)).unwrap();
    let c = Compress { names: vec!["f".into()], dir: d.1.clone(), out_name: "a.7z".into(), format: "7z".into(), level: 9, password: None };
    let t = m.submit(Job::Compress(c));
    nap(300);
    m.cancel(&t);
    assert_eq!(wait(&t), Status::Cancelled);
    nap(500);
    assert_eq!(ls(&d.1), ["f"], "недописанный архив не должен появиться снова");
}

fn pauses_with(mut m: Manager) {
    let d = dirs();
    // несжимаемые данные, чтобы 7z было чем заняться
    let mut x = 88172645463325252u64;
    let data: Vec<u8> = (0..24_000_000).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
    fs::write(d.1.join("f"), &data).unwrap();
    let c = Compress { names: vec!["f".into()], dir: d.1.clone(), out_name: "a.7z".into(), format: "7z".into(), level: 9, password: None };
    let t = m.submit(Job::Compress(c));
    nap(400);
    m.pause(&t, true);
    nap(200);
    let size = || fs::read_dir(&d.1).unwrap().flatten().map(|e| e.metadata().map_or(0, |m| m.len())).sum::<u64>();
    let (a, active) = (size(), t.active());
    nap(700);
    assert!(active && t.paused(), "архив не должен был успеть");
    assert_eq!(size(), a);
    m.pause(&t, false);
    assert_eq!(wait(&t), Status::Done, "{:?}", t.status());
    let out = t.results()[0].clone();
    let e = Extract { archive: out, dest: d.2.clone(), to: ExtractTo::Subdir, overwrite: false, password: None };
    assert_eq!(wait(&m.submit(Job::Extract(e))), Status::Done);
    assert!(fs::read(d.2.join("a/f")).unwrap() == data);
}

fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = 88172645463325252u64 ^ seed;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}
fn with_journal(dir: &Path) -> Manager {
    Manager::new(Options { workers: 2, verify_content: false, seven_zip: None, copies: Some(dir.into()) }, |_| {})
}
/// Папка `trip`: мелкие файлы, вложенный каталог и большой файл.
fn trip(d: &Path) -> PathBuf {
    let t = d.join("trip");
    fs::create_dir_all(t.join("sub")).unwrap();
    for i in 0..20 {
        fs::write(t.join(format!("{i:02}.txt")), noise(5000 + i, i as u64)).unwrap();
        fs::write(t.join(format!("sub/{i:02}.txt")), noise(3000 + i, 100 + i as u64)).unwrap();
    }
    fs::write(t.join("big.mkv"), noise(40 << 20, 7)).unwrap();
    t
}
fn same_tree(a: &Path, b: &Path) {
    assert_eq!(ls(a), ls(b));
    for n in ls(a) {
        let (x, y) = (a.join(&n), b.join(&n));
        if x.is_dir() { same_tree(&x, &y) } else { assert!(fs::read(&x).unwrap() == fs::read(&y).unwrap(), "{n}") }
    }
}
fn all_files(d: &Path) -> Vec<PathBuf> {
    fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { all_files(&e.path()) } else { vec![e.path()] }).collect()
}

#[test]
fn copy_continues_after_restart() {
    for (cut, policy) in [(false, Overwrite), (false, Rename), (true, Rename), (true, Overwrite)] {
        let (d, j) = (dirs(), tempfile::tempdir().unwrap());
        // перенос идёт копированием, только если диски разные
        let shm = Path::new("/dev/shm");
        let other = tempfile::tempdir_in(if cut && shm.is_dir() { shm } else { d.0.path() }).unwrap();
        let src = trip(other.path());
        if cut && easy_tui_core::fsops::same_device(&src, &d.2) {
            continue; // здесь один диск: перенос мгновенный, прерывать нечего
        }
        let keep = tempfile::tempdir().unwrap();
        let keep = trip(keep.path());
        fs::create_dir(d.2.join("trip")).unwrap();
        put(&d.2.join("trip/05.txt"), "чужой");
        let mut m = with_journal(j.path());
        m.limit_all(30 << 20);
        let plan = (policy == Overwrite).then(Default::default);
        let t = m.submit(Job::Paste { items: vec![src.clone()], dest: d.2.clone(), cut, policy, plan });
        while done(&t) < 12 << 20 {
            assert!(t.active(), "{:?}", t.status());
            nap(10);
        }
        // второе окно чужую операцию не видит
        assert!(easy_tui_core::resume::Trail::scan(j.path()).is_empty());
        m.shutdown(Duration::from_secs(10));
        drop((m, t));

        let mut left = easy_tui_core::resume::Trail::scan(j.path());
        assert_eq!(left.len(), 1);
        let mut m = with_journal(j.path());
        m.adopt(left.remove(0));
        let t = m.tasks[0].clone();
        assert!(t.interrupted() && t.ratio() > 0.2 && t.ratio() < 0.9, "{}", t.ratio());
        let t = m.resume(t.id).unwrap();
        assert_eq!(wait(&t), Status::Done, "{cut} {policy:?}");
        // большой файл дописан, а не скопирован заново
        assert!(t.moved() < 34 << 20, "{}", t.moved() >> 20);
        assert!(done(&t) <= t.progress.total.load(std::sync::atomic::Ordering::Relaxed));
        let out = if policy == Rename { d.2.join("trip_1") } else { d.2.join("trip") };
        assert_eq!(get(d.2.join("trip/05.txt")), "чужой");
        if policy == Overwrite {
            // решения о занятом имени не было: новый файл встал рядом
            assert_eq!(fs::read(out.join("05_1.txt")).unwrap(), fs::read(keep.join("05.txt")).unwrap());
            fs::rename(out.join("05_1.txt"), out.join("05.txt")).unwrap();
        }
        same_tree(&keep, &out);
        assert_eq!(src.exists(), !cut);
        assert!(all_files(j.path()).is_empty(), "журнал убран");
    }
}

#[cfg(unix)] // Windows не даёт переименовать папку, в которой открыт файл
#[test]
fn vanished_drive_interrupts_and_torn_file_is_fixed() {
    let (d, j) = (dirs(), tempfile::tempdir().unwrap());
    let src = trip(&d.1);
    let mut m = with_journal(j.path());
    m.limit_all(40 << 20);
    let t = copy(&mut m, src.clone(), &d.2);
    while done(&t) < 5 << 20 {
        nap(5);
    }
    let away = d.0.path().join("away");
    fs::rename(&d.2, &away).unwrap(); // «флешку выдернули»
    assert!(matches!(wait(&t), Status::Interrupted(_)), "{:?}", t.status());
    m.limit_all(0);
    // без флешки продолжить нельзя, но операция не теряется
    let t = m.resume(t.id).unwrap();
    assert!(matches!(wait(&t), Status::Interrupted(e) if e.contains("dst") || !e.is_empty()));
    m.clear_finished();
    assert_eq!(m.tasks.len(), 1);
    // последний мелкий файл не успел дойти до диска
    let small = all_files(&away).into_iter().find(|p| p.extension().is_some_and(|e| e == "txt"));
    if let Some(p) = &small {
        let n = fs::metadata(p).unwrap();
        fs::write(p, vec![0; n.len() as usize]).unwrap();
        fs::File::options().write(true).open(p).unwrap().set_modified(n.modified().unwrap()).unwrap();
    }
    fs::rename(&away, &d.2).unwrap();
    let t = m.resume(t.id).unwrap();
    assert_eq!(wait(&t), Status::Done);
    same_tree(&src, &t.results()[0]);
    assert!(all_files(j.path()).is_empty());
}

#[test]
fn cancelled_and_forgotten_copies_leave_nothing() {
    let (d, j) = (dirs(), tempfile::tempdir().unwrap());
    let src = trip(&d.1);
    let run = |m: &mut Manager| {
        m.limit_all(30 << 20);
        let t = copy(m, src.join("big.mkv"), &d.2);
        while done(&t) < 10 << 20 {
            nap(5);
        }
        t
    };
    let mut m = with_journal(j.path());
    let t = run(&mut m);
    m.cancel(&t);
    assert_eq!(wait(&t), Status::Cancelled);
    assert!(ls(&d.2).is_empty() && all_files(j.path()).is_empty());
    run(&mut m);
    m.shutdown(Duration::from_secs(10));
    assert_eq!(all_files(&d.2).iter().filter(|p| p.to_string_lossy().ends_with(".part")).count(), 1);
    drop(m);
    let mut m = with_journal(j.path());
    easy_tui_core::resume::Trail::scan(j.path()).into_iter().for_each(|t| m.adopt(t));
    let id = m.tasks[0].id;
    m.forget(id).unwrap().discard();
    assert!(m.tasks.is_empty() && all_files(j.path()).is_empty());
    assert!(all_files(&d.2).iter().all(|p| !p.to_string_lossy().ends_with(".part")), "{:?}", ls(&d.2));
}
