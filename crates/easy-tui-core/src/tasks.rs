//! Планировщик фоновых операций: очередь и фиксированное число рабочих потоков.
use crate::archive::{self, Compress, Extract};
use crate::fsops::{self, Conflict, Ctx, Progress};
use crate::clash::Plan;
use crate::undo::{self, Step};
use crate::{arcfs, tr, trashcan, CancellationToken};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Job {
    /// `plan` — решения о занятых именах; без него действует `policy`.
    Paste { items: Vec<PathBuf>, dest: PathBuf, cut: bool, policy: Conflict, plan: Option<Plan> },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Compress(Compress),
    Extract(Extract),
    Undo(Vec<Step>),
    /// Вернуть из корзины; `None` — на прежнее место.
    Restore(Vec<PathBuf>, Option<PathBuf>),
    /// Удалить из корзины навсегда.
    Purge(Vec<PathBuf>),
    /// Пары «откуда, куда», копируются с заменой.
    Sync(Vec<(PathBuf, PathBuf)>),
    #[cfg(unix)]
    Perms(crate::perms::Change),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Trash,
    Delete,
    Compress,
    Extract,
    Undo,
    Restore,
    #[cfg(unix)]
    Perms,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

pub struct Task {
    pub id: u64,
    pub kind: Kind,
    pub title: String,
    pub progress: Progress,
    pub cancel: CancellationToken,
    /// Архив распаковки — чтобы повторить попытку с паролем.
    pub archive: Option<(PathBuf, PathBuf, archive::ExtractTo, bool)>,
    state: Mutex<State>,
    undo: Mutex<Vec<Step>>,
}

struct State {
    status: Status,
    started: Option<Instant>,
    finished: Option<Instant>,
    results: Vec<PathBuf>,
}

impl Task {
    pub fn status(&self) -> Status {
        self.state.lock().unwrap().status.clone()
    }
    pub fn results(&self) -> Vec<PathBuf> {
        self.state.lock().unwrap().results.clone()
    }
    /// Забирает записанное для отмены; второй раз вернёт пустой список.
    pub fn take_undo(&self) -> Vec<Step> {
        std::mem::take(&mut *self.undo.lock().unwrap())
    }
    pub fn active(&self) -> bool {
        matches!(self.status(), Status::Queued | Status::Running)
    }
    pub fn ratio(&self) -> f64 {
        if self.status() == Status::Done {
            return 1.0;
        }
        let t = self.progress.total.load(Relaxed);
        if t == 0 {
            return 0.0;
        }
        (self.progress.done.load(Relaxed) as f64 / t as f64).min(1.0)
    }
    pub fn elapsed(&self) -> Duration {
        let s = self.state.lock().unwrap();
        match (s.started, s.finished) {
            (Some(a), Some(b)) => b - a,
            (Some(a), None) => a.elapsed(),
            _ => Duration::ZERO,
        }
    }
    /// Байт в секунду — только для копирования, где прогресс измеряется байтами.
    pub fn speed(&self) -> Option<f64> {
        let secs = self.elapsed().as_secs_f64();
        (self.kind == Kind::Copy && secs > 0.2).then(|| self.progress.done.load(Relaxed) as f64 / secs)
    }
    pub fn eta(&self) -> Option<Duration> {
        let r = self.ratio();
        (self.status() == Status::Running && r > 0.01)
            .then(|| Duration::from_secs_f64(self.elapsed().as_secs_f64() * (1.0 - r) / r))
    }
}

pub struct Options {
    pub workers: usize,
    pub verify_content: bool,
    pub seven_zip: Option<PathBuf>,
}

pub struct Manager {
    pub tasks: Vec<Arc<Task>>,
    tx: mpsc::Sender<(Job, Arc<Task>)>,
    next: u64,
}

fn title(items: &[PathBuf]) -> String {
    let first = items
        .first()
        .map(|p| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    match items.len() {
        0 | 1 => first,
        n => format!("{first} (+{})", n - 1),
    }
}

/// Имена в корзине отличаются от прежних.
fn trash_title(v: &[PathBuf]) -> String {
    title(&v.iter().map(|p| trashcan::item(p).map_or_else(|| p.clone(), |i| i.name.into())).collect::<Vec<_>>())
}

impl Manager {
    /// `notify` вызывается из рабочего потока, когда задача началась и когда закончилась.
    pub fn new(opts: Options, notify: impl Fn(Arc<Task>) + Send + Sync + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<(Job, Arc<Task>)>();
        let rx = Arc::new(Mutex::new(rx));
        let opts = Arc::new(opts);
        let notify = Arc::new(notify);
        for _ in 0..opts.workers.max(1) {
            let (rx, opts, notify) = (rx.clone(), opts.clone(), notify.clone());
            std::thread::spawn(move || loop {
                let Ok((job, task)) = rx.lock().unwrap().recv() else { return };
                if !task.cancel.is_cancelled() {
                    {
                        let mut s = task.state.lock().unwrap();
                        s.status = Status::Running;
                        s.started = Some(Instant::now());
                    }
                    notify(task.clone());
                }
                // паника в одной операции не должна оставить очередь без рабочего потока
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job, &task, &opts)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("{}", tr!("внутренняя ошибка операции", "internal error in the operation"))));
                {
                    let mut s = task.state.lock().unwrap();
                    s.finished = Some(Instant::now());
                    s.status = match r {
                        Ok(v) => {
                            s.results = v;
                            Status::Done
                        }
                        Err(_) if task.cancel.is_cancelled() => Status::Cancelled,
                        Err(e) => Status::Failed(format!("{e:#}")),
                    };
                }
                notify(task);
            });
        }
        Manager { tasks: Vec::new(), tx, next: 1 }
    }

    pub fn submit(&mut self, job: Job) -> Arc<Task> {
        let mut archive = None;
        let (kind, title) = match &job {
            Job::Paste { items, cut, .. } => (if *cut { Kind::Move } else { Kind::Copy }, title(items)),
            Job::Trash(v) => (Kind::Trash, title(v)),
            Job::Delete(v) => (Kind::Delete, title(v)),
            Job::Compress(c) => (Kind::Compress, c.out_name.clone()),
            Job::Extract(x) => {
                archive = Some((x.archive.clone(), x.dest.clone(), x.to, x.overwrite));
                (Kind::Extract, title(std::slice::from_ref(&x.archive)))
            }
            Job::Undo(v) => (Kind::Undo, undo::title(v).into()),
            Job::Restore(v, _) => (Kind::Restore, trash_title(v)),
            Job::Purge(v) => (Kind::Delete, trash_title(v)),
            #[cfg(unix)]
            Job::Perms(c) => (Kind::Perms, title(&c.items)),
            Job::Sync(v) => (Kind::Copy, title(&v.iter().map(|p| p.0.clone()).collect::<Vec<_>>())),
        };
        let task = Arc::new(Task {
            id: self.next,
            kind,
            title,
            progress: Progress::default(),
            cancel: CancellationToken::new(),
            archive,
            state: Mutex::new(State { status: Status::Queued, started: None, finished: None, results: vec![] }),
            undo: Default::default(),
        });
        self.next += 1;
        self.tasks.push(task.clone());
        let _ = self.tx.send((job, task.clone()));
        task
    }

    pub fn active(&self) -> usize {
        self.tasks.iter().filter(|t| t.active()).count()
    }

    pub fn clear_finished(&mut self) {
        self.tasks.retain(|t| t.active());
    }

    /// Отменяет всё и ждёт, пока рабочие потоки уберут временные файлы.
    pub fn shutdown(&self, timeout: Duration) {
        for t in &self.tasks {
            t.cancel.cancel();
        }
        let start = Instant::now();
        while self.active() > 0 && start.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn run(job: Job, task: &Task, o: &Options) -> Result<Vec<PathBuf>> {
    let ctx = Ctx { cancel: &task.cancel, progress: &task.progress, verify_content: o.verify_content, undo: &task.undo, plan: None };
    if task.cancel.is_cancelled() {
        anyhow::bail!(fsops::CANCELLED);
    }
    let seven = || -> Result<&Path> {
        o.seven_zip.as_deref().context(tr!("7-Zip не найден: установите 7zz, 7z или 7za (см. easy-tui --check)", "7-Zip not found: install 7zz, 7z or 7za (see easy-tui --check)"))
    };
    match job {
        Job::Paste { items, dest, .. } if crate::storage::refuses_files(&dest).is_some() && !items.iter().all(|p| p.is_dir() || arcfs::stat(p).is_some_and(|s| s.is_dir)) => {
            Err(anyhow::anyhow!(crate::storage::refuses_files(&dest).unwrap_or_default()))
        }
        Job::Paste { items, dest, cut, policy, plan } => {
            let ctx = Ctx { plan: plan.as_ref(), ..ctx };
            if items.iter().any(|p| arcfs::is_inside(p)) {
                arcfs::copy_out(&items, &dest, policy, &ctx)
            } else {
                fsops::paste(&items, &dest, cut, policy, &ctx)
            }
        }
        Job::Restore(v, to) => trashcan::restore(&v, to.as_deref(), &ctx),
        Job::Purge(v) => trashcan::purge(&v, &ctx).map(|_| vec![]),
        Job::Trash(v) => fsops::trash(&v, &ctx).map(|_| vec![]),
        Job::Delete(v) => fsops::delete(&v, &ctx).map(|_| vec![]),
        Job::Compress(c) => archive::compress(seven()?, &c, &ctx).map(|p| vec![p]),
        Job::Extract(x) => archive::extract(seven()?, &x, &ctx).map(|p| vec![p]),
        Job::Undo(v) => undo::run(v, &ctx),
        Job::Sync(v) => fsops::copy_pairs(&v, &ctx),
        #[cfg(unix)]
        Job::Perms(c) => crate::perms::run(&c, &ctx),
    }
}
