//! Piece table: the document is a list of spans into either the original
//! (memory-mapped, never modified) or an append-only buffer of added text.
//!
//! Every piece caches how many `'\n'` it contains, so line lookups never
//! touch the text: they walk the pieces and binary-search the sorted newline
//! offsets of the piece's buffer.
//!
//! Positions are byte offsets. The piece list is a plain `Vec` with a prefix
//! index (piece start offsets and newlines before each piece), so lookups
//! are binary searches; edits rebuild the index in O(pieces).

use std::ops::Range;
use std::sync::Arc;

use crate::line_index::Newlines;
use crate::source::Source;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Buf {
    Original,
    Add,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    buf: Buf,
    start: usize,
    len: usize,
    /// Number of `'\n'` bytes in this piece.
    nl: usize,
}

impl Piece {
    fn end(&self) -> usize {
        self.start + self.len
    }

    /// `next` continues this piece in the same buffer.
    fn joins(&self, next: &Piece) -> bool {
        self.buf == next.buf && self.end() == next.start
    }
}

/// Text cut out of or inserted into the table, as references into its
/// buffers. Never copies text, so the undo history stays small even when a
/// multi-GB selection is deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fragment {
    pieces: Vec<Piece>,
    len: usize,
}

impl Fragment {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, p: Piece) {
        if p.len == 0 {
            return;
        }
        self.len += p.len;
        match self.pieces.last_mut() {
            Some(last) if last.joins(&p) => {
                last.len += p.len;
                last.nl += p.nl;
            }
            _ => self.pieces.push(p),
        }
    }

    /// Appends `other` after this fragment.
    pub fn append(&mut self, other: Fragment) {
        for p in other.pieces {
            self.push(p);
        }
    }

    /// Puts `other` in front of this fragment.
    pub fn prepend(&mut self, mut other: Fragment) {
        std::mem::swap(self, &mut other);
        self.append(other);
    }
}

/// See [`PieceTable::snapshot`].
pub struct Snapshot {
    original: Source,
    add: Arc<Vec<u8>>,
    pieces: Vec<Piece>,
    /// Document offset where each piece starts.
    starts: Vec<usize>,
    len: usize,
}

