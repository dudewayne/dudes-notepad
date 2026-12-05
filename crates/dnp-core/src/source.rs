//! The read-only original contents of a document.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

use crate::error::{Error, Result};

/// Immutable bytes a document was loaded from. Cheap to clone (shared).
#[derive(Clone)]
pub enum Source {
    Empty,
    /// A memory-mapped file: opening costs nothing regardless of size.
    Mapped(Arc<Mmap>),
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
        // file while it is open, reads past the new end raise SIGBUS.
        // TODO: watch the file and copy/re-open before that can happen.
        let map = unsafe { Mmap::map(&file) }.map_err(open_err)?;
        #[cfg(unix)]
        let _ = map.advise(memmap2::Advice::Sequential);
        Ok(Source::Mapped(Arc::new(map)))
    }

    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Source::Owned(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Source::Empty => &[],
            Source::Mapped(m) => m,
            Source::Owned(b) => b,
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
                    range.start,
                    range.len(),
                )
            };
        }
        #[cfg(not(unix))]
        let _ = range;
    }

    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
