//! The read-only original contents of a document.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

use crate::error::{Error, Result};
use crate::mapguard::Guard;

/// A file mapping protected against truncation by other programs (see
/// [`crate::mapguard`]).
pub struct Mapping {
    // Declared first: unregistered before the mapping goes away.
    guard: Option<Guard>,
    map: Mmap,
    /// Leading bytes that are not text (a byte order mark).
    skip: usize,
}

impl std::ops::Deref for Mapping {
    type Target = Mmap;
    fn deref(&self) -> &Mmap {
        &self.map
    }
}

/// Immutable bytes a document was loaded from. Cheap to clone (shared).
#[derive(Clone)]
pub enum Source {
    Empty,
    /// A memory-mapped file: opening costs nothing regardless of size.
    Mapped(Arc<Mapping>),
    /// In-memory bytes (tests, stdin, files that cannot be mapped).
    Owned(Arc<[u8]>),
}

impl Source {
    /// Memory-maps `path`. Empty files are not mappable and become [`Source::Empty`].
    pub fn open(path: &Path) -> Result<Self> {
        let open_err = |source| Error::Open {
            path: path.to_owned(),
            source,
        };
        let file = File::open(path).map_err(open_err)?;
        let len = file.metadata().map_err(open_err)?.len();
        if len == 0 {
            return Ok(Source::Empty);
        }
        // SAFETY: the mapping is read-only. If another process truncates the
        // file while it is open, reads past the new end raise SIGBUS; the
        // guard turns those pages into zeros instead (see `mapguard`).
        let map = unsafe { Mmap::map(&file) }.map_err(open_err)?;
        #[cfg(unix)]
        let _ = map.advise(memmap2::Advice::Sequential);
        let guard = Guard::new(map.as_ptr(), map.len());
        Ok(Source::Mapped(Arc::new(Mapping {
            guard,
            map,
            skip: 0,
        })))
    }

    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Source::Owned(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Source::Empty => &[],
            Source::Mapped(m) => &m.map[m.skip..],
            Source::Owned(b) => b,
        }
    }

    /// The same bytes without the first `n` (a byte order mark). Free for
    /// a mapped file.
    pub fn skip(self, n: usize) -> Self {
        if n == 0 {
            return self;
        }
        match self {
            Source::Empty => Source::Empty,
            Source::Owned(b) => Source::from_bytes(&b[n.min(b.len())..]),
            Source::Mapped(m) => match Arc::try_unwrap(m) {
                Ok(mut m) => {
                    m.skip = (m.skip + n).min(m.map.len());
                    Source::Mapped(Arc::new(m))
                }
                Err(m) => Source::from_bytes(&m.map[(m.skip + n).min(m.map.len())..]),
            },
        }
    }

    /// Tells the kernel the pages of `range` are not needed right now, so a
    /// full scan (line indexing, search) does not leave the whole file
    /// resident. They are transparently re-read from disk on next access.
    pub fn release(&self, range: std::ops::Range<usize>) {
        #[cfg(unix)]
        if let Source::Mapped(m) = self {
            // SAFETY: the mapping is a read-only, shared file mapping, so
            // dropping pages loses nothing: they are re-faulted from the file.
            let _ = unsafe {
                m.unchecked_advise_range(
                    memmap2::UncheckedAdvice::DontNeed,
                    range.start + m.skip,
                    range.len(),
                )
            };
        }
        #[cfg(not(unix))]
        let _ = range;
    }

    /// Whether another program cut the file short while it was mapped, so
    /// part of it now reads as NUL bytes.
    pub fn was_truncated(&self) -> bool {
        match self {
            Source::Mapped(m) => m.guard.as_ref().is_some_and(Guard::was_hit),
            _ => false,
        }
    }

    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_file_reads_zeros_instead_of_crashing() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut f, &vec![b'x'; 3 * 4096 + 100]).unwrap();
        let src = Source::open(f.path()).unwrap();
        assert_eq!(src.as_bytes()[0], b'x');
        assert!(!src.was_truncated());
        src.release(0..src.len()); // force the next reads to fault
        f.as_file().set_len(4096).unwrap();
        let bytes = src.as_bytes();
        assert_eq!(bytes[100], b'x'); // still inside the file
        assert_eq!(bytes[2 * 4096 + 7], 0); // past the new end: zero, no SIGBUS
        assert_eq!(bytes[bytes.len() - 1], 0);
        assert!(src.was_truncated());
    }
}
