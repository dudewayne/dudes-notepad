//! Piece table: the document is a list of spans into either the original
//! (memory-mapped, never modified) or an append-only buffer of added text.
//!
//! Positions are byte offsets. The piece list is a plain `Vec` for now;
//! lookups are O(pieces). Swap it for a balanced tree once edit counts grow.

use std::ops::Range;

use crate::source::Source;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Buf {
    Original,
    Add,
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    buf: Buf,
    start: usize,
    len: usize,
}

#[derive(Clone)]
pub struct PieceTable {
    original: Source,
    add: Vec<u8>,
    pieces: Vec<Piece>,
    len: usize,
}

impl PieceTable {
    pub fn new(original: Source) -> Self {
        let len = original.len();
        let pieces = if len == 0 {
            Vec::new()
        } else {
            vec![Piece {
                buf: Buf::Original,
                start: 0,
                len,
            }]
        };
        Self {
            original,
            add: Vec::new(),
            pieces,
            len,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn piece_bytes(&self, p: &Piece) -> &[u8] {
        let buf = match p.buf {
            Buf::Original => self.original.as_bytes(),
            Buf::Add => &self.add,
        };
        &buf[p.start..p.start + p.len]
    }

    /// Index of the piece containing `pos` and the offset inside it.
    /// `pos == len` maps to (pieces.len(), 0).
    fn locate(&self, pos: usize) -> (usize, usize) {
        let mut acc = 0;
        for (i, p) in self.pieces.iter().enumerate() {
            if pos < acc + p.len {
                return (i, pos - acc);
            }
            acc += p.len;
        }
        (self.pieces.len(), 0)
    }

    pub fn insert(&mut self, pos: usize, text: &[u8]) {
        assert!(
            pos <= self.len,
            "insert position {pos} beyond length {}",
            self.len
        );
        if text.is_empty() {
            return;
        }
        let new = Piece {
            buf: Buf::Add,
            start: self.add.len(),
            len: text.len(),
        };
        self.add.extend_from_slice(text);
        self.len += text.len();

        let (idx, off) = self.locate(pos);
        if off == 0 {
            // Typing extends the previous add piece instead of creating a new one.
            if idx > 0 {
                let prev = &mut self.pieces[idx - 1];
                if prev.buf == Buf::Add && prev.start + prev.len == new.start {
                    prev.len += new.len;
                    return;
                }
            }
            self.pieces.insert(idx, new);
        } else {
            let p = self.pieces[idx];
            let left = Piece { len: off, ..p };
            let right = Piece {
                start: p.start + off,
                len: p.len - off,
                ..p
            };
            self.pieces.splice(idx..=idx, [left, new, right]);
        }
    }

    pub fn delete(&mut self, range: Range<usize>) {
        assert!(
            range.start <= range.end && range.end <= self.len,
            "bad delete range {range:?}"
        );
        if range.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(self.pieces.len() + 1);
        let mut acc = 0;
        for p in &self.pieces {
            let (ps, pe) = (acc, acc + p.len);
            acc = pe;
            if pe <= range.start || ps >= range.end {
                out.push(*p);
                continue;
            }
            if ps < range.start {
                out.push(Piece {
                    len: range.start - ps,
                    ..*p
                });
            }
            if pe > range.end {
                let cut = range.end - ps;
                out.push(Piece {
                    start: p.start + cut,
                    len: pe - range.end,
                    ..*p
                });
            }
        }
        self.pieces = out;
        self.len -= range.len();
    }

    /// Iterates the byte chunks covering `range`, in order, without copying.
    pub fn chunks(&self, range: Range<usize>) -> impl Iterator<Item = &[u8]> {
        let mut acc = 0;
        self.pieces.iter().filter_map(move |p| {
            let (ps, pe) = (acc, acc + p.len);
            acc = pe;
            let s = range.start.max(ps);
            let e = range.end.min(pe);
            (s < e).then(|| &self.piece_bytes(p)[s - ps..e - ps])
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

    /// Streams the whole document to `w` (used for saving).
    pub fn write_to(&self, w: &mut impl std::io::Write) -> std::io::Result<()> {
        for c in self.chunks(0..self.len) {
            w.write_all(c)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> PieceTable {
        PieceTable::new(Source::from_bytes(s.as_bytes().to_vec()))
    }

    fn text(t: &PieceTable) -> String {
        String::from_utf8(t.slice(0..t.len())).unwrap()
    }

    #[test]
    fn insert_start_middle_end() {
        let mut t = table("hello world");
        t.insert(0, b">> ");
        t.insert(8, b",");
        let end = t.len();
        t.insert(end, b"!");
        assert_eq!(text(&t), ">> hello, world!");
    }

    #[test]
    fn typing_coalesces_pieces() {
        let mut t = table("ab");
        t.insert(1, b"x");
        t.insert(2, b"y");
        t.insert(3, b"z");
        assert_eq!(text(&t), "axyzb");
        assert_eq!(t.pieces.len(), 3);
    }

    #[test]
    fn delete_across_pieces() {
        let mut t = table("hello world");
        t.insert(5, b" big");
        assert_eq!(text(&t), "hello big world");
        t.delete(3..12);
        assert_eq!(text(&t), "helrld");
        t.delete(0..t.len());
        assert_eq!(text(&t), "");
        assert!(t.is_empty());
    }

    #[test]
    fn empty_source() {
        let mut t = PieceTable::new(Source::Empty);
        t.insert(0, b"new");
        assert_eq!(text(&t), "new");
    }

    #[test]
    fn slice_partial() {
        let mut t = table("0123456789");
        t.insert(5, b"ab");
        assert_eq!(t.slice(3..9), b"34ab56");
    }
}
