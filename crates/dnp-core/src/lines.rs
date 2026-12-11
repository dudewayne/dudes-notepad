//! Line commands: move lines up or down, delete them, sort them, trim
//! trailing blanks and toggle comments.
//!
//! Each command rewrites the lines it touches with a single replace, so it
//! is one undo step. The line terminators stay where they are (a file with
//! mixed `\n` and `\r\n` keeps its sequence of terminators); only the line
//! contents move or change.

use std::ops::Range;

use crate::Document;

/// Most text a command rewrites at once: it is read into memory.
pub const MAX_BYTES: usize = 256 << 20;

/// How a language writes a comment: `start` alone for line comments
/// (`//`, `#`), or `start` and `end` around the text (`/* */`, `<!-- -->`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comment {
    pub start: &'static str,
    pub end: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOp {
    MoveUp,
    MoveDown,
    Delete,
    SortAscending,
    SortDescending,
    /// Removes spaces and tabs at the ends of lines.
    TrimTrailing,
    ToggleComment(Comment),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Applied; the new selection.
    Done {
        anchor: usize,
        cursor: usize,
    },
    /// Nothing to do: the first line moved up, lines already sorted…
    Unchanged,
    NotEditable,
    /// More than [`MAX_BYTES`] would have to be rewritten.
    TooLarge,
}

/// Applies `op` to the lines of the selection `anchor..cursor` (or the
/// cursor's line). Sorting a selection within one line, or trimming with no
/// selection, works on the whole document.
pub fn apply(doc: &mut Document, anchor: usize, cursor: usize, op: LineOp) -> Outcome {
    if !doc.is_editable() {
        return Outcome::NotEditable;
    }
    // A command never merges into a typing run, or the next edit into it.
    doc.break_undo_group();
    let outcome = run(doc, anchor, cursor, op).unwrap_or_else(|o| o);
    doc.break_undo_group();
    outcome
}

fn run(doc: &mut Document, anchor: usize, cursor: usize, op: LineOp) -> Result<Outcome, Outcome> {
    let (first, last) = span(doc, anchor, cursor);
    let count = doc.line_count().max(1);
    let clamp = |p: usize, doc: &Document| p.min(doc.len());
    match op {
        LineOp::MoveUp => {
            if first == 0 {
                return Ok(Outcome::Unchanged);
            }
            let mut l = read(doc, first - 1, last)?;
            let above = l.text.remove(0);
            l.text.push(above);
            let back = l.starts[1] - l.range.start;
            write(doc, &l)?;
            Ok(Outcome::Done {
                anchor: anchor - back,
                cursor: cursor - back,
            })
        }
        LineOp::MoveDown => {
            if last + 1 >= count {
                return Ok(Outcome::Unchanged);
            }
            let mut l = read(doc, first, last + 1)?;
            let below = l.text.pop().unwrap_or_default();
            l.text.insert(0, below);
            let (_, new_starts) = join(&l.text, &l.seps);
            let ahead = new_starts[1];
            write(doc, &l)?;
            Ok(Outcome::Done {
                anchor: clamp(anchor + ahead, doc),
                cursor: clamp(cursor + ahead, doc),
            })
        }
        LineOp::Delete => {
            let c = |i| content(doc, i);
            let (range, to) = if last + 1 < count {
                let r = c(first).start..c(last + 1).start;
                (r.clone(), r.start)
            } else if first > 0 {
                (c(first - 1).end..c(last).end, c(first - 1).start)
            } else {
                (c(first).start..c(last).end, 0)
            };
            if range.is_empty() {
                return Ok(Outcome::Unchanged);
            }
            doc.replace(range, b"").ok_or(Outcome::NotEditable)?;
            Ok(Outcome::Done {
                anchor: to,
                cursor: to,
            })
        }
        LineOp::SortAscending | LineOp::SortDescending => {
            let whole = first == last;
            let (first, mut last) = if whole { (0, count - 1) } else { (first, last) };
            // Leave the empty line after a final line break at the end.
            if whole && last > 0 && content(doc, last).is_empty() {
                last -= 1;
            }
            if first == last {
                return Ok(Outcome::Unchanged);
            }
            let mut l = read(doc, first, last)?;
            let mut sorted = l.text.clone();
            if op == LineOp::SortAscending {
                sorted.sort();
            } else {
                sorted.sort_by(|a, b| b.cmp(a));
            }
            if sorted == l.text {
                return Ok(Outcome::Unchanged);
            }
            l.text = sorted;
            let end = write(doc, &l)?;
            Ok(if whole {
                let p = clamp(cursor, doc);
                Outcome::Done {
                    anchor: p,
                    cursor: p,
                }
            } else {
                Outcome::Done {
                    anchor: l.range.start,
                    cursor: end,
                }
            })
        }
        LineOp::TrimTrailing => {
            let (first, last) = if anchor == cursor {
                (0, count - 1)
            } else {
                (first, last)
            };
            let mut l = read(doc, first, last)?;
            let old = l.text.clone();
            for t in &mut l.text {
                let keep = t.len() - t.iter().rev().take_while(|b| is_blank(**b)).count();
                t.truncate(keep);
            }
            if l.text == old {
                return Ok(Outcome::Unchanged);
            }
            // A position past the new end of its line goes to that end.
            let edits: Vec<_> = l.text.iter().map(Vec::len).collect();
            finish(doc, l, &old, &edits, anchor, cursor)
        }
        LineOp::ToggleComment(c) => {
            let mut l = read(doc, first, last)?;
            let old = l.text.clone();
            let indent = |t: &[u8]| t.iter().take_while(|b| is_blank(**b)).count();
            let blank = |t: &[u8]| indent(t) == t.len();
            if old.iter().all(|t| blank(t)) {
                return Ok(Outcome::Unchanged);
            }
            let mut edits = Vec::with_capacity(old.len());
            if old.iter().all(|t| blank(t) || commented(t, c)) {
                for t in &mut l.text {
                    let at = indent(t);
                    if !blank(t) {
                        *t = uncomment(t, at, c);
                    }
                    edits.push(at);
                }
            } else {
                // Comment markers line up at the smallest indent.
                let at = old.iter().filter(|t| !blank(t)).map(|t| indent(t)).min();
                let at = at.unwrap_or(0);
                for t in &mut l.text {
                    if !blank(t) {
                        let mut n = Vec::with_capacity(t.len() + c.start.len() + c.end.len() + 2);
                        n.extend_from_slice(&t[..at]);
                        n.extend_from_slice(c.start.as_bytes());
                        n.push(b' ');
                        n.extend_from_slice(&t[at..]);
                        if !c.end.is_empty() {
                            n.push(b' ');
                            n.extend_from_slice(c.end.as_bytes());
                        }
                        *t = n;
                    }
                    edits.push(at);
                }
            }
            finish(doc, l, &old, &edits, anchor, cursor)
        }
    }
}

