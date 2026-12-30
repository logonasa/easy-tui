//! Планировщик фоновых операций: очередь и фиксированное число рабочих потоков.
use crate::archive::{self, Compress, Extract};
use crate::fsops::{self, Conflict, Ctx, Progress};
use crate::clash::Plan;
use crate::flow::{Flow, Throttle};
use crate::undo::{self, Step};
use crate::{arcfs, tr, trashcan, CancellationToken};
use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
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
    /// Время работы без пауз.
    pub fn elapsed(&self) -> Duration {
        let s = self.state.lock().unwrap();
        let all = match (s.started, s.finished) {
            (Some(a), Some(b)) => b - a,
            (Some(a), None) => a.elapsed(),
            _ => return Duration::ZERO,
        };
        all.saturating_sub(self.flow().rested())
    }
    pub fn flow(&self) -> &Flow {
        &self.progress.flow
    }
    pub fn paused(&self) -> bool {
        self.active() && self.flow().paused()
    }
    /// Прогресс в байтах: есть скорость и действует лимит.
    pub fn in_bytes(&self) -> bool {
        self.progress.bytes.load(Relaxed)
    }
    /// Байт в секунду: сейчас, а у законченной операции в среднем.
    pub fn speed(&self) -> Option<u64> {
        if !self.in_bytes() {
            return None;
        }
        let secs = self.elapsed().as_secs_f64();
        let mean = || (secs > 0.2).then(|| (self.progress.done.load(Relaxed) as f64 / secs) as u64);
        if self.active() { self.flow().speed().or_else(mean) } else { mean() }
    }
    pub fn eta(&self) -> Option<Duration> {
        if self.status() != Status::Running {
            return None;
        }
        let (done, total) = (self.progress.done.load(Relaxed), self.progress.total.load(Relaxed));
        if let Some(v) = self.speed() {
            return (v > 0 && total > done).then(|| Duration::from_secs((total - done) / v));
        }
        let r = self.ratio();
        (r > 0.01).then(|| Duration::from_secs_f64(self.elapsed().as_secs_f64() * (1.0 - r) / r))
    }
}

pub struct Options {
    pub workers: usize,
    pub verify_content: bool,
    pub seven_zip: Option<PathBuf>,
}

pub struct Manager {
    pub tasks: Vec<Arc<Task>>,
    /// Общий лимит скорости.
    pub limit: Arc<Throttle>,
    pool: Arc<Pool>,
    next: u64,
}

struct Pool {
    opts: Options,
    /// Вызывается из рабочего потока, когда задача началась и когда закончилась.
    notify: Box<dyn Fn(Arc<Task>) + Send + Sync>,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<(Job, Arc<Task>)>,
    running: Vec<Arc<Task>>,
}

impl Pool {
    /// Запускает из очереди всё, чему хватает места. Операция на паузе места не занимает.
    fn pump(self: &Arc<Self>) {
        let mut x = self.inner.lock().unwrap();
        loop {
            let busy = x.running.iter().filter(|t| !t.flow().paused() || t.cancel.is_cancelled()).count();
            let free = busy < self.opts.workers.max(1);
            // отменённая не ждёт очереди: ей нечего делать
            let ready = |t: &Task| t.cancel.is_cancelled() || free && !t.flow().paused();
            let Some(i) = x.queue.iter().position(|q| ready(&q.1)) else { return };
            let Some((job, task)) = x.queue.remove(i) else { return };
            x.running.push(task.clone());
            let pool = self.clone();
            std::thread::spawn(move || {
                pool.work(job, &task);
                pool.inner.lock().unwrap().running.retain(|t| t.id != task.id);
                pool.pump();
            });
        }
    }

    fn work(&self, job: Job, task: &Arc<Task>) {
        if !task.cancel.is_cancelled() {
            {
                let mut s = task.state.lock().unwrap();
                s.status = Status::Running;
                s.started = Some(Instant::now());
            }
            (self.notify)(task.clone());
        }
        // паника в одной операции не должна остановить остальные
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job, task, &self.opts)))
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
        // время после конца паузой не считается
        task.flow().pause(false);
        (self.notify)(task.clone());
    }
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
        let pool = Arc::new(Pool { opts, notify: Box::new(notify), inner: Default::default() });
        Manager { tasks: Vec::new(), limit: Default::default(), pool, next: 1 }
    }

    pub fn pause(&self, t: &Task, on: bool) {
        if t.active() {
            t.flow().pause(on);
        }
        self.pool.pump();
    }

    pub fn cancel(&self, t: &Task) {
        t.cancel.cancel();
        self.pool.pump();
    }

    /// Лимит для всех операций; свои лимиты сбрасываются.
    pub fn limit_all(&self, rate: u64) {
        self.limit.set(rate);
        self.tasks.iter().for_each(|t| t.flow().set_limit(None));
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
            progress: Progress { flow: Arc::new(Flow::new(self.limit.clone())), ..Default::default() },
            cancel: CancellationToken::new(),
            archive,
            state: Mutex::new(State { status: Status::Queued, started: None, finished: None, results: vec![] }),
            undo: Default::default(),
        });
        self.next += 1;
        self.tasks.push(task.clone());
        self.pool.inner.lock().unwrap().queue.push_back((job, task.clone()));
        self.pool.pump();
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
        self.pool.pump();
        let start = Instant::now();
        while self.active() > 0 && start.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn run(job: Job, task: &Task, o: &Options) -> Result<Vec<PathBuf>> {
    let ctx = Ctx { cancel: &task.cancel, progress: &task.progress, verify_content: o.verify_content, undo: &task.undo, plan: None };
    ctx.check()?;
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
