//! A document: the file it came from, its text, and what we know about it.

use std::path::{Path, PathBuf};

use crate::encoding::{LineEnding, TextEncoding};
use crate::error::Result;
use crate::line_index::LineIndexer;
use crate::piece_table::PieceTable;
use crate::source::Source;

pub struct Document {
    path: Option<PathBuf>,
    table: PieceTable,
    // TODO: the index describes the original only; keep it in sync with edits.
    lines: LineIndexer,
    pub encoding: TextEncoding,
    pub line_ending: LineEnding,
}

impl Document {
    pub fn new_empty() -> Self {
        Self::from_source(None, Source::Empty)
    }

    /// Opens `path` instantly: maps it and starts indexing in the background.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = Source::open(path)?;
        Ok(Self::from_source(Some(path.to_owned()), source))
    }

    pub fn from_source(path: Option<PathBuf>, source: Source) -> Self {
        let encoding = TextEncoding::detect(source.as_bytes());
        let line_ending = LineEnding::detect(source.as_bytes());
        Self {
            path,
            lines: LineIndexer::spawn(source.clone()),
            table: PieceTable::new(source),
            encoding,
            line_ending,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// File name for tabs and the title bar.
    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "new 1".to_owned())
    }

    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    pub fn lines(&self) -> &LineIndexer {
        &self.lines
    }

    pub fn table(&self) -> &PieceTable {
        &self.table
    }

    /// Bytes of line `i` without its terminator, at most `max_bytes` long.
    /// The cap keeps a single multi-GB line from freezing the UI.
    pub fn line_bytes(&self, i: usize, max_bytes: usize) -> Option<Vec<u8>> {
        let r = self.lines.line_range(i)?;
        let end = r.end.min(r.start + max_bytes);
        let mut bytes = self.table.slice(r.start..end);
        if end == r.end && bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn open_file_and_read_lines() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"first\r\nsecond\r\nthird").unwrap();
        let doc = Document::open(f.path()).unwrap();
        while !doc.lines().is_done() {
            std::thread::yield_now();
        }
        assert_eq!(doc.line_ending, LineEnding::CrLf);
        assert_eq!(doc.lines().line_count(), 3);
        assert_eq!(doc.line_bytes(1, 1024).unwrap(), b"second");
        assert_eq!(doc.line_bytes(2, 3).unwrap(), b"thi");
    }

    #[test]
    fn open_empty_file() {
        let f = tempfile::NamedTempFile::new().unwrap();
        let doc = Document::open(f.path()).unwrap();
        assert!(doc.is_empty());
    }
}
