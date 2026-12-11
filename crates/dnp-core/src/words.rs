//! Words for auto-completion: collected from documents, looked up by
//! prefix.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::piece_table::Snapshot;

/// Only the first part of a larger document is read for words.
pub const MAX_SCAN: usize = 16 << 20;
/// Shorter words are not worth completing; longer ones are not words.
const MIN_LEN: usize = 3;
const MAX_LEN: usize = 64;

/// Letters, digits, `_`, and any non-ASCII byte (part of a letter in UTF-8).
pub fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Adds the words of the first [`MAX_SCAN`] bytes of `snap` to `out`.
/// Returns `false` if cancelled.
pub fn collect(snap: &Snapshot, out: &mut HashSet<Box<str>>, cancel: &AtomicBool) -> bool {
    let len = snap.len().min(MAX_SCAN);
    let mut word: Vec<u8> = Vec::new();
    let mut pos = 0;
    while pos < len {
        let chunk = snap.chunk_at(pos);
        if chunk.is_empty() {
            break;
        }
        let chunk = &chunk[..chunk.len().min(len - pos).min(1 << 20)];
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        for &b in chunk {
            if is_word_byte(b) {
                word.push(b);
            } else {
                add(out, &word);
                word.clear();
            }
        }
        pos += chunk.len();
    }
    // A word cut off by the scan limit is left out.
    if pos >= snap.len() {
        add(out, &word);
    }
    true
}

fn add(out: &mut HashSet<Box<str>>, word: &[u8]) {
    if (MIN_LEN..=MAX_LEN).contains(&word.len())
        && !word[0].is_ascii_digit()
        && let Ok(w) = std::str::from_utf8(word)
        && !out.contains(w)
    {
        out.insert(w.into());
    }
}

/// Words sorted for lookup by prefix, ignoring case.
#[derive(Debug, Default)]
pub struct WordList {
    /// (lowercase, word), sorted.
    entries: Vec<(Box<str>, Box<str>)>,
}

impl WordList {
    pub fn new(words: impl IntoIterator<Item = Box<str>>) -> Self {
        let mut entries: Vec<_> = words
            .into_iter()
            .map(|w| (w.to_lowercase().into_boxed_str(), w))
            .collect();
        entries.sort_unstable();
        entries.dedup_by(|a, b| a.1 == b.1);
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Up to `limit` words starting with `prefix` (any case), other than
    /// `prefix` itself; those in the same case as typed come first.
    pub fn complete(&self, prefix: &str, limit: usize) -> Vec<&str> {
        let lower = prefix.to_lowercase();
        let from = self.entries.partition_point(|(l, _)| **l < *lower);
        let mut hits: Vec<&str> = self.entries[from..]
            .iter()
            .take_while(|(l, _)| l.starts_with(&*lower))
            .map(|(_, w)| &**w)
            .filter(|w| *w != prefix)
            .take(limit * 4)
            .collect();
        // Stable: alphabetical within each group.
        hits.sort_by_key(|w| !w.starts_with(prefix));
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PieceTable;

    fn words_of(text: &str) -> Vec<String> {
        let snap = PieceTable::from_bytes(text.as_bytes()).snapshot();
        let mut set = HashSet::new();
        assert!(collect(&snap, &mut set, &AtomicBool::new(false)));
        let mut v: Vec<String> = set.into_iter().map(String::from).collect();
        v.sort();
        v
    }

    #[test]
    fn words_are_collected_once() {
        assert_eq!(
            words_of("let counter = counter_max + 12345 * öffnen; x ab abc"),
            ["abc", "counter", "counter_max", "let", "öffnen"]
        );
    }

    #[test]
    fn completion_ignores_case_and_skips_the_prefix() {
        let list = WordList::new(
            ["Counter", "count", "counter", "COUNTRY", "cow", "dog"]
                .into_iter()
                .map(Box::from),
        );
        assert_eq!(
            list.complete("cou", 10),
            ["count", "counter", "Counter", "COUNTRY"]
        );
        assert_eq!(
            list.complete("Cou", 10),
            ["Counter", "count", "counter", "COUNTRY"]
        );
        assert_eq!(
            list.complete("count", 10),
            ["counter", "Counter", "COUNTRY"]
        );
        assert_eq!(list.complete("cou", 2), ["count", "counter"]);
        assert!(list.complete("zebra", 10).is_empty());
    }
}
