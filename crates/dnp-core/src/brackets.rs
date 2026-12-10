//! Brace matching: the bracket that pairs with the one at the cursor.
//!
//! Brackets are ASCII, and in UTF-8 an ASCII byte never occurs inside a
//! multi-byte character, so the search scans raw bytes. It reads the text in
//! chunks and gives up after [`SCAN_LIMIT`] bytes, so it stays instant in
//! huge files.

use crate::Document;

/// How far the search looks for a partner, each way.
pub const SCAN_LIMIT: usize = 4 << 20;
const CHUNK: usize = 64 << 10;

/// What brace matching found at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brace {
    /// The bracket at the first offset pairs with the one at the second.
    Pair(usize, usize),
    /// The bracket at this offset has no partner in the document.
    Unmatched(usize),
}

/// The partner of `b` and whether `b` opens (searching forwards).
fn partner(b: u8) -> Option<(u8, bool)> {
    Some(match b {
        b'(' => (b')', true),
        b'[' => (b']', true),
        b'{' => (b'}', true),
        b')' => (b'(', false),
        b']' => (b'[', false),
        b'}' => (b'{', false),
        _ => return None,
    })
}

/// The bracket next to cursor `pos` and its partner. As in Notepad++, the
/// character before the cursor is checked first, then the one after it.
/// `None` without a bracket there, or when the partner is further away
/// than [`SCAN_LIMIT`].
pub fn brace_at(doc: &Document, pos: usize) -> Option<Brace> {
    let at = [pos.checked_sub(1), Some(pos)]
        .into_iter()
        .flatten()
        .find(|&p| doc.byte_at(p).and_then(partner).is_some())?;
    let b = doc.byte_at(at)?;
    let (other, forward) = partner(b)?;
    match find_partner(doc, at, b, other, forward)? {
        Some(p) => Some(Brace::Pair(at, p)),
        None => Some(Brace::Unmatched(at)),
    }
}

/// Scans from the bracket `this` at `at` for its partner `other`.
/// `Some(None)`: the document ends first; `None`: the limit came first.
fn find_partner(
    doc: &Document,
    at: usize,
    this: u8,
    other: u8,
    forward: bool,
) -> Option<Option<usize>> {
    let len = doc.len();
    let mut depth = 0usize;
    let mut scanned = 0;
    if forward {
        let mut from = at + 1;
        while from < len {
            if scanned >= SCAN_LIMIT {
                return None;
            }
            let to = (from + CHUNK).min(len);
            for (i, &b) in doc.slice(from..to).iter().enumerate() {
                if b == this {
                    depth += 1;
                } else if b == other {
                    if depth == 0 {
                        return Some(Some(from + i));
                    }
                    depth -= 1;
                }
            }
            scanned += to - from;
            from = to;
        }
    } else {
        let mut to = at;
        while to > 0 {
            if scanned >= SCAN_LIMIT {
                return None;
            }
            let from = to.saturating_sub(CHUNK);
            for (i, &b) in doc.slice(from..to).iter().enumerate().rev() {
                if b == this {
                    depth += 1;
                } else if b == other {
                    if depth == 0 {
                        return Some(Some(from + i));
                    }
                    depth -= 1;
                }
            }
            scanned += to - from;
            to = from;
        }
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Source;

    fn doc_from(s: &str) -> Document {
        let mut doc = Document::from_source(None, Source::from_bytes(s.as_bytes().to_vec()), || {});
        while !doc.is_ready() {
            doc.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        doc
    }

    #[test]
    fn finds_the_partner_of_the_bracket_at_the_cursor() {
        //                  0123456789012345
        let doc = doc_from("f(a[1], {b}) x");
        // After "(": the bracket before the cursor counts first.
        assert_eq!(brace_at(&doc, 2), Some(Brace::Pair(1, 11)));
        // Before "(": the bracket after the cursor.
        assert_eq!(brace_at(&doc, 1), Some(Brace::Pair(1, 11)));
        // After ")": back to the "(".
        assert_eq!(brace_at(&doc, 12), Some(Brace::Pair(11, 1)));
        assert_eq!(brace_at(&doc, 4), Some(Brace::Pair(3, 5)));
        assert_eq!(brace_at(&doc, 9), Some(Brace::Pair(8, 10)));
        // No bracket next to the cursor.
        assert_eq!(brace_at(&doc, 14), None);
        assert_eq!(brace_at(&doc, 0), None);
    }

    #[test]
    fn nested_brackets_and_unicode_are_skipped_over() {
        let doc = doc_from("{ü(ö{ä}) {}\n}");
        assert_eq!(brace_at(&doc, 0), Some(Brace::Pair(0, doc.len() - 1)));
        assert_eq!(
            brace_at(&doc, doc.len()),
            Some(Brace::Pair(doc.len() - 1, 0))
        );
    }

    #[test]
    fn a_bracket_without_partner_is_unmatched() {
        let doc = doc_from("(a(b) c]");
        assert_eq!(brace_at(&doc, 0), Some(Brace::Unmatched(0)));
        assert_eq!(brace_at(&doc, 8), Some(Brace::Unmatched(7)));
    }

    #[test]
    fn the_search_spans_chunks_and_stops_at_the_limit() {
        let near = format!("({})", "x".repeat(3 * CHUNK));
        let doc = doc_from(&near);
        assert_eq!(brace_at(&doc, 0), Some(Brace::Pair(0, near.len() - 1)));
        assert_eq!(
            brace_at(&doc, near.len()),
            Some(Brace::Pair(near.len() - 1, 0))
        );
        let far = format!("({})", "x".repeat(SCAN_LIMIT + CHUNK));
        let doc = doc_from(&far);
        assert_eq!(brace_at(&doc, 0), None);
    }
}
