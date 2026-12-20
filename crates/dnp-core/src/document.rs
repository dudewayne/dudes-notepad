//! A document: the file it came from, its text, edit history and what we
//! know about it.
//!
//! Lifecycle: a document opens instantly and is viewable while its newlines
//! are indexed in the background. Once indexing completes ([`Document::poll`])
//! the piece table is built and the document becomes editable.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use crate::encoding::{EncodingWriter, LineEnding, TextEncoding};
use crate::error::{Error, Result};
use crate::history::{Edit, History, StateId};
use crate::line_index::LineIndexer;
use crate::piece_table::{Fragment, PieceTable, Snapshot};
use crate::search::ReplacePlan;
use crate::source::Source;
use crate::text::{self, CharClass};

/// How far word motions look along a line, so a giant line stays cheap.
const WORD_SCAN: usize = 64 * 1024;

/// Result of a background save, from [`Document::poll`].
pub enum SaveOutcome {
    Saved(PathBuf),
    Failed(Error),
}

struct SaveJob {
    path: PathBuf,
    /// The text state being written.
    state: StateId,
    encoding: TextEncoding,
    total: usize,
    written: Arc<AtomicUsize>,
    rx: mpsc::Receiver<io::Result<()>>,
}

/// Whether saving to `path` must overwrite the file itself rather than
/// replace it with a new one: when its folder does not let us create
/// files, when it has other hard links, or when someone else owns it.
/// Replacing would fail, split the links, or make the file ours.
fn must_write_in_place(path: &Path) -> bool {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let Ok(meta) = fs::metadata(&target) else {
        return false; // a new file
    };
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir_writable = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())
        // SAFETY: a valid C string; access only reads it.
        .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0);
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    !dir_writable || meta.nlink() > 1 || meta.uid() != me
}

/// Overwrites `path` itself, keeping its owner, links and attributes. Not
/// atomic: `snapshot` must not read from this file.
fn write_in_place(
    snapshot: &Snapshot,
    encoding: TextEncoding,
    path: &Path,
    progress: impl FnMut(usize),
) -> io::Result<()> {
    use std::io::Seek;
    let file = fs::OpenOptions::new().write(true).open(path)?;
    {
        let w = BufWriter::with_capacity(1 << 20, &file);
        let mut w = EncodingWriter::new(w, encoding)?;
        snapshot.write_to(&mut w, progress)?;
        w.finish()?.flush()?;
    }
    let end = (&file).stream_position()?;
    file.set_len(end)?;
    file.sync_all()
}

/// Writes to a temp file next to `path`, then renames it over `path`. The
/// old file's inode stays alive for our memory map, so the document keeps
/// working without reloading. Follows symlinks and keeps permissions.
fn write_file(
    snapshot: &Snapshot,
    encoding: TextEncoding,
    path: &Path,
    progress: impl FnMut(usize),
) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // A new file gets the usual rw-rw-rw- less the umask (often 644), as
    // any program creating a file would; temp files default to 600.
    let tmp = tempfile::Builder::new()
        .prefix(".dnp-save-")
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(dir)?;
    {
        let w = BufWriter::with_capacity(1 << 20, tmp.as_file());
        let mut w = EncodingWriter::new(w, encoding)?;
        snapshot.write_to(&mut w, progress)?;
        w.finish()?.flush()?;
    }
    tmp.as_file().sync_all()?;
    if let Ok(meta) = fs::metadata(&target) {
        fs::set_permissions(tmp.path(), meta.permissions())?;
    }
    tmp.persist(&target).map_err(|e| e.error)?;
    Ok(())
}

/// One change to the text, with `(row, byte column)` positions, for
/// consumers that update incrementally (the syntax highlighter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextChange {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub start_pos: (usize, usize),
    pub old_end_pos: (usize, usize),
    pub new_end_pos: (usize, usize),
}

/// Applies `f` to the table and logs it as a change of `start..start+old_len`;
/// bookmarks and folded lines move with their lines.
fn tracked(
    table: &mut PieceTable,
    log: &mut Option<Vec<TextChange>>,
    marks: [&mut BTreeSet<usize>; 2],
    start: usize,
    old_len: usize,
    f: impl FnOnce(&mut PieceTable),
) {
    if log.is_none() && marks.iter().all(|m| m.is_empty()) {
        return f(table);
    }
    let pos = |t: &PieceTable, at: usize| {
        let line = t.line_of_offset(at);
        (line, at - t.line_range(line).map_or(0, |r| r.start))
    };
    let (start_pos, old_end_pos) = (pos(table, start), pos(table, start + old_len));
    let len_before = table.len();
    f(table);
    let new_end = start + old_len + table.len() - len_before;
    let new_end_pos = pos(table, new_end);
    for m in marks {
        if !m.is_empty() {
            *m = move_marks(m, start_pos, old_end_pos.0, new_end_pos.0);
        }
    }
    let Some(log) = log else { return };
    log.push(TextChange {
        start,
        old_end: start + old_len,
        new_end,
        start_pos,
        old_end_pos,
        new_end_pos,
    });
}

