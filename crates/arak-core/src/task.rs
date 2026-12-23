//! Long-running work with progress and cancellation, as the UI and CLI see it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

/// How a task ended, or that it has not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Cancelled,
    Failed(String),
}

type Waker = Arc<dyn Fn() + Send + Sync>;

struct Inner {
    id: u64,
    title: String,
    /// What the task is about (a game's key), so its row can show progress.
    subject: String,
    phase: Mutex<String>,
    done: AtomicU64,
    total: AtomicU64,
    state: Mutex<State>,
    cancel: CancellationToken,
    lines: Mutex<VecDeque<String>>,
    started: Instant,
    /// Recent (time, bytes) samples for the speed estimate.
    samples: Mutex<VecDeque<(Instant, u64)>>,
    waker: Waker,
}

/// A handle to a piece of work. Cheap to clone.
#[derive(Clone)]
pub struct Task(Arc<Inner>);

static NEXT: AtomicU64 = AtomicU64::new(1);
const MAX_LINES: usize = 200;

/// Returned by work that stopped because its task was cancelled.
#[derive(Debug, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

impl Task {
    pub fn new(title: impl Into<String>, subject: impl Into<String>, waker: Waker) -> Self {
        Self(Arc::new(Inner {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            title: title.into(),
            subject: subject.into(),
            phase: Mutex::default(),
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
            state: Mutex::new(State::Running),
            cancel: CancellationToken::new(),
            lines: Mutex::default(),
            started: Instant::now(),
            samples: Mutex::default(),
            waker,
        }))
    }

    /// A task nobody watches, for tests and one-off work.
    pub fn detached() -> Self {
        Self::new("", "", Arc::new(|| {}))
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }
    pub fn title(&self) -> &str {
        &self.0.title
    }
    pub fn subject(&self) -> &str {
        &self.0.subject
    }
    pub fn elapsed(&self) -> Duration {
        self.0.started.elapsed()
    }

    pub fn phase(&self) -> String {
        self.0.phase.lock().expect("task lock").clone()
    }

    /// Names the current step and records it as a line.
    pub fn set_phase(&self, phase: impl Into<String>) {
        let phase = phase.into();
        self.log(phase.clone());
        *self.0.phase.lock().expect("task lock") = phase;
        self.0.samples.lock().expect("task lock").clear();
        (self.0.waker)();
    }

    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        tracing::info!(task = self.0.id, "{line}");
        let mut lines = self.0.lines.lock().expect("task lock");
        if lines.len() == MAX_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    pub fn lines(&self) -> Vec<String> {
        self.0
            .lines
            .lock()
            .expect("task lock")
            .iter()
            .cloned()
            .collect()
    }

    /// Sets the size of the current step. Zero means unknown.
    pub fn set_total(&self, total: u64) {
        self.0.total.store(total, Ordering::Relaxed);
        self.0.done.store(0, Ordering::Relaxed);
    }

    pub fn set_done(&self, done: u64) {
        self.0.done.store(done, Ordering::Relaxed);
        self.sample();
    }

    pub fn advance(&self, by: u64) {
        self.0.done.fetch_add(by, Ordering::Relaxed);
        self.sample();
    }

    fn sample(&self) {
        let now = Instant::now();
        let mut samples = self.0.samples.lock().expect("task lock");
        if samples
            .back()
            .is_some_and(|(t, _)| now - *t < Duration::from_millis(100))
        {
            return;
        }
        samples.push_back((now, self.0.done.load(Ordering::Relaxed)));
        while samples
            .front()
            .is_some_and(|(t, _)| now - *t > Duration::from_secs(5))
        {
            samples.pop_front();
        }
        drop(samples);
        (self.0.waker)();
    }

    /// `(done, total)`; a zero total means the length is unknown.
    pub fn progress(&self) -> (u64, u64) {
        (
            self.0.done.load(Ordering::Relaxed),
            self.0.total.load(Ordering::Relaxed),
        )
    }

    pub fn fraction(&self) -> Option<f32> {
        let (done, total) = self.progress();
        (total > 0).then(|| (done as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }

    /// Bytes per second over the last few seconds.
    pub fn speed(&self) -> Option<f64> {
        let samples = self.0.samples.lock().expect("task lock");
        let (t0, b0) = samples.front()?;
        let (t1, b1) = samples.back()?;
        let seconds = (*t1 - *t0).as_secs_f64();
        (seconds > 0.5 && b1 > b0).then(|| (b1 - b0) as f64 / seconds)
    }

    pub fn cancel(&self) {
        self.0.cancel.cancel();
        (self.0.waker)();
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.is_cancelled()
    }
    pub fn token(&self) -> &CancellationToken {
        &self.0.cancel
    }
    /// Errors with [`Cancelled`] once the task was cancelled.
    pub fn check(&self) -> Result<(), Cancelled> {
        if self.is_cancelled() {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn state(&self) -> State {
        self.0.state.lock().expect("task lock").clone()
    }
    pub fn is_running(&self) -> bool {
        self.state() == State::Running
    }

    /// Records the outcome. Errors caused by a cancel read as cancelled.
    pub fn finish(&self, result: &anyhow::Result<()>) {
        let state = match result {
            Ok(()) => State::Done,
            Err(_) if self.is_cancelled() => State::Cancelled,
            Err(e) => State::Failed(format!("{e:#}")),
        };
        if let State::Failed(e) = &state {
            self.log(format!("Failed: {e}"));
        }
        *self.0.state.lock().expect("task lock") = state;
        (self.0.waker)();
    }
}

/// `1536` → `1.5 KB`. Decimal units, as Finder shows them.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_follows_cancel() {
        let task = Task::detached();
        task.cancel();
        task.finish(&Err(anyhow::anyhow!("socket closed")));
        assert_eq!(task.state(), State::Cancelled);
        let task = Task::detached();
        task.finish(&Err(anyhow::anyhow!("inner").context("outer")));
        assert_eq!(task.state(), State::Failed("outer: inner".into()));
    }

    #[test]
    fn bytes_read_like_finder() {
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1_500), "1.5 KB");
        assert_eq!(human_bytes(335_457_194), "335 MB");
        assert_eq!(human_bytes(82_400_000_000), "82.4 GB");
    }
}
