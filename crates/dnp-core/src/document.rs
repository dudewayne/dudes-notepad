//! A document: the file it came from, its text, edit history and what we
//! know about it.
//!
//! Lifecycle: a document opens instantly and is viewable while its newlines
//! are indexed in the background. Once indexing completes ([`Document::poll`])
//! the piece table is built and the document becomes editable.

use std::fs;
use std::io::{BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::encoding::{LineEnding, TextEncoding};
use crate::error::{Error, Result};
use crate::history::{Edit, History};
use crate::line_index::LineIndexer;
use crate::piece_table::{Fragment, PieceTable};
use crate::source::Source;
use crate::text::{self, CharClass};

/// How far word motions look along a line, so a giant line stays cheap.
const WORD_SCAN: usize = 64 * 1024;

pub struct Document {
    path: Option<PathBuf>,
    source: Source,
    lines: LineIndexer,
    /// Built once indexing is done; `None` means read-only, still indexing.
    table: Option<PieceTable>,
    history: History,
    pub encoding: TextEncoding,
    pub line_ending: LineEnding,
}

impl Document {
    pub fn new_empty() -> Self {
        let mut doc = Self::from_source(None, Source::Empty, || {});
        doc.poll();
        doc
    }

    /// Opens `path` instantly: maps it and starts indexing in the background.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_notify(path, || {})
    }

    /// Like [`open`](Self::open); `on_indexed` runs on the indexing thread
    /// when the document becomes ready (e.g. to request a repaint).
    pub fn open_with_notify(
        path: impl AsRef<Path>,
        on_indexed: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let path = path.as_ref();
        let source = Source::open(path)?;
        Ok(Self::from_source(Some(path.to_owned()), source, on_indexed))
    }

    pub fn from_source(
        path: Option<PathBuf>,
        source: Source,
        on_indexed: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            path,
            encoding: TextEncoding::detect(source.as_bytes()),
            line_ending: LineEnding::detect(source.as_bytes()),
            lines: LineIndexer::spawn_with_notify(source.clone(), on_indexed),
            source,
            table: None,
            history: History::new(),
        }
    }

    /// Builds the piece table once indexing finished. Cheap; call every frame.
    pub fn poll(&mut self) {
        if self.table.is_none()
            && let Some(nl) = self.lines.complete()
        {
            self.table = Some(PieceTable::new(self.source.clone(), nl.clone()));
        }
    }

    /// Fully indexed: line numbers and counts are exact.
    pub fn is_ready(&self) -> bool {
        self.table.is_some()
    }

    /// Editing needs the full index, and for now UTF-8 text.
    /// TODO: transcode other encodings instead of refusing to edit them.
    pub fn is_editable(&self) -> bool {
        self.is_ready() && self.encoding.encoding == encoding_rs::UTF_8
    }

    /// Fraction of the file indexed so far.
    pub fn index_progress(&self) -> f32 {
        self.lines.progress()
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
            .unwrap_or_else(|| "new".to_owned())
    }

    pub fn len(&self) -> usize {
        self.table
            .as_ref()
            .map_or(self.source.len(), PieceTable::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified()
    }

    // ----- reading ---------------------------------------------------------

    /// Lines known so far (exact once ready).
    pub fn line_count(&self) -> usize {
        match &self.table {
            Some(t) => t.line_count(),
            None => self.lines.line_count(),
        }
    }

    /// Byte range of line `i`, excluding its `'\n'` (a `'\r'` stays).
    pub fn line_range(&self, i: usize) -> Option<Range<usize>> {
        match &self.table {
            Some(t) => t.line_range(i),
            None => self.lines.line_range(i),
        }
    }

    /// Byte range of line `i` without its line terminator (`\n` or `\r\n`).
    pub fn line_content(&self, i: usize) -> Option<Range<usize>> {
        let r = self.line_range(i)?;
        let cr = r.end > r.start && self.byte_at(r.end - 1) == Some(b'\r');
        Some(r.start..r.end - usize::from(cr))
    }

    pub fn line_of_offset(&self, pos: usize) -> usize {
        match &self.table {
            Some(t) => t.line_of_offset(pos),
            None => self.lines.line_of_offset(pos),
        }
    }

    pub fn slice(&self, range: Range<usize>) -> Vec<u8> {
        match &self.table {
            Some(t) => t.slice(range),
            None => self.source.as_bytes()[range].to_vec(),
        }
    }

    pub fn byte_at(&self, pos: usize) -> Option<u8> {
        (pos < self.len()).then(|| self.slice(pos..pos + 1)[0])
    }

    /// Content bytes of line `i`, at most `max_bytes` long. The cap keeps a
    /// single multi-GB line from freezing the UI.
    pub fn line_bytes(&self, i: usize, max_bytes: usize) -> Option<Vec<u8>> {
        let r = self.line_content(i)?;
        Some(self.slice(r.start..r.end.min(r.start + max_bytes)))
    }

    // ----- editing ---------------------------------------------------------

    /// Replaces `range` with `text`. Returns the offset after the inserted
    /// text, or `None` if the document is not editable.
    pub fn replace(&mut self, range: Range<usize>, text: &[u8]) -> Option<usize> {
        if !self.is_editable() {
            return None;
        }
        let table = self.table.as_mut()?;
        let removed = table.remove(range.clone());
        let inserted = if text.is_empty() {
            Fragment::default()
        } else {
            table.insert(range.start, text)
        };
        // Runs of single-character typing or deleting undo as one step.
        let small = text.len() <= 4 && range.len() <= 4;
        let mergeable = small && (text.is_empty() || range.is_empty()) && !text.contains(&b'\n');
        self.history.record(
            Edit {
                pos: range.start,
                removed,
                inserted,
            },
            mergeable,
        );
        Some(range.start + text.len())
    }

    /// Undoes the last edit; returns the range of the restored text.
    pub fn undo(&mut self) -> Option<Range<usize>> {
        let table = self.table.as_mut()?;
        let e = self.history.pop_undo()?;
        table.remove(e.pos..e.pos + e.inserted.len());
        table.insert_fragment(e.pos, &e.removed);
        Some(e.pos..e.pos + e.removed.len())
    }

    /// Redoes the last undone edit; returns the range of the re-applied text.
    pub fn redo(&mut self) -> Option<Range<usize>> {
        let table = self.table.as_mut()?;
        let e = self.history.pop_redo()?;
        table.remove(e.pos..e.pos + e.removed.len());
        table.insert_fragment(e.pos, &e.inserted);
        Some(e.pos..e.pos + e.inserted.len())
    }

    /// Ends the current typing run (call on cursor jumps, focus changes...).
    pub fn break_undo_group(&mut self) {
        self.history.break_group();
    }

    // ----- saving ----------------------------------------------------------

    pub fn save(&mut self) -> Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "document has no path",
            ))
        })?;
        self.save_as(&path)
    }

    /// Writes to a temp file next to the target, then renames it over the
    /// target. The old file's inode stays alive for our memory map, so the
    /// document keeps working without reloading.
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        let err = |source| Error::Save {
            path: path.to_owned(),
            source,
        };
        // Follow symlinks so we replace the file, not the link.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let dir = target
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let tmp = tempfile::Builder::new()
            .prefix(".dnp-save-")
            .tempfile_in(dir)
            .map_err(err)?;
        {
            let mut w = BufWriter::with_capacity(1 << 20, tmp.as_file());
            match &self.table {
                Some(t) => t.write_to(&mut w),
                None => w.write_all(self.source.as_bytes()),
            }
            .and_then(|()| w.flush())
            .map_err(err)?;
        }
        tmp.as_file().sync_all().map_err(err)?;
        if let Ok(meta) = fs::metadata(&target) {
            fs::set_permissions(tmp.path(), meta.permissions()).map_err(err)?;
        }
        tmp.persist(&target).map_err(|e| err(e.error))?;
        self.path = Some(path.to_owned());
        self.history.mark_saved();
        Ok(())
    }

    // ----- cursor motion helpers --------------------------------------------

    /// Previous character boundary; `\r\n` counts as one character.
    pub fn prev_char(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        let w = self.slice(pos.saturating_sub(4)..pos);
        if w.ends_with(b"\r\n") {
            return pos - 2;
        }
        pos - text::char_len_before(&w)
    }

    /// Next character boundary; `\r\n` counts as one character.
    pub fn next_char(&self, pos: usize) -> usize {
        let len = self.len();
        if pos >= len {
            return len;
        }
        let w = self.slice(pos..(pos + 4).min(len));
        if w.starts_with(b"\r\n") {
            return pos + 2;
        }
        pos + text::char_len_at(&w)
    }

    /// Start of the previous word (Ctrl+Left).
    pub fn word_left(&self, pos: usize) -> usize {
        let line = self.line_content(self.line_of_offset(pos)).unwrap_or(0..0);
        if pos <= line.start {
            return self.prev_char(pos);
        }
        let from = line.start.max(pos.saturating_sub(WORD_SCAN));
        let bytes = self.slice(from..pos);
        let chars: Vec<_> = text::decode(&bytes).collect();
        let mut i = chars.len();
        while i > 0 && text::class_of(chars[i - 1].1) == CharClass::Space {
            i -= 1;
        }
        if let Some(&(_, c)) = i.checked_sub(1).map(|j| &chars[j]) {
            let class = text::class_of(c);
            while i > 0 && text::class_of(chars[i - 1].1) == class {
                i -= 1;
            }
        }
        chars.get(i).map_or(pos, |&(o, _)| from + o)
    }

    /// Start of the next word (Ctrl+Right).
    pub fn word_right(&self, pos: usize) -> usize {
        let line = self.line_content(self.line_of_offset(pos)).unwrap_or(0..0);
        if pos >= line.end {
            return self.next_char(pos);
        }
        let to = line.end.min(pos + WORD_SCAN);
        let bytes = self.slice(pos..to);
        let mut chars = text::decode(&bytes).peekable();
        if let Some(&(_, c)) = chars.peek() {
            let class = text::class_of(c);
            if class != CharClass::Space {
                while chars
                    .next_if(|&(_, c)| text::class_of(c) == class)
                    .is_some()
                {}
            }
        }
        while chars
            .next_if(|&(_, c)| text::class_of(c) == CharClass::Space)
            .is_some()
        {}
        chars.peek().map_or(to, |&(o, _)| pos + o)
    }

    /// The word (or run of spaces/punctuation) around `pos` (double-click).
    pub fn word_at(&self, pos: usize) -> Range<usize> {
        let line = self.line_content(self.line_of_offset(pos)).unwrap_or(0..0);
        let from = line.start.max(pos.saturating_sub(WORD_SCAN));
        let to = line.end.min(pos + WORD_SCAN);
        let bytes = self.slice(from..to);
        let chars: Vec<_> = text::decode(&bytes).collect();
        let Some(hit) = chars.iter().rposition(|&(o, _)| from + o <= pos) else {
            return pos..pos;
        };
        // At the end of a word, prefer the word to the left.
        let hit = if from + chars[hit].0 == pos
            && hit > 0
            && text::class_of(chars[hit].1) != CharClass::Word
            && text::class_of(chars[hit - 1].1) == CharClass::Word
        {
            hit - 1
        } else {
            hit
        };
        let class = text::class_of(chars[hit].1);
        let mut a = hit;
        while a > 0 && text::class_of(chars[a - 1].1) == class {
            a -= 1;
        }
        let mut b = hit + 1;
        while b < chars.len() && text::class_of(chars[b].1) == class {
            b += 1;
        }
        let end = chars.get(b).map_or(to, |&(o, _)| from + o);
        from + chars[a].0..end
    }

    /// First non-blank character of line `i` (smart Home).
    pub fn first_non_blank(&self, i: usize) -> usize {
        let Some(r) = self.line_content(i) else {
            return 0;
        };
        let bytes = self.slice(r.start..r.end.min(r.start + WORD_SCAN));
        let n = bytes
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        r.start + n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(mut doc: Document) -> Document {
        while !doc.is_ready() {
            std::thread::yield_now();
            doc.poll();
        }
        doc
    }

    fn doc_from(s: &str) -> Document {
        wait(Document::from_source(
            None,
            Source::from_bytes(s.as_bytes().to_vec()),
            || {},
        ))
    }

    fn text_of(doc: &Document) -> String {
        String::from_utf8(doc.slice(0..doc.len())).unwrap()
    }

    #[test]
    fn open_file_and_read_lines() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"first\r\nsecond\r\nthird").unwrap();
        let doc = wait(Document::open(f.path()).unwrap());
        assert_eq!(doc.line_ending, LineEnding::CrLf);
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line_bytes(1, 1024).unwrap(), b"second");
        assert_eq!(doc.line_bytes(2, 3).unwrap(), b"thi");
        assert_eq!(doc.prev_char(7), 5);
        assert_eq!(doc.next_char(5), 7);
    }

    #[test]
    fn open_empty_file() {
        let f = tempfile::NamedTempFile::new().unwrap();
        let doc = wait(Document::open(f.path()).unwrap());
        assert!(doc.is_empty());
        assert!(doc.is_editable());
    }

    #[test]
    fn typing_undoes_as_one_step() {
        let mut doc = doc_from("ab");
        let mut pos = 1;
        for c in ["x", "y", "z"] {
            pos = doc.replace(pos..pos, c.as_bytes()).unwrap();
        }
        assert_eq!(text_of(&doc), "axyzb");
        assert!(doc.is_modified());
        assert_eq!(doc.undo(), Some(1..1));
        assert_eq!(text_of(&doc), "ab");
        assert!(!doc.is_modified());
        assert_eq!(doc.redo(), Some(1..4));
        assert_eq!(text_of(&doc), "axyzb");
    }

    #[test]
    fn backspace_run_and_newline_break_groups() {
        let mut doc = doc_from("hello");
        doc.replace(4..5, b"");
        doc.replace(3..4, b"");
        doc.replace(3..3, b"\n");
        assert_eq!(text_of(&doc), "hel\n");
        doc.undo();
        assert_eq!(text_of(&doc), "hel");
        doc.undo();
        assert_eq!(text_of(&doc), "hello");
        assert!(doc.undo().is_none());
    }

    #[test]
    fn save_point_survives_undo_redo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "one").unwrap();
        let mut doc = wait(Document::open(&path).unwrap());
        doc.replace(3..3, b" two");
        doc.save().unwrap();
        assert!(!doc.is_modified());
        assert_eq!(fs::read_to_string(&path).unwrap(), "one two");
        doc.undo();
        assert!(doc.is_modified());
        doc.redo();
        assert!(!doc.is_modified());
        // Still readable after the file was replaced on disk.
        assert_eq!(text_of(&doc), "one two");
    }

    #[test]
    fn word_motion() {
        let doc = doc_from("foo  bar.baz\nnext");
        assert_eq!(doc.word_right(0), 5);
        assert_eq!(doc.word_right(5), 8);
        assert_eq!(doc.word_right(8), 9);
        assert_eq!(doc.word_right(12), 13);
        assert_eq!(doc.word_left(12), 9);
        assert_eq!(doc.word_left(5), 0);
        assert_eq!(doc.word_left(13), 12);
        assert_eq!(doc.word_at(6), 5..8);
        assert_eq!(doc.word_at(8), 5..8);
        assert_eq!(doc.first_non_blank(0), 0);
    }

    #[test]
    fn non_utf8_is_read_only() {
        let mut doc = wait(Document::from_source(
            None,
            Source::from_bytes(b"\xFF\xFEh\0".to_vec()),
            || {},
        ));
        assert!(!doc.is_editable());
        assert!(doc.replace(0..0, b"x").is_none());
    }
}