impl Snapshot {
    /// A snapshot of unedited bytes (a document still being indexed).
    pub fn of_source(original: Source) -> Self {
        let len = original.len();
        let pieces = if len == 0 {
            Vec::new()
        } else {
            vec![Piece {
                buf: Buf::Original,
                start: 0,
                len,
                nl: 0,
            }]
        };
        let starts = if len == 0 { Vec::new() } else { vec![0] };
        Self {
            original,
            add: Arc::default(),
            pieces,
            starts,
            len,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Appends the bytes of `range` to `out`.
    pub fn read(&self, range: Range<usize>, out: &mut Vec<u8>) {
        let range = range.start.min(self.len)..range.end.min(self.len);
        if range.is_empty() {
            return;
        }
        let first = self.starts.partition_point(|&s| s <= range.start) - 1;
        for (p, &ps) in self.pieces[first..].iter().zip(&self.starts[first..]) {
            if ps >= range.end {
                break;
            }
            let buf: &[u8] = match p.buf {
                Buf::Original => self.original.as_bytes(),
                Buf::Add => &self.add,
            };
            let s = range.start.max(ps) - ps;
            let e = range.end.min(ps + p.len) - ps;
            out.extend_from_slice(&buf[p.start + s..p.start + e]);
        }
    }

    /// The contiguous bytes from `pos` to the end of its piece (empty at
    /// or past the end). For streaming readers such as parsers.
    pub fn chunk_at(&self, pos: usize) -> &[u8] {
        if pos >= self.len {
            return &[];
        }
        let i = self.starts.partition_point(|&s| s <= pos) - 1;
        let p = &self.pieces[i];
        let buf: &[u8] = match p.buf {
            Buf::Original => self.original.as_bytes(),
            Buf::Add => &self.add,
        };
        &buf[p.start + (pos - self.starts[i])..p.start + p.len]
    }

    /// Drops cached pages of the original file within `range` (after a scan).
    pub fn release(&self, range: Range<usize>) {
        if self.pieces.len() == 1 && self.pieces[0].buf == Buf::Original {
            self.original.release(range);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Streams the text to `w`, calling `progress` with bytes written so far.
    pub fn write_to(
        &self,
        w: &mut impl std::io::Write,
        mut progress: impl FnMut(usize),
    ) -> std::io::Result<()> {
        const STEP: usize = 4 * 1024 * 1024;
        let mut done = 0;
        for p in &self.pieces {
            let buf: &[u8] = match p.buf {
                Buf::Original => self.original.as_bytes(),
                Buf::Add => &self.add,
            };
            for chunk in buf[p.start..p.end()].chunks(STEP) {
                w.write_all(chunk)?;
                done += chunk.len();
                progress(done);
            }
            if p.buf == Buf::Original {
                // Do not leave the whole file resident after saving it.
                self.original.release(p.start..p.end());
            }
        }
        Ok(())
    }
}

pub struct PieceTable {
    original: Source,
    orig_nl: Newlines,
    /// Shared with in-flight save snapshots; copied on write only then.
    add: Arc<Vec<u8>>,
    add_nl: Vec<usize>,
    pieces: Vec<Piece>,
    /// Prefix index: document offset where each piece starts...
    starts: Vec<usize>,
    /// ...and the number of newlines before it.
    nl_before: Vec<usize>,
    len: usize,
    newlines: usize,
}

impl PieceTable {
    /// Reads the original text from `original` from now on: the same bytes
    /// held elsewhere (in memory instead of a file mapping).
    pub fn set_original(&mut self, original: Source) {
        debug_assert_eq!(original.len(), self.original.len());
        self.original = original;
    }

    /// `orig_nl` must hold every `'\n'` offset of `original`, sorted.
    pub fn new(original: Source, orig_nl: Newlines) -> Self {
        let len = original.len();
        let newlines = orig_nl.len();
        let pieces = if len == 0 {
            Vec::new()
        } else {
            vec![Piece {
                buf: Buf::Original,
                start: 0,
                len,
                nl: newlines,
            }]
        };
        let mut t = Self {
            original,
            orig_nl,
            add: Arc::default(),
            add_nl: Vec::new(),
            pieces,
            starts: Vec::new(),
            nl_before: Vec::new(),
            len,
            newlines,
        };
        t.reindex();
        t
    }

    /// Rebuilds the prefix index after the piece list changed.
    fn reindex(&mut self) {
        self.starts.clear();
        self.nl_before.clear();
        let (mut off, mut nl) = (0, 0);
        for p in &self.pieces {
            self.starts.push(off);
            self.nl_before.push(nl);
            off += p.len;
            nl += p.nl;
        }
        debug_assert_eq!(off, self.len);
        debug_assert_eq!(nl, self.newlines);
    }

    /// Builds a table over in-memory text (tests, small buffers).
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let nl = memchr::memchr_iter(b'\n', bytes).collect();
        Self::new(Source::from_bytes(bytes.to_vec()), Arc::new(nl))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn bytes(&self, buf: Buf) -> &[u8] {
        match buf {
            Buf::Original => self.original.as_bytes(),
            Buf::Add => &self.add,
        }
    }

    fn newline_list(&self, buf: Buf) -> &[usize] {
        match buf {
            Buf::Original => &self.orig_nl,
            Buf::Add => &self.add_nl,
        }
    }

    /// Newlines in `start..end` of `buf`.
    fn count_nl(&self, buf: Buf, start: usize, end: usize) -> usize {
        let list = self.newline_list(buf);
        list.partition_point(|&o| o < end) - list.partition_point(|&o| o < start)
    }

    fn piece(&self, buf: Buf, start: usize, len: usize) -> Piece {
        Piece {
            buf,
            start,
            len,
            nl: self.count_nl(buf, start, start + len),
        }
    }

    fn piece_bytes(&self, p: &Piece) -> &[u8] {
        &self.bytes(p.buf)[p.start..p.end()]
    }

    /// Index of the piece containing `pos`, its document offset and the
    /// newlines before it. `pos == len` maps past the last piece.
    fn locate(&self, pos: usize) -> (usize, usize, usize) {
        if pos >= self.len {
            return (self.pieces.len(), self.len, self.newlines);
        }
        let i = self.starts.partition_point(|&s| s <= pos) - 1;
        (i, self.starts[i], self.nl_before[i])
    }

    /// Inserts `text` at `pos` and returns the inserted fragment.
    pub fn insert(&mut self, pos: usize, text: &[u8]) -> Fragment {
        let start = self.add.len();
        self.add_nl
            .extend(memchr::memchr_iter(b'\n', text).map(|i| start + i));
        Arc::make_mut(&mut self.add).extend_from_slice(text);
        let mut frag = Fragment::default();
        frag.push(self.piece(Buf::Add, start, text.len()));
        self.insert_fragment(pos, &frag);
        frag
    }

    /// Re-inserts a fragment previously returned by this table.
    pub fn insert_fragment(&mut self, pos: usize, frag: &Fragment) {
        assert!(
            pos <= self.len,
            "insert position {pos} beyond length {}",
            self.len
        );
        if frag.is_empty() {
            return;
        }
        let (idx, off, _) = self.locate(pos);
        let first = if pos > off {
            // Split the piece at `pos`.
            let p = self.pieces[idx];
            let cut = pos - off;
            let left = self.piece(p.buf, p.start, cut);
            let right = self.piece(p.buf, p.start + cut, p.len - cut);
            let mut new = Vec::with_capacity(frag.pieces.len() + 2);
            new.push(left);
            new.extend_from_slice(&frag.pieces);
            new.push(right);
            self.pieces.splice(idx..=idx, new);
            idx + 1
        } else {
            self.pieces.splice(idx..idx, frag.pieces.iter().copied());
            idx
        };
        self.len += frag.len;
        self.newlines += frag.pieces.iter().map(|p| p.nl).sum::<usize>();
        // Typing at the end of the last insertion extends that piece.
        let last = first + frag.pieces.len() - 1;
        self.join_at(last + 1);
        self.join_at(first);
        self.reindex();
    }

    /// Merges piece `i` into piece `i - 1` if they are contiguous.
    fn join_at(&mut self, i: usize) {
        if i == 0 || i >= self.pieces.len() {
            return;
        }
        let next = self.pieces[i];
        let prev = &mut self.pieces[i - 1];
        if prev.joins(&next) {
            prev.len += next.len;
            prev.nl += next.nl;
            self.pieces.remove(i);
        }
    }

    /// Removes `range` and returns what was removed.
    pub fn remove(&mut self, range: Range<usize>) -> Fragment {
        assert!(
            range.start <= range.end && range.end <= self.len,
            "bad remove range {range:?} (len {})",
            self.len
        );
        let mut removed = Fragment::default();
        if range.is_empty() {
            return removed;
        }
        let (first, mut off, _) = self.locate(range.start);
        let mut keep = Vec::with_capacity(2);
        let mut last = first;
        while last < self.pieces.len() && off < range.end {
            let p = self.pieces[last];
            let (ps, pe) = (off, off + p.len);
            let cut_start = range.start.max(ps) - ps;
            let cut_end = range.end.min(pe) - ps;
            if cut_start > 0 {
                keep.push(self.piece(p.buf, p.start, cut_start));
            }
            removed.push(self.piece(p.buf, p.start + cut_start, cut_end - cut_start));
            if cut_end < p.len {
                keep.push(self.piece(p.buf, p.start + cut_end, p.len - cut_end));
            }
            off = pe;
            last += 1;
        }
        let kept = keep.len();
        self.pieces.splice(first..last, keep);
        self.len -= removed.len;
        self.newlines -= removed.pieces.iter().map(|p| p.nl).sum::<usize>();
        self.join_at(first + kept);
        self.reindex();
        removed
    }

    /// Replaces many ranges at once (Replace All). `edits` are sorted,
    /// non-overlapping `(document range, range into repl)` pairs. Returns the
    /// old and new whole-document fragments for the undo history.
    /// O(pieces + edits), no matter how many matches.
    pub fn replace_ranges(
        &mut self,
        edits: &[(Range<usize>, Range<usize>)],
        repl: &[u8],
    ) -> (Fragment, Fragment) {
        let base = self.add.len();
        self.add_nl
            .extend(memchr::memchr_iter(b'\n', repl).map(|i| base + i));
        Arc::make_mut(&mut self.add).extend_from_slice(repl);

        let old = Fragment {
            pieces: self.pieces.clone(),
            len: self.len,
        };
        let mut new = Fragment::default();
        // Walk the old pieces once: copy kept spans, skip replaced ones.
        let (mut i, mut piece_off, mut pos) = (0, 0, 0);
        let mut advance = |to: usize, copy: bool, new: &mut Fragment| {
            while pos < to {
                let p = old.pieces[i];
                let end = to.min(piece_off + p.len);
                if copy {
                    new.push(self.piece(p.buf, p.start + (pos - piece_off), end - pos));
                }
                pos = end;
                if pos == piece_off + p.len {
                    piece_off = pos;
                    i += 1;
                }
            }
        };
        for (r, rr) in edits {
            advance(r.start, true, &mut new);
            advance(r.end, false, &mut new);
            if !rr.is_empty() {
                new.push(self.piece(Buf::Add, base + rr.start, rr.len()));
            }
        }
        advance(self.len, true, &mut new);

        self.pieces = new.pieces.clone();
        self.len = new.len;
        self.newlines = new.pieces.iter().map(|p| p.nl).sum();
        self.reindex();
        (old, new)
    }

    /// Iterates the byte chunks covering `range`, in order, without copying.
    pub fn chunks(&self, range: Range<usize>) -> impl Iterator<Item = &[u8]> {
        let (first, start_off, _) = self.locate(range.start);
        let mut off = start_off;
        self.pieces[first..].iter().map_while(move |p| {
            let (ps, pe) = (off, off + p.len);
            off = pe;
            if ps >= range.end {
                return None;
            }
            let s = range.start.max(ps);
            let e = range.end.min(pe);
            Some(&self.piece_bytes(p)[s - ps..e - ps])
        })
    }

    /// Copies `range` into a new buffer. Meant for small, visible ranges.
    pub fn slice(&self, range: Range<usize>) -> Vec<u8> {
        let mut v = Vec::with_capacity(range.len());
        for c in self.chunks(range) {
            v.extend_from_slice(c);
        }
        v
    }

    /// A frozen view of the current text that can be written out on another
    /// thread while editing continues. Cheap: shares the buffers.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            original: self.original.clone(),
            add: Arc::clone(&self.add),
            pieces: self.pieces.clone(),
            starts: self.starts.clone(),
            len: self.len,
        }
    }

    pub fn line_count(&self) -> usize {
        self.newlines + 1
    }

    /// Byte offset where line `line` (0-based) starts.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        if line == 0 {
            return Some(0);
        }
        if line > self.newlines {
            return None;
        }
        // The piece holding the `line`-th newline (1-based) is the last one
        // with fewer newlines before it.
        let i = self.nl_before.partition_point(|&n| n < line) - 1;
        let p = &self.pieces[i];
        let list = self.newline_list(p.buf);
        let first = list.partition_point(|&o| o < p.start);
        let nl_at = list[first + (line - self.nl_before[i] - 1)];
        Some(self.starts[i] + (nl_at - p.start) + 1)
    }

