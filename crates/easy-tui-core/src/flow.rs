//! Пауза и ограничение скорости фоновых операций.
use crate::fsops::CANCELLED;
use crate::CancellationToken;
use anyhow::{bail, Result};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Ниже этого лимита обмен с хранилищем обрывался бы по времени ожидания.
pub const SLOWEST: u64 = 64 * 1024;
const STEP: Duration = Duration::from_millis(50);

/// Отмеряет байты так, чтобы в среднем выходило не больше `rate` в секунду. 0 — без лимита.
#[derive(Default)]
pub struct Throttle {
    rate: AtomicU64,
    /// Когда можно передавать следующую порцию.
    next: Mutex<Option<Instant>>,
}

impl Throttle {
    pub fn rate(&self) -> u64 {
        self.rate.load(Relaxed)
    }
    pub fn set(&self, rate: u64) {
        self.rate.store(rate, Relaxed);
        *self.next.lock().unwrap() = None;
    }
    /// Занимает место под `n` байт и говорит, до какого времени подождать.
    fn book(&self, n: u64) -> Option<Instant> {
        let rate = self.rate();
        if rate == 0 {
            return None;
        }
        let now = Instant::now();
        let mut next = self.next.lock().unwrap();
        let until = next.filter(|t| *t > now).unwrap_or(now) + Duration::from_secs_f64(n as f64 / rate as f64);
        *next = Some(until);
        Some(until)
    }
}

#[derive(Default)]
struct Rest {
    since: Option<Instant>,
    total: Duration,
}

/// Управление одной операцией: его меняет интерфейс, а рабочий поток слушается.
#[derive(Default)]
pub struct Flow {
    paused: AtomicBool,
    rest: Mutex<Rest>,
    /// Свой лимит важнее общего.
    has_own: AtomicBool,
    own: Throttle,
    all: Arc<Throttle>,
    speed: Mutex<Speed>,
}

impl Flow {
    pub fn new(all: Arc<Throttle>) -> Flow {
        Flow { all, ..Default::default() }
    }
    pub fn paused(&self) -> bool {
        self.paused.load(Relaxed)
    }
    pub(crate) fn pause(&self, on: bool) {
        let mut r = self.rest.lock().unwrap();
        if on {
            r.since.get_or_insert_with(Instant::now);
        } else if let Some(t) = r.since.take() {
            r.total += t.elapsed();
        }
        self.paused.store(on, Relaxed);
    }
    /// Сколько операция простояла на паузе.
    pub fn rested(&self) -> Duration {
        let r = self.rest.lock().unwrap();
        r.total + r.since.map_or(Duration::ZERO, |t| t.elapsed())
    }
    /// `None` — как у всех.
    pub fn set_limit(&self, rate: Option<u64>) {
        self.own.set(rate.unwrap_or(0));
        self.has_own.store(rate.is_some(), Relaxed);
    }
    pub fn own_limit(&self) -> Option<u64> {
        self.has_own.load(Relaxed).then(|| self.own.rate())
    }
    fn throttle(&self) -> &Throttle {
        if self.has_own.load(Relaxed) { &self.own } else { &self.all }
    }
    /// Действующий лимит, 0 — нет.
    pub fn limit(&self) -> u64 {
        self.throttle().rate()
    }
    /// Порция для чтения: при малом лимите мелкая, чтобы полоса шла ровно, а отмена срабатывала сразу.
    pub(crate) fn chunk(&self, most: usize) -> usize {
        match self.limit() {
            0 => most,
            r => ((r / 8) as usize).clamp(4096, most.max(4096)),
        }
    }
    /// Стоит, пока операция на паузе.
    pub fn wait(&self, cancel: &CancellationToken) -> Result<()> {
        loop {
            if cancel.is_cancelled() {
                bail!(CANCELLED);
            }
            if !self.paused() {
                return Ok(());
            }
            std::thread::sleep(STEP);
        }
    }
    /// Вызывается после передачи `n` байт: держит скорость не выше лимита.
    pub(crate) fn passed(&self, n: u64, cancel: &CancellationToken) -> Result<()> {
        let was = self.limit();
        let Some(until) = self.throttle().book(n) else { return Ok(()) };
        // сменили лимит или поставили на паузу — прежнее ожидание больше не нужно
        while self.limit() == was && !self.paused() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            if cancel.is_cancelled() {
                bail!(CANCELLED);
            }
            std::thread::sleep(left.min(STEP));
        }
        Ok(())
    }
}