/// Bookmarked lines after lines `start..=old_end` became `start..=new_end`.
/// Lines after the change shift; removed lines leave their bookmark on the
/// last line that remains; text inserted at the very start of a line
/// pushes that line's bookmark down with it.
fn move_marks(
    marks: &BTreeSet<usize>,
    (start, start_col): (usize, usize),
    old_end: usize,
    new_end: usize,
) -> BTreeSet<usize> {
    let shift = |l: usize| (l + new_end).saturating_sub(old_end);
    marks
        .iter()
        .map(|&l| {
            if l == start && start_col == 0 && old_end == start && new_end > start {
                shift(l)
            } else if l <= start {
                l
            } else if l > old_end {
                shift(l)
            } else {
                l.min(new_end)
            }
        })
        .collect()
}

/// What the file on disk looked like when last read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskStamp {
    len: u64,
    mtime: std::time::SystemTime,
    inode: u64,
}

impl DiskStamp {
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path).ok()?;
        Some(Self {
            len: m.len(),
            mtime: m.modified().ok()?,
            inode: m.ino(),
        })
    }
}

/// How the file on disk compares to what the document last read or wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskState {
    Same,
    /// Written by another program since.
    Changed,
    /// Deleted or renamed away.
    Missing,
}

pub struct Document {
    path: Option<PathBuf>,
    disk: Option<DiskStamp>,
    source: Source,
    lines: LineIndexer,
    /// Built once indexing is done; `None` means read-only, still indexing.
    table: Option<PieceTable>,
    history: History,
    save_job: Option<SaveJob>,
    /// Changes since the last [`Document::take_changes`], while tracked.
    changes: Option<Vec<TextChange>>,
    /// What the next save writes. The text itself is always UTF-8.
    pub encoding: TextEncoding,
    /// The encoding of the file as last read or written.
    file_encoding: TextEncoding,
    /// Some bytes were not valid in the file's encoding and became U+FFFD.
    lossy: bool,
    pub line_ending: LineEnding,
    /// Bookmarked lines (0-based).
    marks: BTreeSet<usize>,
    /// Header lines of folded blocks (0-based).
    folded: BTreeSet<usize>,
    fold_rev: u64,
    /// Name shown while the document has no file ("new 1").
    untitled: String,
    /// Shown only, never edited (dnp's own README, for one).
    read_only: bool,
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
        Self::open_as(path, None, on_indexed)
    }

    /// Opens `path` read as `encoding`, or a detected one if `None`.
    pub fn open_as(
        path: impl AsRef<Path>,
        encoding: Option<TextEncoding>,
        on_indexed: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let path = path.as_ref();
        let source = Source::open(path)?;
        Ok(Self::build(
            Some(path.to_owned()),
            source,
            encoding,
            on_indexed,
        ))
    }

    pub fn from_source(
        path: Option<PathBuf>,
        source: Source,
        on_indexed: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self::build(path, source, None, on_indexed)
    }

    /// UTF-8 files are used as they are (mapped, minus a BOM); others are
    /// decoded into memory.
    fn build(
        path: Option<PathBuf>,
        raw: Source,
        encoding: Option<TextEncoding>,
        on_indexed: impl FnOnce() + Send + 'static,
    ) -> Self {
        let bytes = raw.as_bytes();
        let picked = encoding.map_or_else(|| TextEncoding::detect(bytes).encoding, |e| e.encoding);
        let with_bom = TextEncoding {
            encoding: picked,
            has_bom: crate::encoding::bom_capable(picked),
        };
        let has_bom = with_bom.has_bom && bytes.starts_with(with_bom.bom());
        let encoding = TextEncoding {
            encoding: picked,
            has_bom,
        };
        let bom_len = if has_bom { encoding.bom().len() } else { 0 };
        let (source, lossy) = if encoding.is_utf8() {
            (raw.skip(bom_len), false)
        } else {
            let (text, lossy) = encoding.decode(&bytes[bom_len..]);
            (Source::from_bytes(text), lossy)
        };
        Self {
            disk: path.as_deref().and_then(DiskStamp::of),
            path,
            encoding,
            file_encoding: encoding,
            lossy,
            line_ending: LineEnding::detect(source.as_bytes()),
            lines: LineIndexer::spawn_with_notify(source.clone(), on_indexed),
            source,
            table: None,
            history: History::new(),
            marks: BTreeSet::new(),
            folded: BTreeSet::new(),
            fold_rev: 0,
            untitled: "new".to_owned(),
            read_only: false,
            save_job: None,
            changes: None,
        }
    }

    /// Picks up background work: builds the piece table once indexing
    /// finished, and reports a finished save. Cheap; call every frame.
    pub fn poll(&mut self) -> Option<SaveOutcome> {
        if self.table.is_none()
            && let Some(nl) = self.lines.complete()
        {
            self.table = Some(PieceTable::new(self.source.clone(), nl.clone()));
        }
        let result = match self.save_job.as_ref()?.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::other("save thread died")),
        };
        let job = self.save_job.take()?;
        Some(self.finish_save(job, result))
    }

    /// Fully indexed: line numbers and counts are exact.
    pub fn is_ready(&self) -> bool {
        self.table.is_some()
    }

    /// Editing needs the full index, and a document not made read-only.
    pub fn is_editable(&self) -> bool {
        self.is_ready() && !self.read_only
    }

    /// Makes the document read-only (or editable again).
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The encoding of the file as last read or written.
    pub fn file_encoding(&self) -> TextEncoding {
        self.file_encoding
    }

    /// Whether some bytes were invalid in the file's encoding and show as
    /// U+FFFD (saving writes that character, or fails if it cannot).
    pub fn decoded_lossy(&self) -> bool {
        self.lossy
    }

    /// Fraction of the file indexed so far.
    pub fn index_progress(&self) -> f32 {
        self.lines.progress()
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Compares the file on disk with what was last read or written (one
    /// `stat`). Always `Same` for unsaved documents and while saving.
    pub fn disk_state(&self) -> DiskState {
        let Some(path) = &self.path else {
            return DiskState::Same;
        };
        if self.is_saving() {
            return DiskState::Same;
        }
        match (DiskStamp::of(path), self.disk) {
            (None, None) => DiskState::Same, // missing, and accepted as such
            (None, Some(_)) => DiskState::Missing,
            (now, known) if now != known => DiskState::Changed,
            _ => DiskState::Same,
        }
    }

    /// Whether another program cut the file short while it was open, so
    /// part of the text now reads as NUL characters.
    pub fn lost_text(&self) -> bool {
        self.source.was_truncated()
    }

    /// Takes the file on disk as it is now as the known state (the user
    /// chose to keep this version), so it is not reported again.
    pub fn accept_disk_state(&mut self) {
        self.disk = self.path.as_deref().and_then(DiskStamp::of);
    }

    /// File name for tabs and the title bar.
    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.untitled.clone())
    }

    /// Sets the name shown while the document has no file.
    pub fn set_untitled_name(&mut self, name: impl Into<String>) {
        self.untitled = name.into();
    }

    pub fn len(&self) -> usize {
        self.table
            .as_ref()
            .map_or(self.source.len(), PieceTable::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Unsaved edits, or a different encoding chosen for the next save.
    /// Marks the text as existing nowhere on disk (read from standard
    /// input): it counts as modified, so it is kept or asked about on exit,
    /// until it is saved.
    pub fn mark_unsaved(&mut self) {
        self.history.mark_unsaved();
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified() || self.encoding != self.file_encoding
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
        let mut removed = Fragment::default();
        let mut inserted = Fragment::default();
        tracked(
            table,
            &mut self.changes,
            [&mut self.marks, &mut self.folded],
            range.start,
            range.len(),
            |t| {
                removed = t.remove(range.clone());
                if !text.is_empty() {
                    inserted = t.insert(range.start, text);
                }
            },
        );
        // Runs of single-character typing or deleting undo as one step.
        let small = text.len() <= 4 && range.len() <= 4;
        let mergeable = small && (text.is_empty() || range.is_empty()) && !text.contains(&b'\n');
        self.history
            .record(Edit::new(range.start, removed, inserted), mergeable);
        Some(range.start + text.len())
    }

    /// Starts or stops logging [`TextChange`]s (off by default).
    pub fn track_changes(&mut self, on: bool) {
        if on != self.changes.is_some() {
            self.changes = on.then(Vec::new);
        }
    }

    /// Changes since the last call, oldest first.
    pub fn take_changes(&mut self) -> Vec<TextChange> {
        self.changes
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The current text state; compare later to see if anything changed.
    pub fn state(&self) -> StateId {
        self.history.state()
    }

    /// A frozen copy of the text for background work (search, save).
    pub fn snapshot(&self) -> Snapshot {
        match &self.table {
            Some(t) => t.snapshot(),
            None => Snapshot::of_source(self.source.clone()),
        }
    }

    /// Applies a Replace All plan computed for text state `state`, as one
    /// undo step. Returns the number of replacements, or `None` if the
    /// document is not editable or changed since the plan was made.
    pub fn replace_ranges(&mut self, state: StateId, plan: &ReplacePlan) -> Option<usize> {
        if !self.is_editable() || self.state() != state {
            return None;
        }
        if plan.edits.is_empty() {
            return Some(0);
        }
        let table = self.table.as_mut()?;
        let start = plan.edits[0].0.start;
        let old_len = plan.edits[plan.edits.len() - 1].0.end - start;
        let mut frags = None;
        tracked(
            table,
            &mut self.changes,
            [&mut self.marks, &mut self.folded],
            start,
            old_len,
            |t| {
                frags = Some(t.replace_ranges(&plan.edits, &plan.repl));
            },
        );
        let (old, new) = frags.expect("set by the closure");
        self.history.record(Edit::new(0, old, new), false);
        Some(plan.edits.len())
    }

    /// Whether Undo would change anything.
    pub fn can_undo(&self) -> bool {
        self.is_editable() && self.history.can_undo()
    }

    /// Whether Redo would change anything.
    pub fn can_redo(&self) -> bool {
        self.is_editable() && self.history.can_redo()
    }

    /// Undoes the last edit; returns the range of the restored text.
    pub fn undo(&mut self) -> Option<Range<usize>> {
        let table = self.table.as_mut()?;
        let e = self.history.pop_undo()?;
        tracked(
            table,
            &mut self.changes,
            [&mut self.marks, &mut self.folded],
            e.pos,
            e.inserted.len(),
            |t| {
                t.remove(e.pos..e.pos + e.inserted.len());
                t.insert_fragment(e.pos, &e.removed);
            },
        );
        Some(e.pos..e.pos + e.removed.len())
    }

    /// Redoes the last undone edit; returns the range of the re-applied text.
    pub fn redo(&mut self) -> Option<Range<usize>> {
        let table = self.table.as_mut()?;
        let e = self.history.pop_redo()?;
        tracked(
            table,
            &mut self.changes,
            [&mut self.marks, &mut self.folded],
            e.pos,
            e.removed.len(),
            |t| {
                t.remove(e.pos..e.pos + e.removed.len());
                t.insert_fragment(e.pos, &e.inserted);
            },
        );
        Some(e.pos..e.pos + e.inserted.len())
    }

    // ----- bookmarks ---------------------------------------------------------

    /// Bookmarked lines, in order (0-based).
    pub fn bookmarks(&self) -> &BTreeSet<usize> {
        &self.marks
    }

    pub fn is_bookmarked(&self, line: usize) -> bool {
        self.marks.contains(&line)
    }

    pub fn toggle_bookmark(&mut self, line: usize) {
        if !self.marks.remove(&line) {
            self.marks.insert(line);
        }
    }

    pub fn set_bookmarks(&mut self, lines: impl IntoIterator<Item = usize>) {
        self.marks = lines.into_iter().collect();
    }

    pub fn clear_bookmarks(&mut self) {
        self.marks.clear();
    }

    /// The next bookmark after `line` (or before it, if `!forward`),
    /// wrapping around the document.
    pub fn next_bookmark(&self, line: usize, forward: bool) -> Option<usize> {
        if forward {
            let after = self.marks.range(line + 1..).next();
            after.or_else(|| self.marks.iter().next()).copied()
        } else {
            let before = self.marks.range(..line).next_back();
            before.or_else(|| self.marks.iter().next_back()).copied()
        }
    }

    // ----- folds -------------------------------------------------------------

    /// Header lines of folded blocks (0-based); they move with their lines.
    pub fn folded(&self) -> &BTreeSet<usize> {
        &self.folded
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.folded.contains(&line)
    }

    pub fn set_folded(&mut self, line: usize, folded: bool) {
        let changed = if folded {
            self.folded.insert(line)
        } else {
            self.folded.remove(&line)
        };
        self.fold_rev += u64::from(changed);
    }

    pub fn set_all_folded(&mut self, lines: impl IntoIterator<Item = usize>) {
        self.folded = lines.into_iter().collect();
        self.fold_rev += 1;
    }

    /// Changes whenever folds are set or cleared (edits that move them
    /// change [`state`](Self::state) instead).
    pub fn fold_rev(&self) -> u64 {
        self.fold_rev
    }

    /// Ends the current typing run (call on cursor jumps, focus changes...).
    pub fn break_undo_group(&mut self) {
        self.history.break_group();
    }

    // ----- saving ----------------------------------------------------------

    /// Saves to the document's own path, blocking until done.
    pub fn save(&mut self) -> Result<()> {
        let path = self.path.clone().ok_or_else(|| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "document has no path",
            ))
        })?;
        self.save_as(&path)
    }

    /// Saves to `path`, blocking until done.
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        self.start_save(path.to_owned(), || {})?;
        let job = self.save_job.take().expect("save just started");
        let result = job
            .rx
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("save thread died")));
        match self.finish_save(job, result) {
            SaveOutcome::Saved(_) => Ok(()),
            SaveOutcome::Failed(e) => Err(e),
        }
    }

    /// Starts writing the current text to `path` on a background thread.
    /// Editing may continue meanwhile; [`poll`](Self::poll) reports the
    /// outcome. `on_done` runs on the worker when it finishes.
    pub fn start_save(
        &mut self,
        path: PathBuf,
        on_done: impl FnOnce() + Send + 'static,
    ) -> Result<()> {
        if self.save_job.is_some() {
            return Err(Error::Save {
                path,
                source: io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    "a save is already in progress",
                ),
            });
        }
        let in_place = must_write_in_place(&path);
        if in_place {
            self.detach_from(&path);
        }
        let snapshot = self.snapshot();
        // Typing after this point must not merge into the saved state.
        self.history.break_group();
        let (tx, rx) = mpsc::channel();
        let written = Arc::new(AtomicUsize::new(0));
        let progress = Arc::clone(&written);
        let target = path.clone();
        let encoding = self.encoding;
        std::thread::Builder::new()
            .name("dnp-save".into())
            .spawn(move || {
                let progress = |n| progress.store(n, Ordering::Relaxed);
                let result = if in_place {
                    write_in_place(&snapshot, encoding, &target, progress)
                } else {
                    write_file(&snapshot, encoding, &target, progress)
                };
                let _ = tx.send(result);
                on_done();
            })
            .map_err(Error::Io)?;
        self.save_job = Some(SaveJob {
            path,
            state: self.history.state(),
            encoding,
            total: self.len(),
            written,
            rx,
        });
        Ok(())
    }

    /// Stops reading the original text from `path`'s mapping (it is about
    /// to be overwritten): keeps a copy in memory instead.
    fn detach_from(&mut self, path: &Path) {
        let same = |a: &Path| {
            fs::canonicalize(a)
                .ok()
                .is_some_and(|a| fs::canonicalize(path).ok() == Some(a))
        };
        if !self.source.is_mapped() || !self.path.as_deref().is_some_and(same) {
            return;
        }
        let copy = Source::from_bytes(self.source.as_bytes());
        if let Some(t) = &mut self.table {
            t.set_original(copy.clone());
        }
        self.source = copy;
    }

    pub fn is_saving(&self) -> bool {
        self.save_job.is_some()
    }

    /// Fraction of the running save written so far.
    pub fn save_progress(&self) -> Option<f32> {
        let job = self.save_job.as_ref()?;
        Some(if job.total == 0 {
            1.0
        } else {
            job.written.load(Ordering::Relaxed) as f32 / job.total as f32
        })
    }

    fn finish_save(&mut self, job: SaveJob, result: io::Result<()>) -> SaveOutcome {
        match result {
            Ok(()) => {
                self.disk = DiskStamp::of(&job.path);
                self.path = Some(job.path.clone());
                // A saved copy of a read-only text is the user's file.
                self.read_only = false;
                self.history.mark_saved(job.state);
                self.file_encoding = job.encoding;
                self.lossy = false;
                SaveOutcome::Saved(job.path)
            }
            Err(source) => SaveOutcome::Failed(Error::Save {
                path: job.path,
                source,
            }),
        }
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

    /// The selected text if `sel` is exactly one whole word (letters,
    /// digits, `_`), for highlighting its other occurrences.
    pub fn selected_word(&self, sel: Range<usize>) -> Option<Vec<u8>> {
        if sel.is_empty() || sel.len() > 256 || self.word_at(sel.start) != sel {
            return None;
        }
        let bytes = self.slice(sel);
        let whole = text::decode(&bytes).all(|(_, c)| text::class_of(c) == CharClass::Word);
        whole.then_some(bytes)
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
    fn selected_word_and_its_occurrences() {
        let doc = doc_from("let foo_1 = Foo_1 + foo_10; über\nfoo_1.x\n");
        let w = |r: Range<usize>| doc.selected_word(r).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(w(4..9).as_deref(), Some("foo_1"));
        assert_eq!(w(28..33).as_deref(), Some("über"));
        // Part of a word, several words, punctuation, spaces: nothing.
        assert_eq!(w(4..7), None);
        assert_eq!(w(0..9), None);
        assert_eq!(w(10..11), None);
        assert_eq!(w(3..4), None);
        assert_eq!(w(4..4), None);

        let re = crate::search::word_regex(b"foo_1").unwrap();
        let text = doc.slice(0..doc.len());
        let hits: Vec<_> = re.find_iter(&text).map(|m| m.start()).collect();
        // Case is ignored; "foo_10" is another word.
        assert_eq!(hits, [4, 12, 34]);
        let re = crate::search::word_regex("über".as_bytes()).unwrap();
        assert_eq!(re.find_iter(&text).count(), 1);
    }

    #[test]
    fn text_marked_unsaved_counts_as_modified_until_saved() {
        let mut doc = doc_from("piped text");
        assert!(!doc.is_modified());
        doc.mark_unsaved();
        assert!(doc.is_modified());
        // An edit and its undo do not make it look saved either.
        doc.replace(0..0, b"x");
        doc.undo();
        assert!(doc.is_modified());
        let path = std::env::temp_dir().join(format!("dnp-unsaved-{}.txt", std::process::id()));
        doc.save_as(&path).unwrap();
        while doc.is_saving() {
            doc.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!doc.is_modified());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn saving_keeps_or_gives_normal_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let umask = {
            let probe = dir.path().join("probe");
            fs::File::create(&probe).unwrap();
            0o666 & !fs::metadata(&probe).unwrap().permissions().mode() & 0o777
        };
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // A new file: like any newly created file, not owner-only.
        let new = dir.path().join("new.txt");
        let mut doc = doc_from("text");
        doc.save_as(&new).unwrap();
        assert_eq!(mode(&new), 0o666 & !umask);
        // An existing file keeps its own permissions.
        let old = dir.path().join("old.txt");
        fs::write(&old, "x").unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o640)).unwrap();
        doc.save_as(&old).unwrap();
        assert_eq!(mode(&old), 0o640);
    }

    #[test]
    fn folds_move_with_their_lines() {
        let mut doc = doc_from("a\nb\nc\nd\n");
        doc.set_folded(2, true);
        let rev = doc.fold_rev();
        doc.replace(0..0, b"x\ny\n");
        assert!(doc.is_folded(4) && !doc.is_folded(2));
        // Moving with edits changes the text state, not the fold revision.
        assert_eq!(doc.fold_rev(), rev);
        doc.set_folded(4, false);
        assert!(doc.folded().is_empty() && doc.fold_rev() > rev);
    }

    #[test]
    fn undo_and_redo_availability() {
        let mut doc = doc_from("abc");
        assert!(!doc.can_undo() && !doc.can_redo());
        doc.replace(0..0, b"x");
        assert!(doc.can_undo() && !doc.can_redo());
        doc.undo();
        assert!(!doc.can_undo() && doc.can_redo());
        doc.redo();
        assert!(doc.can_undo() && !doc.can_redo());
    }

    #[test]
    fn bookmarks_follow_their_lines() {
        // Lines: 0 "a", 1 "b", 2 "c", 3 "d", 4 "e".
        let mut doc = doc_from("a\nb\nc\nd\ne\n");
        doc.set_bookmarks([1, 3]);
        let line_start = |d: &Document, l| d.line_range(l).unwrap().start;

        // Two lines inserted above: both bookmarks move down.
        doc.replace(0..0, b"x\ny\n");
        assert_eq!(doc.bookmarks().iter().copied().collect::<Vec<_>>(), [3, 5]);
        doc.undo();
        assert_eq!(doc.bookmarks().iter().copied().collect::<Vec<_>>(), [1, 3]);

        // Enter at the start of a bookmarked line takes the bookmark along;
        // typing on the line or Enter in its middle does not move it.
        let at = line_start(&doc, 1);
        doc.replace(at..at, b"\n");
        assert!(doc.is_bookmarked(2) && !doc.is_bookmarked(1));
        doc.undo();
        let at = line_start(&doc, 1) + 1;
        doc.replace(at..at, b"\n");
        assert!(doc.is_bookmarked(1) && doc.is_bookmarked(4));
        doc.undo();

        // Deleting lines 2..=3 ("c", "d"): the bookmark on "d" lands on the
        // line that takes their place ("e").
        let (a, b) = (line_start(&doc, 2), line_start(&doc, 4));
        doc.replace(a..b, b"");
        assert_eq!(text_of(&doc), "a\nb\ne\n");
        assert_eq!(doc.bookmarks().iter().copied().collect::<Vec<_>>(), [1, 2]);
        doc.undo();
        assert_eq!(text_of(&doc), "a\nb\nc\nd\ne\n");
        // The bookmark stays with "e", where it went.
        assert_eq!(doc.bookmarks().iter().copied().collect::<Vec<_>>(), [1, 4]);
        doc.set_bookmarks([1, 3]);

        // Replace All within lines (no line count change) moves nothing.
        let plan = crate::search::ReplacePlan {
            edits: vec![(0..1, 0..3), (8..9, 3..6)],
            repl: b"AAAEEE".to_vec(),
        };
        doc.replace_ranges(doc.state(), &plan).unwrap();
        assert_eq!(text_of(&doc), "AAA\nb\nc\nd\nEEE\n");
        assert_eq!(doc.bookmarks().iter().copied().collect::<Vec<_>>(), [1, 3]);

        // Next and previous wrap around.
        assert_eq!(doc.next_bookmark(1, true), Some(3));
        assert_eq!(doc.next_bookmark(3, true), Some(1));
        assert_eq!(doc.next_bookmark(1, false), Some(3));
        assert_eq!(doc.next_bookmark(2, false), Some(1));
        doc.toggle_bookmark(3);
        assert_eq!(doc.next_bookmark(1, true), Some(1));
        doc.clear_bookmarks();
        assert_eq!(doc.next_bookmark(0, true), None);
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
    fn background_save_marks_the_state_it_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.txt");
        let mut doc = doc_from("abc");
        doc.replace(3..3, b"d");
        doc.start_save(path.clone(), || {}).unwrap();
        assert!(doc.start_save(path.clone(), || {}).is_err());
        // Keep typing while the save runs.
        doc.replace(4..4, b"e");
        let outcome = loop {
            if let Some(o) = doc.poll() {
                break o;
            }
            std::thread::yield_now();
        };
        assert!(matches!(outcome, SaveOutcome::Saved(_)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "abcd");
        assert!(doc.is_modified());
        doc.undo();
        assert_eq!(text_of(&doc), "abcd");
        assert!(!doc.is_modified());
        assert_eq!(doc.path(), Some(path.as_path()));
    }

    #[test]
    fn read_only_until_saved_as_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("copy.md");
        let mut doc = doc_from("# Title");
        doc.set_read_only(true);
        assert!(!doc.is_editable());
        assert_eq!(doc.replace(0..0, b"x"), None);
        assert!(!doc.can_undo() && !doc.is_modified());
        assert_eq!(text_of(&doc), "# Title");
        // Saving a copy makes it an ordinary file.
        doc.start_save(path.clone(), || {}).unwrap();
        while doc.poll().is_none() {
            std::thread::yield_now();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "# Title");
        assert!(doc.is_editable() && !doc.is_read_only());
    }

    #[test]
    fn saving_keeps_hard_links_and_works_in_locked_folders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let link = dir.path().join("b.txt");
        fs::write(&path, "one two three\n".repeat(2000)).unwrap();
        fs::hard_link(&path, &link).unwrap();
        let mut doc = wait(Document::open(&path).unwrap());
        doc.replace(0..3, b"ONE");
        doc.save().unwrap();
        // Both names still share one file, which holds the new text.
        let want = format!("ONE two three\n{}", "one two three\n".repeat(1999));
        assert_eq!(fs::read_to_string(&link).unwrap(), want);
        // The document no longer reads the overwritten file, so its text
        // stays right while editing goes on.
        doc.replace(4..7, b"TWO");
        assert_eq!(doc.slice(0..14), b"ONE TWO three\n");
        assert_eq!(doc.slice(doc.len() - 14..doc.len()), b"one two three\n");

        // A folder that does not allow new files: the file is still saved.
        fs::remove_file(&link).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        doc.save().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .starts_with("ONE TWO three\n")
        );
        assert_eq!(fs::read_to_string(&path).unwrap().len(), doc.len());
    }

    #[test]
    fn save_failure_is_reported() {
        let mut doc = doc_from("x");
        doc.replace(0..0, b"y");
        let err = doc
            .save_as(Path::new("/nonexistent-dir/f.txt"))
            .unwrap_err();
        assert!(matches!(err, Error::Save { .. }));
        assert!(doc.is_modified());
        assert!(doc.path().is_none());
    }

    #[test]
    fn replace_all_is_one_undo_step_and_checks_state() {
        use crate::search::{Mode, Query, plan_replace_all};
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        let mut doc = doc_from("a1 b2 c3");
        let q = Query {
            text: r"\d".into(),
            mode: Mode::Regex,
            match_case: true,
            whole_word: false,
        };
        let state = doc.state();
        let plan = plan_replace_all(
            &doc.snapshot(),
            &q.compile().unwrap(),
            &q.template("#"),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_eq!(doc.replace_ranges(state, &plan), Some(3));
        assert_eq!(text_of(&doc), "a# b# c#");
        // A plan for an older state is refused.
        assert_eq!(doc.replace_ranges(state, &plan), None);
        doc.undo();
        assert_eq!(text_of(&doc), "a1 b2 c3");
        assert!(!doc.is_modified());
    }

    #[test]
    fn replace_all_line_prefix_undo_on_file() {
        use crate::search::{Mode, Query, plan_replace_all};
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        let orig = "alpha beta\ngamma beta delta\nbeta end\n";
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(orig.as_bytes()).unwrap();
        let mut doc = wait(Document::open(f.path()).unwrap());
        let q = Query {
            text: "^".into(),
            mode: Mode::Regex,
            match_case: false,
            whole_word: false,
        };
        let plan = plan_replace_all(
            &doc.snapshot(),
            &q.compile().unwrap(),
            &q.template("> "),
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .unwrap();
        assert_eq!(doc.replace_ranges(doc.state(), &plan), Some(4));
        assert_eq!(
            text_of(&doc),
            "> alpha beta\n> gamma beta delta\n> beta end\n> "
        );
        doc.undo();
        assert_eq!(text_of(&doc), orig);
    }

    #[test]
    fn changes_are_logged_with_positions() {
        let mut doc = doc_from("ab\ncd\n");
        doc.replace(4..4, b"X"); // nothing logged yet
        doc.track_changes(true);
        doc.replace(1..4, b"Q\nR\n"); // "aQ\nR\nXd\n"
        doc.undo();
        let c = doc.take_changes();
        assert_eq!(
            c[0],
            TextChange {
                start: 1,
                old_end: 4,
                new_end: 5,
                start_pos: (0, 1),
                old_end_pos: (1, 1),
                new_end_pos: (2, 0)
            }
        );
        assert_eq!((c[1].start, c[1].old_end, c[1].new_end), (1, 5, 4));
        assert_eq!((c[1].old_end_pos, c[1].new_end_pos), ((2, 0), (1, 1)));
        assert!(doc.take_changes().is_empty());
    }

    #[test]
    fn notices_changes_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.txt");
        fs::write(&path, "one").unwrap();
        let mut doc = wait(Document::open(&path).unwrap());
        assert_eq!(doc.disk_state(), DiskState::Same);
        // Our own save is not a change.
        doc.replace(3..3, b"!");
        doc.save().unwrap();
        assert_eq!(doc.disk_state(), DiskState::Same);
        // Another program replacing the file is (new inode, like most editors).
        let tmp = dir.path().join("t");
        fs::write(&tmp, "two").unwrap();
        fs::rename(&tmp, &path).unwrap();
        assert_eq!(doc.disk_state(), DiskState::Changed);
        doc.accept_disk_state();
        assert_eq!(doc.disk_state(), DiskState::Same);
        fs::remove_file(&path).unwrap();
        assert_eq!(doc.disk_state(), DiskState::Missing);
        doc.accept_disk_state();
        assert_eq!(doc.disk_state(), DiskState::Same);
        fs::write(&path, "back").unwrap();
        assert_eq!(doc.disk_state(), DiskState::Changed);
        assert_eq!(doc_from("x").disk_state(), DiskState::Same);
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

    fn roundtrip(bytes: &[u8]) -> (Document, tempfile::NamedTempFile) {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(bytes).unwrap();
        (wait(Document::open(f.path()).unwrap()), f)
    }

    #[test]
    fn utf16_is_decoded_edited_and_saved_back() {
        let (mut doc, f) = roundtrip(b"\xFF\xFEh\0\xE9\0\n\0");
        assert_eq!(doc.encoding.label(), "UTF-16LE BOM");
        assert_eq!(text_of(&doc), "hé\n");
        assert!(doc.is_editable());
        doc.replace(3..3, "ü".as_bytes()).unwrap();
        doc.save().unwrap();
        assert_eq!(fs::read(f.path()).unwrap(), b"\xFF\xFEh\0\xE9\0\xFC\0\n\0");
    }

    #[test]
    fn utf8_bom_is_kept_out_of_the_text() {
        let (mut doc, f) = roundtrip(b"\xEF\xBB\xBFabc");
        assert_eq!(text_of(&doc), "abc");
        doc.replace(0..1, b"A").unwrap();
        doc.save().unwrap();
        assert_eq!(fs::read(f.path()).unwrap(), b"\xEF\xBB\xBFAbc");
    }

    #[test]
    fn legacy_encoding_roundtrip_and_conversion() {
        let latin1 = b"Gr\xFC\xDFe aus K\xF6ln und sch\xF6ne Gr\xFC\xDFe";
        let (mut doc, f) = roundtrip(latin1);
        assert_eq!(doc.encoding.label(), "windows-1252");
        assert!(text_of(&doc).starts_with("Grüße aus Köln"));
        assert!(!doc.is_modified());
        doc.save().unwrap();
        assert_eq!(fs::read(f.path()).unwrap(), latin1);

        // A character windows-1252 lacks: the save fails and the file stays.
        let end = doc.len();
        doc.replace(end..end, " 日本".as_bytes()).unwrap();
        let err = doc.save().unwrap_err().to_string();
        assert!(err.contains("windows-1252 cannot store \"日\""), "{err}");
        assert_eq!(fs::read(f.path()).unwrap(), latin1);

        // Converting is an unsaved change until saved.
        doc.encoding = TextEncoding::by_name("UTF-8", false).unwrap();
        doc.save().unwrap();
        assert!(!doc.is_modified());
        doc.encoding = TextEncoding::by_name("UTF-16LE", true).unwrap();
        assert!(doc.is_modified());
        doc.encoding = doc.file_encoding();
        assert!(!doc.is_modified());
        let saved = fs::read_to_string(f.path()).unwrap();
        assert!(saved.ends_with("Grüße 日本"), "{saved}");
    }

    #[test]
    fn reopen_with_a_chosen_encoding() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"\xC0\xE1\xE2").unwrap();
        let cp1251 = TextEncoding::by_name("windows-1251", false);
        let doc = wait(Document::open_as(f.path(), cp1251, || {}).unwrap());
        assert_eq!(text_of(&doc), "Абв");
        assert!(!doc.decoded_lossy());
        let utf8 = Some(TextEncoding::UTF8);
        let doc = wait(Document::open_as(f.path(), utf8, || {}).unwrap());
        assert_eq!(doc.encoding.label(), "UTF-8"); // shown as invalid bytes
    }
}