    /// Byte range of line `line`, excluding its `'\n'` (a `'\r'` stays).
    pub fn line_range(&self, line: usize) -> Option<Range<usize>> {
        let start = self.line_start(line)?;
        let end = match self.line_start(line + 1) {
            Some(next) => next - 1,
            None => self.len,
        };
        Some(start..end)
    }

    /// Line containing byte offset `pos` (`pos == len` is on the last line).
    pub fn line_of_offset(&self, pos: usize) -> usize {
        let (idx, off, nl) = self.locate(pos.min(self.len));
        match self.pieces.get(idx) {
            Some(p) => nl + self.count_nl(p.buf, p.start, p.start + (pos - off)),
            None => self.newlines,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &PieceTable) -> String {
        String::from_utf8(t.slice(0..t.len())).unwrap()
    }

    /// Checks every line query against a plain string.
    fn check_lines(t: &PieceTable) {
        let s = text(t);
        let lines: Vec<&str> = s.split('\n').collect();
        assert_eq!(t.line_count(), lines.len(), "line count of {s:?}");
        let mut start = 0;
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(
                t.line_range(i),
                Some(start..start + l.len()),
                "line {i} of {s:?}"
            );
            for p in start..=start + l.len() {
                assert_eq!(t.line_of_offset(p), i, "offset {p} of {s:?}");
            }
            start += l.len() + 1;
        }
        assert_eq!(t.line_range(lines.len()), None);
    }

