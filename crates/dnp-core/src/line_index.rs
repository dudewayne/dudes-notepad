//! Background newline indexing of the original file.
//!
//! A worker thread scans the source in chunks with `memchr` and publishes the
//! offsets of `'\n'` bytes as it goes, so the GUI can show and scroll the
//! beginning of a multi-GB file while the rest is still being counted. When it
//! finishes, the list is frozen into an `Arc` the piece table can share.
//!
//! Memory: one `usize` per line. TODO: a sparse index (every Nth line) for
//! files with hundreds of millions of lines.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread;

use crate::source::Source;

const CHUNK: usize = 8 * 1024 * 1024;

/// Sorted offsets of every `'\n'` in a buffer.
pub type Newlines = Arc<Vec<usize>>;

struct Shared {
    /// Newlines found so far, while scanning.
    partial: RwLock<Vec<usize>>,
    /// The complete list, set once scanning is done.
    complete: OnceLock<Newlines>,
    scanned: AtomicUsize,
    cancel: AtomicBool,
}

pub struct LineIndexer {
    shared: Arc<Shared>,
    total: usize,
}

impl LineIndexer {
    /// Starts indexing `source` on a background thread.
    pub fn spawn(source: Source) -> Self {
        Self::spawn_with_notify(source, || {})
    }

    /// Like [`spawn`](Self::spawn); `on_done` runs on the worker when finished
    /// (the GUI passes a repaint request).
    pub fn spawn_with_notify(source: Source, on_done: impl FnOnce() + Send + 'static) -> Self {
        let total = source.len();
        let shared = Arc::new(Shared {
            partial: RwLock::new(Vec::new()),
            complete: OnceLock::new(),
            scanned: AtomicUsize::new(0),
            cancel: AtomicBool::new(false),
        });
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name("dnp-line-index".into())
            .spawn(move || {
                if scan(&source, &worker) {
                    on_done();
                }
            })
            .expect("failed to spawn line index thread");
        Self { shared, total }
    }

    /// The finished newline list, once scanning is complete.
    pub fn complete(&self) -> Option<&Newlines> {
        self.shared.complete.get()
    }

    pub fn is_done(&self) -> bool {
        self.complete().is_some()
    }

    /// Indexing progress in 0.0..=1.0.
    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            return 1.0;
        }
        self.shared.scanned.load(Ordering::Relaxed) as f32 / self.total as f32
    }

    /// Number of lines whose full extent is known. While indexing, the last
    /// partially scanned line is not counted.
    pub fn line_count(&self) -> usize {
        match self.complete() {
            Some(nl) => nl.len() + 1,
            None => self.shared.partial.read().unwrap().len(),
        }
    }

    /// Line containing byte offset `pos`, as far as indexed.
    pub fn line_of_offset(&self, pos: usize) -> usize {
        let count = |nl: &[usize]| nl.partition_point(|&o| o < pos);
        match self.complete() {
            Some(nl) => count(nl),
            None => count(&self.shared.partial.read().unwrap()),
        }
    }

    /// Byte range of line `i`, excluding its `'\n'` (a `'\r'` before it stays).
    pub fn line_range(&self, i: usize) -> Option<Range<usize>> {
        match self.complete() {
            Some(nl) => line_range_in(nl, i, Some(self.total)),
            None => line_range_in(&self.shared.partial.read().unwrap(), i, None),
        }
    }
}

/// Line `i` of a buffer with newlines `nl`. `total` is the buffer length if
/// the list is complete; otherwise the unterminated last line is unknown.
fn line_range_in(nl: &[usize], i: usize, total: Option<usize>) -> Option<Range<usize>> {
    let start = if i == 0 { 0 } else { *nl.get(i - 1)? + 1 };
    let end = match nl.get(i) {
        Some(&end) => end,
        None => total?,
    };
    Some(start..end)
}

impl Drop for LineIndexer {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }
}

/// Returns false if cancelled.
fn scan(source: &Source, shared: &Shared) -> bool {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    for (n, chunk) in bytes.chunks(CHUNK).enumerate() {
        if shared.cancel.load(Ordering::Relaxed) {
            return false;
        }
        let base = n * CHUNK;
        found.clear();
        found.extend(memchr::memchr_iter(b'\n', chunk).map(|i| base + i));
        shared.partial.write().unwrap().extend_from_slice(&found);
        shared.scanned.store(base + chunk.len(), Ordering::Relaxed);
        source.release(base..base + chunk.len());
    }
    let all = std::mem::take(&mut *shared.partial.write().unwrap());
    let _ = shared.complete.set(Arc::new(all));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(s: &str) -> LineIndexer {
        let idx = LineIndexer::spawn(Source::from_bytes(s.as_bytes().to_vec()));
        while !idx.is_done() {
            thread::yield_now();
        }
        idx
    }

    #[test]
    fn counts_lines() {
        assert_eq!(index("").line_count(), 1);
        assert_eq!(index("one").line_count(), 1);
        assert_eq!(index("one\ntwo").line_count(), 2);
        assert_eq!(index("one\ntwo\n").line_count(), 3);
    }

    #[test]
    fn ranges() {
        let idx = index("ab\n\ncde");
        assert_eq!(idx.line_range(0), Some(0..2));
        assert_eq!(idx.line_range(1), Some(3..3));
        assert_eq!(idx.line_range(2), Some(4..7));
        assert_eq!(idx.line_range(3), None);
    }

    #[test]
    fn partial_hides_unfinished_line() {
        assert_eq!(line_range_in(&[2], 0, None), Some(0..2));
        assert_eq!(line_range_in(&[2], 1, None), None);
        assert_eq!(line_range_in(&[2], 1, Some(5)), Some(3..5));
    }

    #[test]
    fn spans_chunk_boundaries() {
        let line = "x".repeat(999) + "\n";
        let s = line.repeat(CHUNK / 1000 * 3);
        let idx = index(&s);
        assert_eq!(idx.line_count(), CHUNK / 1000 * 3 + 1);
        assert_eq!(
            idx.line_range(12345),
            Some(12345 * 1000..12345 * 1000 + 999)
        );
    }
}
