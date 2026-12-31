//! Настоящая корзина, но в своей временной папке. Отдельный файл — отдельный процесс: переменная окружения не заденет другие тесты.
#![cfg(all(unix, not(target_os = "macos")))]
use easy_tui_core::entry::{self, Entry};
use easy_tui_core::tasks::{Job, Manager, Options, Status};
use easy_tui_core::{trashcan, CancellationToken};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn list_restore_purge() {
    let d = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_DATA_HOME", d.path().join("data"));
    let home = d.path().join("home");
    fs::create_dir_all(home.join("dir/sub")).unwrap();
    fs::write(home.join("отчёт.txt"), "1").unwrap();
    fs::write(home.join("dir/sub/x"), "x").unwrap();
    fs::write(home.join(".hidden"), "h").unwrap();
    std::os::unix::fs::symlink("/nowhere", home.join("link")).unwrap();
    let mut m = Manager::new(Options { workers: 1, verify_content: false, seven_zip: None, copies: None }, |_| {});
    let mut run = |j: Job| {
        let t = m.submit(j);
        while t.active() {
            std::thread::sleep(Duration::from_millis(2));
        }
        t
    };
    let list = || entry::read_dir(trashcan::root(), &CancellationToken::new()).unwrap();
    let all: Vec<PathBuf> = ["отчёт.txt", "dir", ".hidden", "link"].iter().map(|n| home.join(n)).collect();
    assert_eq!(run(Job::Trash(all.clone())).status(), Status::Done);
    // второй файл с тем же именем получает в корзине другое имя, а показан под своим
    fs::write(&all[0], "2").unwrap();
    assert_eq!(run(Job::Trash(vec![all[0].clone()])).status(), Status::Done);
    let v = list();
    assert_eq!((v.len(), trashcan::count()), (5, Some(5)));
    let named = |v: &[Entry], n: &str| v.iter().filter(|e| e.name == n).map(|e| e.path.clone()).collect::<Vec<_>>();
    let (reports, dir) = (named(&v, "отчёт.txt"), named(&v, "dir")[0].clone());
    assert_eq!(reports.len(), 2);
    assert!(v.iter().all(|e| !e.hidden && e.mtime.is_some()));
    let it = trashcan::item(&dir.join("sub/x")).unwrap();
    assert_eq!((it.from.as_deref(), it.when().is_some()), (Some(home.canonicalize().unwrap().as_path()), true));
    assert!(trashcan::holds(&dir.join("sub")) && trashcan::holds(trashcan::root()) && !trashcan::holds(&home));
    assert!(trashcan::shown(&dir.join("sub")).unwrap().ends_with("dir/sub"));

    // оба возвращаются, ни один не затирает другой
    let t = run(Job::Restore(vec![reports[0].clone(), reports[1].clone(), dir.clone()], None));
    assert_eq!(t.status(), Status::Done);
    let mut got = [fs::read_to_string(&all[0]).unwrap(), fs::read_to_string(home.join("отчёт_1.txt")).unwrap()];
    got.sort();
    assert_eq!(got, ["1", "2"]);
    assert_eq!(fs::read_to_string(home.join("dir/sub/x")).unwrap(), "x");
    assert_eq!(list().len(), 2);

    // в другую папку, которой ещё нет; ссылка возвращается ссылкой
    let to = d.path().join("other/place");
    let v = list();
    assert_eq!(run(Job::Restore(named(&v, "link"), Some(to.clone()))).status(), Status::Done);
    assert_eq!(fs::read_link(to.join("link")).unwrap(), PathBuf::from("/nowhere"));

    // удаляется только то, что лежит в корзине; описание исчезает вместе с файлом
    run(Job::Purge(vec![named(&v, ".hidden")[0].clone(), all[0].clone()]));
    assert!(all[0].exists());
    assert_eq!((list().len(), trashcan::count()), (0, Some(0)));
    assert_eq!(fs::read_dir(d.path().join("data/Trash/info")).unwrap().count(), 0);
    // уже исчезнувшее даёт понятную ошибку, а не тишину
    assert!(matches!(run(Job::Restore(vec![dir], None)).status(), Status::Failed(_)));
}