    #[test]
    fn insert_start_middle_end() {
        let mut t = PieceTable::from_bytes(b"hello world");
        t.insert(0, b">> ");
        t.insert(8, b",");
        t.insert(t.len(), b"!");
        assert_eq!(text(&t), ">> hello, world!");
    }

    #[test]
    fn typing_coalesces_pieces() {
        let mut t = PieceTable::from_bytes(b"ab");
        t.insert(1, b"x");
        t.insert(2, b"y");
        t.insert(3, b"z");
        assert_eq!(text(&t), "axyzb");
        assert_eq!(t.pieces.len(), 3);
    }

    #[test]
    fn remove_across_pieces() {
        let mut t = PieceTable::from_bytes(b"hello world");
        t.insert(5, b" big");
        assert_eq!(text(&t), "hello big world");
        let gone = t.remove(3..12);
        assert_eq!(text(&t), "helrld");
        assert_eq!(gone.len(), 9);
        t.insert_fragment(3, &gone);
        assert_eq!(text(&t), "hello big world");
        t.remove(0..t.len());
        assert!(t.is_empty());
    }

    #[test]
    fn empty_source() {
        let mut t = PieceTable::from_bytes(b"");
        t.insert(0, b"new\n");
        assert_eq!(text(&t), "new\n");
        check_lines(&t);
    }

