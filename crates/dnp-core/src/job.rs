//! Work on a background thread, with progress and cancellation.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

/// Outcome of polling a [`Job`].
pub enum JobStatus<T> {
    Running,
    Done(T),
    /// The worker thread panicked.
    Died,
}

/// Work running on its own thread, with progress and cancellation.
pub struct Job<T> {
    rx: mpsc::Receiver<T>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    total: usize,
}

impl<T: Send + 'static> Job<T> {
    /// `total` is the progress value meaning 100% (0 if unknown).
    pub fn spawn(
        total: usize,
        on_done: impl FnOnce() + Send + 'static,
        work: impl FnOnce(&AtomicBool, &AtomicUsize) -> T + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicUsize::new(0));
        let (c, p) = (Arc::clone(&cancel), Arc::clone(&progress));
        std::thread::Builder::new()
            .name("dnp-worker".into())
            .spawn(move || {
                let _ = tx.send(work(&c, &p));
                on_done();
            })
            .expect("failed to spawn worker thread");
        Self {
            rx,
            cancel,
            progress,
            total,
        }
    }

    pub fn poll(&self) -> JobStatus<T> {
        match self.rx.try_recv() {
            Ok(v) => JobStatus::Done(v),
            Err(mpsc::TryRecvError::Empty) => JobStatus::Running,
            Err(mpsc::TryRecvError::Disconnected) => JobStatus::Died,
        }
    }

    /// Asks the worker to stop; it still reports what it found so far.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Fraction done, if the total is known.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| self.progress.load(Ordering::Relaxed) as f32 / self.total as f32)
    }

    /// Raw progress counter (e.g. files searched).
    pub fn units(&self) -> usize {
        self.progress.load(Ordering::Relaxed)
    }
}