/// First and last line of the selection. A selection that ends at the very
/// start of a line does not include that line.
fn span(doc: &Document, anchor: usize, cursor: usize) -> (usize, usize) {
    let (s, e) = (anchor.min(cursor), anchor.max(cursor));
    let first = doc.line_of_offset(s);
    let mut last = doc.line_of_offset(e);
    if e > s && last > first && doc.line_range(last).is_some_and(|r| r.start == e) {
        last -= 1;
    }
    (first, last)
}

fn content(doc: &Document, i: usize) -> Range<usize> {
    doc.line_content(i).unwrap_or(doc.len()..doc.len())
}

fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

fn commented(t: &[u8], c: Comment) -> bool {
    let rest = t.trim_ascii_start();
    let rest_end = rest.trim_ascii_end();
    rest.starts_with(c.start.as_bytes())
        && (c.end.is_empty()
            || (rest_end.len() >= c.start.len() + c.end.len()
                && rest_end.ends_with(c.end.as_bytes())))
}

/// Takes the markers (and the space next to each) off a commented line.
fn uncomment(t: &[u8], at: usize, c: Comment) -> Vec<u8> {
    let mut body = &t[at + c.start.len()..];
    if !c.end.is_empty() {
        body = body.trim_ascii_end();
        body = &body[..body.len() - c.end.len()];
        body = body.strip_suffix(b" ").unwrap_or(body);
    }
    body = body.strip_prefix(b" ").unwrap_or(body);
    let mut n = t[..at].to_vec();
    n.extend_from_slice(body);
    n
}

/// The lines `first..=last` with the terminators between them.
struct Lines {
    /// From the first line's start to the last line's end (terminator
    /// excluded).
    range: Range<usize>,
    /// Where each line starts in the document.
    starts: Vec<usize>,
    text: Vec<Vec<u8>>,
    seps: Vec<Vec<u8>>,
}

fn read(doc: &Document, first: usize, last: usize) -> Result<Lines, Outcome> {
    let range = content(doc, first).start..content(doc, last).end;
    if range.len() > MAX_BYTES {
        return Err(Outcome::TooLarge);
    }
    let bytes = doc.slice(range.clone());
    let at = |p: usize| p - range.start;
    let mut l = Lines {
        range: range.clone(),
        starts: Vec::with_capacity(last - first + 1),
        text: Vec::with_capacity(last - first + 1),
        seps: Vec::with_capacity(last - first),
    };
    for i in first..=last {
        let r = content(doc, i);
        l.starts.push(r.start);
        l.text.push(bytes[at(r.start)..at(r.end)].to_vec());
        if i < last {
            let next = content(doc, i + 1).start;
            l.seps.push(bytes[at(r.end)..at(next)].to_vec());
        }
    }
    Ok(l)
}