    #[test]
    fn slice_partial() {
        let mut t = PieceTable::from_bytes(b"0123456789");
        t.insert(5, b"ab");
        assert_eq!(t.slice(3..9), b"34ab56");
    }

    #[test]
    fn replace_ranges_and_undo() {
        let mut t = PieceTable::from_bytes(b"a-b-c\nd-e");
        t.insert(t.len(), b"-f");
        let repl = b"++\n";
        // Replace every '-' (offsets 1, 3, 7, 9) with "+", "+\n", "", "++".
        let edits = [(1..2, 0..1), (3..4, 1..3), (7..8, 3..3), (9..10, 0..2)];
        let (old, new) = t.replace_ranges(&edits, repl);
        assert_eq!(text(&t), "a+b+\nc\nde++f");
        check_lines(&t);
        t.remove(0..new.len());
        t.insert_fragment(0, &old);
        assert_eq!(text(&t), "a-b-c\nd-e-f");
        check_lines(&t);
    }

    #[test]
    fn snapshot_chunks_cover_the_text() {
        let mut t = PieceTable::from_bytes(b"hello world");
        t.insert(5, b",");
        let snap = t.snapshot();
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < snap.len() {
            let c = snap.chunk_at(pos);
            assert!(!c.is_empty());
            out.extend_from_slice(c);
            pos += c.len();
        }
        assert_eq!(out, b"hello, world");
        assert_eq!(snap.chunk_at(3), b"lo");
        assert!(snap.chunk_at(99).is_empty());
    }

    #[test]
    fn snapshot_reads_across_pieces() {
        let mut t = PieceTable::from_bytes(b"0123456789");
        t.insert(5, b"ab");
        let snap = t.snapshot();
        let mut out = Vec::new();
        snap.read(3..9, &mut out);
        assert_eq!(out, b"34ab56");
        out.clear();
        snap.read(10..100, &mut out);
        assert_eq!(out, b"89");
    }

    #[test]
    fn lines_follow_edits() {
        let mut t = PieceTable::from_bytes(b"one\ntwo\nthree");
        check_lines(&t);
        t.insert(5, b"X\nY");
        check_lines(&t);
        t.remove(2..9);
        check_lines(&t);
        t.insert(t.len(), b"\n");
        check_lines(&t);
    }

    /// Random edits against a `Vec<u8>` model.
    #[test]
    fn random_edits_match_model() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let mut model = b"alpha\nbeta\n\ngamma delta\nepsilon".to_vec();
        let mut t = PieceTable::from_bytes(&model);
        let snippets: [&[u8]; 5] = [b"x", b"\n", b"yz\n", b"\n\nq", b"long text "];
        // (position, removed fragment, removed bytes, inserted length)
        let mut undo: Vec<(usize, Fragment, Vec<u8>, usize)> = Vec::new();
        for step in 0..2000 {
            match rand(4) {
                0 | 1 => {
                    let pos = rand(model.len() + 1);
                    let s = snippets[rand(snippets.len())];
                    let f = t.insert(pos, s);
                    model.splice(pos..pos, s.iter().copied());
                    undo.push((pos, Fragment::default(), Vec::new(), f.len()));
                }
                2 => {
                    let a = rand(model.len() + 1);
                    let b = (a + rand(8)).min(model.len());
                    let f = t.remove(a..b);
                    let bytes: Vec<u8> = model.drain(a..b).collect();
                    undo.push((a, f, bytes, 0));
                }
                _ => {
                    if let Some((pos, removed, bytes, inserted)) = undo.pop() {
                        t.remove(pos..pos + inserted);
                        model.drain(pos..pos + inserted);
                        t.insert_fragment(pos, &removed);
                        model.splice(pos..pos, bytes);
                    }
                }
            }
            assert_eq!(t.slice(0..t.len()), model, "step {step}");
            if step % 50 == 0 {
                check_lines(&t);
            }
        }
        check_lines(&t);
    }
}