/// Скорость по замерам, для графика и оставшегося времени.
#[derive(Default)]
pub struct Speed {
    last: Option<(Instant, u64)>,
    /// Байт в секунду, новые в конце.
    marks: VecDeque<u64>,
}

const EVERY: Duration = Duration::from_millis(500);
const KEEP: usize = 240;
/// Столько последних замеров усредняет «сейчас».
const RECENT: usize = 6;

impl Speed {
    fn take(&mut self, now: Instant, done: u64) {
        let Some((at, was)) = self.last else {
            self.last = Some((now, done));
            return;
        };
        let gap = now - at;
        if gap >= EVERY {
            self.marks.push_back((done.saturating_sub(was) as f64 / gap.as_secs_f64()) as u64);
            if self.marks.len() > KEEP {
                self.marks.pop_front();
            }
            self.last = Some((now, done));
        }
    }
    fn now(&self) -> Option<u64> {
        let n = self.marks.len().min(RECENT);
        (n > 0).then(|| self.marks.iter().rev().take(n).sum::<u64>() / n as u64)
    }
}

impl Flow {
    /// Замер скорости; вызывать часто, лишние вызовы не вредят. На паузе график замирает.
    pub fn sample(&self, done: u64) {
        let mut s = self.speed.lock().unwrap();
        if self.paused() {
            s.last = None;
        } else {
            s.take(Instant::now(), done);
        }
    }
    pub fn speed(&self) -> Option<u64> {
        self.speed.lock().unwrap().now()
    }
    pub fn history(&self) -> Vec<u64> {
        self.speed.lock().unwrap().marks.iter().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_rate() {
        let (f, c) = (Flow::default(), CancellationToken::new());
        f.set_limit(Some(1 << 20));
        let t = Instant::now();
        for _ in 0..4 {
            f.passed(1 << 17, &c).unwrap();
        }
        let s = t.elapsed().as_secs_f64();
        assert!((0.45..1.2).contains(&s), "{s}");
        // без лимита не ждёт
        f.set_limit(None);
        let t = Instant::now();
        f.passed(1 << 40, &c).unwrap();
        assert!(t.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn a_new_limit_ends_the_old_wait() {
        let all = Arc::new(Throttle::default());
        all.set(SLOWEST);
        let (f, c) = (Flow::new(all.clone()), CancellationToken::new());
        assert_eq!((f.limit(), f.own_limit()), (SLOWEST, None));
        std::thread::scope(|s| {
            let w = s.spawn(|| f.passed(1 << 30, &c));
            std::thread::sleep(Duration::from_millis(120));
            all.set(0);
            let t = Instant::now();
            w.join().unwrap().unwrap();
            assert!(t.elapsed() < Duration::from_secs(1));
        });
        all.set(5);
        f.set_limit(Some(0));
        assert_eq!(f.limit(), 0, "свой лимит важнее общего");
    }

    #[test]
    fn pause_holds_and_is_not_counted() {
        let (f, c) = (Flow::default(), CancellationToken::new());
        f.pause(true);
        f.pause(true);
        std::thread::scope(|s| {
            let w = s.spawn(|| f.wait(&c));
            std::thread::sleep(Duration::from_millis(150));
            assert!(!w.is_finished());
            f.pause(false);
            w.join().unwrap().unwrap();
        });
        let r = f.rested();
        assert!(r >= Duration::from_millis(150) && f.rested() == r);
        f.pause(true);
        c.cancel();
        assert!(f.wait(&c).is_err());
    }

    #[test]
    fn measures_speed() {
        let (mut s, t) = (Speed::default(), Instant::now());
        for i in 0..=10u64 {
            s.take(t + EVERY * i as u32, i * 1000);
        }
        assert_eq!((s.now(), s.marks.len()), (Some(2000), 10));
        s.take(t + EVERY * 10 + Duration::from_millis(10), 99999);
        assert_eq!(s.marks.len(), 10, "слишком частые вызовы пропускаются");
    }
}