/// The lines joined, and where each starts in the result.
fn join(text: &[Vec<u8>], seps: &[Vec<u8>]) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::with_capacity(text.iter().chain(seps).map(Vec::len).sum());
    let mut starts = Vec::with_capacity(text.len());
    for (i, t) in text.iter().enumerate() {
        starts.push(out.len());
        out.extend_from_slice(t);
        if let Some(s) = seps.get(i) {
            out.extend_from_slice(s);
        }
    }
    (out, starts)
}

/// Replaces the lines with their new text. Returns where the text ends.
fn write(doc: &mut Document, l: &Lines) -> Result<usize, Outcome> {
    let (bytes, _) = join(&l.text, &l.seps);
    doc.replace(l.range.clone(), &bytes)
        .ok_or(Outcome::NotEditable)
}

/// Writes lines that kept their count, moving the selection along: on line
/// `k`, a position at or after `edits[k]` moves by the change in the
/// line's length (and stays on its line).
fn finish(
    doc: &mut Document,
    l: Lines,
    old: &[Vec<u8>],
    edits: &[usize],
    anchor: usize,
    cursor: usize,
) -> Result<Outcome, Outcome> {
    let (_, new_starts) = join(&l.text, &l.seps);
    let map = |p: usize| -> usize {
        if p < l.range.start || p > l.range.end {
            return p;
        }
        let k = l.starts.partition_point(|&s| s <= p).saturating_sub(1);
        let col = (p - l.starts[k]).min(old[k].len());
        let at = edits[k];
        let delta = l.text[k].len() as isize - old[k].len() as isize;
        let col = if col < at {
            col
        } else {
            (col as isize + delta).max(at.min(l.text[k].len()) as isize) as usize
        };
        l.range.start + new_starts[k] + col.min(l.text[k].len())
    };
    let (anchor, cursor) = (map(anchor), map(cursor));
    write(doc, &l)?;
    Ok(Outcome::Done { anchor, cursor })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;

    fn doc(s: &str) -> Document {
        let mut d = Document::from_source(None, Source::from_bytes(s.as_bytes().to_vec()), || {});
        while !d.is_ready() {
            std::thread::yield_now();
            d.poll();
        }
        d
    }

    fn text(d: &Document) -> String {
        String::from_utf8(d.slice(0..d.len())).unwrap()
    }

    /// Runs `op` on `s` with the selection `a..c`; returns the text and the
    /// new selection.
    fn op(s: &str, a: usize, c: usize, op: LineOp) -> (String, Outcome) {
        let mut d = doc(s);
        let o = apply(&mut d, a, c, op);
        (text(&d), o)
    }

    const SLASH: Comment = Comment {
        start: "//",
        end: "",
    };
    const CSS: Comment = Comment {
        start: "/*",
        end: "*/",
    };

    #[test]
    fn moving_lines_keeps_the_cursor_on_the_moved_text() {
        // Cursor on "two" (offset 5), column 1.
        let (t, o) = op("one\ntwo\nthree\n", 5, 5, LineOp::MoveUp);
        assert_eq!(t, "two\none\nthree\n");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 1,
                cursor: 1
            }
        );
        let (t, o) = op("one\ntwo\nthree\n", 5, 5, LineOp::MoveDown);
        assert_eq!(t, "one\nthree\ntwo\n");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 11,
                cursor: 11
            }
        );
        // A selection over two lines moves both.
        let (t, _) = op("a\nb\nc\nd", 2, 5, LineOp::MoveDown);
        assert_eq!(t, "a\nd\nb\nc");
        // At the edges nothing happens.
        assert_eq!(op("a\nb", 0, 0, LineOp::MoveUp).1, Outcome::Unchanged);
        assert_eq!(op("a\nb", 2, 2, LineOp::MoveDown).1, Outcome::Unchanged);
    }

    #[test]
    fn moving_keeps_each_line_break_where_it_was() {
        let (t, _) = op("a\r\nb\nc", 3, 3, LineOp::MoveUp);
        assert_eq!(t, "b\r\na\nc");
    }

    #[test]
    fn a_selection_ending_at_a_line_start_leaves_that_line_out() {
        // "b\n" selected whole: the cursor sits at the start of "c".
        let (t, _) = op("a\nb\nc\n", 2, 4, LineOp::Delete);
        assert_eq!(t, "a\nc\n");
    }

    #[test]
    fn deleting_lines() {
        let (t, o) = op("one\ntwo\nthree", 5, 5, LineOp::Delete);
        assert_eq!(t, "one\nthree");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 4,
                cursor: 4
            }
        );
        // The last line takes the line break before it along.
        let (t, o) = op("one\ntwo", 5, 5, LineOp::Delete);
        assert_eq!(t, "one");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 0,
                cursor: 0
            }
        );
        assert_eq!(op("only", 1, 1, LineOp::Delete).0, "");
        assert_eq!(op("", 0, 0, LineOp::Delete).1, Outcome::Unchanged);
    }

    #[test]
    fn sorting_a_selection_or_the_whole_file() {
        let (t, o) = op("x\nc\na\nb\ny", 2, 7, LineOp::SortAscending);
        assert_eq!(t, "x\na\nb\nc\ny");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 2,
                cursor: 7
            }
        );
        // No selection: every line, and the final line break stays last.
        assert_eq!(op("b\nc\na\n", 0, 0, LineOp::SortAscending).0, "a\nb\nc\n");
        assert_eq!(op("b\nc\na\n", 0, 0, LineOp::SortDescending).0, "c\nb\na\n");
        assert_eq!(
            op("a\nb\n", 0, 0, LineOp::SortAscending).1,
            Outcome::Unchanged
        );
    }

    #[test]
    fn trimming_trailing_blanks() {
        // No selection: the whole file; the cursor past the new end moves in.
        let (t, o) = op("a  \nb\t \nc", 3, 3, LineOp::TrimTrailing);
        assert_eq!(t, "a\nb\nc");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 1,
                cursor: 1
            }
        );
        // A selection: only its lines.
        assert_eq!(
            op("a  \nb  \nc  ", 4, 5, LineOp::TrimTrailing).0,
            "a  \nb\nc  "
        );
        assert_eq!(op("a\nb", 0, 0, LineOp::TrimTrailing).1, Outcome::Unchanged);
    }

    #[test]
    fn line_comments_toggle_at_the_smallest_indent() {
        let src = "fn f() {\n    a();\n\n        b();\n}";
        // Lines 2-4 (offset 9 is on "    a();", 31 on "        b();").
        let (t, _) = op(src, 9, 31, LineOp::ToggleComment(SLASH));
        assert_eq!(t, "fn f() {\n    // a();\n\n    //     b();\n}");
        let (back, _) = op(&t, 9, 34, LineOp::ToggleComment(SLASH));
        assert_eq!(back, src);
        // Partly commented lines get commented, not uncommented.
        let (t, _) = op("// a\nb", 0, 6, LineOp::ToggleComment(SLASH));
        assert_eq!(t, "// // a\n// b");
        // Only blank lines: nothing to do.
        assert_eq!(
            op("  \n", 0, 0, LineOp::ToggleComment(SLASH)).1,
            Outcome::Unchanged
        );
    }

    #[test]
    fn the_cursor_stays_on_the_same_text_when_commenting() {
        // Cursor after "a" in "  ab".
        let (t, o) = op("  ab", 3, 3, LineOp::ToggleComment(SLASH));
        assert_eq!(t, "  // ab");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 6,
                cursor: 6
            }
        );
        let (t, o) = op(&t, 6, 6, LineOp::ToggleComment(SLASH));
        assert_eq!(t, "  ab");
        assert_eq!(
            o,
            Outcome::Done {
                anchor: 3,
                cursor: 3
            }
        );
    }

    #[test]
    fn block_comments_wrap_each_line() {
        let (t, _) = op("a {}\nb {}", 0, 7, LineOp::ToggleComment(CSS));
        assert_eq!(t, "/* a {} */\n/* b {} */");
        assert_eq!(op(&t, 0, 13, LineOp::ToggleComment(CSS)).0, "a {}\nb {}");
        // "/*" alone is not a commented line.
        assert_eq!(op("/*", 0, 0, LineOp::ToggleComment(CSS)).0, "/* /* */");
    }

    #[test]
    fn each_command_is_one_undo_step() {
        let mut d = doc("b\na\nc  ");
        apply(&mut d, 0, 0, LineOp::TrimTrailing);
        apply(&mut d, 0, 0, LineOp::SortAscending);
        assert_eq!(text(&d), "a\nb\nc");
        d.undo();
        assert_eq!(text(&d), "b\na\nc");
        d.undo();
        assert_eq!(text(&d), "b\na\nc  ");
    }
}
