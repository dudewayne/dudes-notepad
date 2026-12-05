//! Background line indexing.
//!
//! A worker thread scans the source in chunks with `memchr` and publishes line
//! start offsets as it goes, so the GUI can show and scroll the beginning of a
//! multi-GB file while the rest is still being counted.
//!
//! Memory: one `u64` per line. TODO: a sparse index (every Nth line) for
//! files with hundreds of millions of lines.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;

use crate::source::Source;

const CHUNK: usize = 8 * 1024 * 1024;

struct Shared {
    /// Byte offset of every line start found so far. Always starts with 0.
    starts: RwLock<Vec<usize>>,
    scanned: AtomicUsize,
    done: AtomicBool,
    cancel: AtomicBool,
}

pub struct LineIndexer {
    shared: Arc<Shared>,
    total: usize,
}

impl LineIndexer {
    /// Starts indexing `source` on a background thread.
    pub fn spawn(source: Source) -> Self {
        let total = source.len();
        let shared = Arc::new(Shared {
            starts: RwLock::new(vec![0]),
            scanned: AtomicUsize::new(0),
            done: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name("dnp-line-index".into())
            .spawn(move || scan(&source, &worker))
            .expect("failed to spawn line index thread");
        Self { shared, total }
    }

    pub fn is_done(&self) -> bool {
        self.shared.done.load(Ordering::Acquire)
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
        let done = self.is_done();
        let n = self.shared.starts.read().unwrap().len();
        if done { n } else { n - 1 }
    }

    /// Byte range of line `i`, excluding its line terminator.
    pub fn line_range(&self, i: usize) -> Option<std::ops::Range<usize>> {
        let done = self.is_done();
        let starts = self.shared.starts.read().unwrap();
        let start = *starts.get(i)?;
        let end = match starts.get(i + 1) {
            Some(&next) => next - 1, // drop '\n'; a trailing '\r' is the caller's job
            None if done => self.total,
            None => return None,
        };
        Some(start..end)
    }

    /// Line containing byte offset `pos` (binary search over known starts).
    pub fn line_of_offset(&self, pos: usize) -> usize {
        let starts = self.shared.starts.read().unwrap();
        match starts.binary_search(&pos) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }
}

impl Drop for LineIndexer {
    fn drop(&mut self) {
        self.shared.cancel.store(true, Ordering::Relaxed);
    }
}

fn scan(source: &Source, shared: &Shared) {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    for (n, chunk) in bytes.chunks(CHUNK).enumerate() {
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        let base = n * CHUNK;
        found.clear();
        found.extend(memchr::memchr_iter(b'\n', chunk).map(|i| base + i + 1));
        shared.starts.write().unwrap().extend_from_slice(&found);
        shared.scanned.store(base + chunk.len(), Ordering::Relaxed);
        source.release(base..base + chunk.len());
    }
    // A trailing '\n' opens an empty last line, as in Notepad++.
    shared.done.store(true, Ordering::Release);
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
        assert_eq!(idx.line_of_offset(5), 2);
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
