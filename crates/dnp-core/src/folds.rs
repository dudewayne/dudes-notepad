//! Code folding.
//!
//! [`Regions`] lists the blocks that can fold: a header line and the last
//! line of its block. They come from a syntax tree (in `dnp-syntax`) or,
//! for other text, from indentation ([`IndentFolds`]). The document keeps
//! which headers are folded; [`FoldMap`] turns that into the lines hidden
//! from view and maps between lines and visible lines.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Document;
use crate::history::StateId;
use crate::job::{Job, JobStatus};
use crate::piece_table::Snapshot;

/// Larger documents are not scanned for indentation folds.
pub const MAX_INDENT_SCAN: usize = 64 << 20;
/// Columns a tab counts for when comparing indentation.
const TAB: usize = 4;

/// Foldable blocks: header line → last line of the block (`end > header`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Regions {
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl Regions {
    /// Builds from `(header, end)` pairs in any order. Several blocks on one
    /// header line make one, the longest; pairs with `end <= header` are
    /// dropped.
    pub fn new(mut pairs: Vec<(usize, usize)>) -> Self {
        pairs.retain(|&(s, e)| e > s);
        pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        pairs.dedup_by_key(|p| p.0);
        let (starts, ends) = pairs.into_iter().unzip();
        Self { starts, ends }
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// The last line of the block that `header` starts, if it starts one.
    pub fn end_of(&self, header: usize) -> Option<usize> {
        self.starts
            .binary_search(&header)
            .ok()
            .map(|i| self.ends[i])
    }

    pub fn headers(&self) -> impl Iterator<Item = usize> + '_ {
        self.starts.iter().copied()
    }

    /// The headers of the blocks holding `line` (its header line
    /// included), innermost first.
    pub fn containing(&self, line: usize) -> Vec<usize> {
        let n = self.starts.partition_point(|&s| s <= line);
        // Blocks nest: going back, each block reaching `line` holds the one
        // found before it. The walk is bounded for pathological inputs.
        (0..n)
            .rev()
            .take(100_000)
            .filter(|&i| self.ends[i] >= line)
            .map(|i| self.starts[i])
            .collect()
    }

    /// The header of the innermost block holding `line`.
    pub fn innermost(&self, line: usize) -> Option<usize> {
        self.containing(line).first().copied()
    }
}

/// Blocks by indentation: a line followed by more deeply indented lines
/// (blank lines inside do not end it). `None` if cancelled.
pub fn indent_regions(snap: &Snapshot, cancel: &AtomicBool) -> Option<Regions> {
    let mut scan = IndentScan::default();
    let len = snap.len();
    let mut pos = 0;
    while pos < len {
        let chunk = snap.chunk_at(pos);
        if chunk.is_empty() {
            break;
        }
        // Bounded pieces, so a cancel is noticed quickly.
        let chunk = &chunk[..chunk.len().min(1 << 20)];
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for &b in chunk {
            scan.byte(b);
        }
        pos += chunk.len();
    }
    Some(scan.finish())
}

#[derive(Default)]
struct IndentScan {
    pairs: Vec<(usize, usize)>,
    /// Open blocks: (header line, its indent).
    stack: Vec<(usize, usize)>,
    /// The last line with text so far.
    last_text: usize,
    line: usize,
    indent: usize,
    past_indent: bool,
    has_text: bool,
}

impl IndentScan {
    fn byte(&mut self, b: u8) {
        match b {
            b'\n' => {
                self.end_line();
                self.line += 1;
                (self.indent, self.past_indent, self.has_text) = (0, false, false);
            }
            b' ' if !self.past_indent => self.indent += 1,
            b'\t' if !self.past_indent => self.indent += TAB - self.indent % TAB,
            b'\r' => {}
            _ => (self.past_indent, self.has_text) = (true, true),
        }
    }

    fn end_line(&mut self) {
        if !self.has_text {
            return;
        }
        while let Some(&(h, depth)) = self.stack.last() {
            if depth < self.indent {
                break;
            }
            self.stack.pop();
            if self.last_text > h {
                self.pairs.push((h, self.last_text));
            }
        }
        self.stack.push((self.line, self.indent));
        self.last_text = self.line;
    }

    fn finish(mut self) -> Regions {
        self.end_line();
        for (h, _) in std::mem::take(&mut self.stack) {
            if self.last_text > h {
                self.pairs.push((h, self.last_text));
            }
        }
        Regions::new(self.pairs)
    }
}

/// Indentation folds of a document, rescanned in the background after
/// edits.
#[derive(Default)]
pub struct IndentFolds {
    regions: Arc<Regions>,
    scanned: Option<StateId>,
    job: Option<(StateId, Job<Option<Regions>>)>,
}

impl IndentFolds {
    /// The latest regions (those of a slightly older text while a rescan
    /// runs). Starts a rescan when the text changed. Cheap; call every frame.
    pub fn update(
        &mut self,
        doc: &Document,
        on_done: impl FnOnce() + Send + 'static,
    ) -> Arc<Regions> {
        if let Some((state, job)) = &self.job {
            match job.poll() {
                JobStatus::Running => {}
                JobStatus::Done(found) => {
                    if let Some(r) = found {
                        self.regions = Arc::new(r);
                    }
                    self.scanned = Some(*state);
                    self.job = None;
                }
                JobStatus::Died => {
                    self.scanned = Some(*state);
                    self.job = None;
                }
            }
        }
        let state = doc.state();
        if self.job.is_none() && self.scanned != Some(state) && doc.is_ready() {
            if doc.len() > MAX_INDENT_SCAN {
                self.regions = Arc::default();
                self.scanned = Some(state);
            } else {
                let snap = doc.snapshot();
                let job = Job::spawn(0, on_done, move |cancel, _| indent_regions(&snap, cancel));
                self.job = Some((state, job));
            }
        }
        Arc::clone(&self.regions)
    }
}

/// The lines folds hide, and the mapping between lines and visible lines.
#[derive(Clone, Debug)]
pub struct FoldMap {
    /// Sorted, disjoint, non-adjacent ranges of hidden lines.
    hidden: Vec<Range<usize>>,
    /// Hidden lines before each range (one more entry: the total).
    before: Vec<usize>,
}

impl Default for FoldMap {
    /// Hides nothing.
    fn default() -> Self {
        Self::new(&BTreeSet::new(), &Regions::default())
    }
}

impl FoldMap {
    /// The lines that the folded `headers` hide. Headers that start no
    /// block (any more) hide nothing.
    pub fn new(headers: &BTreeSet<usize>, regions: &Regions) -> Self {
        let mut hidden: Vec<Range<usize>> = Vec::new();
        for &h in headers {
            let Some(end) = regions.end_of(h) else {
                continue;
            };
            let r = h + 1..end + 1;
            match hidden.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => hidden.push(r),
            }
        }
        let mut before = Vec::with_capacity(hidden.len() + 1);
        let mut total = 0;
        before.push(0);
        for r in &hidden {
            total += r.len();
            before.push(total);
        }
        Self { hidden, before }
    }

    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty()
    }

    /// The hidden range holding `line`, if it is hidden.
    pub fn range_of(&self, line: usize) -> Option<Range<usize>> {
        let k = self.hidden.partition_point(|r| r.end <= line);
        self.hidden.get(k).filter(|r| r.start <= line).cloned()
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        self.range_of(line).is_some()
    }

    /// `line`, or the first line after the folded block hiding it.
    pub fn next_visible(&self, line: usize) -> usize {
        self.range_of(line).map_or(line, |r| r.end)
    }

    /// `line`, or the header of the folded block hiding it.
    pub fn prev_visible(&self, line: usize) -> usize {
        self.range_of(line).map_or(line, |r| r.start - 1)
    }

    /// How many visible lines come before `line` (a hidden line counts as
    /// its header).
    pub fn to_visible(&self, line: usize) -> usize {
        let line = self.prev_visible(line);
        let k = self.hidden.partition_point(|r| r.end <= line);
        line - self.before[k]
    }

    /// The line that is visible line number `v`.
    pub fn from_visible(&self, v: usize) -> usize {
        // The first hidden range that starts after visible line `v`.
        let (mut lo, mut hi) = (0, self.hidden.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.hidden[mid].start - self.before[mid] <= v {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        v + self.before[lo]
    }

    /// Visible lines in a document of `line_count` lines.
    pub fn visible_count(&self, line_count: usize) -> usize {
        let hidden: usize = self
            .hidden
            .iter()
            .map(|r| r.end.min(line_count).saturating_sub(r.start))
            .sum();
        line_count - hidden.min(line_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PieceTable;

    fn indent(text: &str) -> Vec<(usize, usize)> {
        let snap = PieceTable::from_bytes(text.as_bytes()).snapshot();
        let r = indent_regions(&snap, &AtomicBool::new(false)).unwrap();
        r.headers().map(|h| (h, r.end_of(h).unwrap())).collect()
    }

    #[test]
    fn default_map_hides_nothing() {
        let m = FoldMap::default();
        assert_eq!((m.to_visible(3), m.from_visible(3)), (3, 3));
        assert_eq!(m.visible_count(5), 5);
    }

    #[test]
    fn indentation_blocks_nest_and_skip_blank_lines() {
        let text = "def f():\n    a\n\n    if x:\n        b\n    c\n\nd\n";
        // f: lines 0-5 (the blank line 6 is not part of it); if: 3-4.
        assert_eq!(indent(text), [(0, 5), (3, 4)]);
        // Tabs count as 4 columns; CRLF works; no trailing newline.
        assert_eq!(indent("a\r\n\tb\r\n    c\r\nd"), [(0, 2)]);
        assert_eq!(indent("flat\ntext\n"), []);
        assert_eq!(indent(""), []);
    }

    #[test]
    fn regions_keep_the_longest_block_per_header() {
        let r = Regions::new(vec![(4, 6), (0, 9), (4, 8), (2, 2), (5, 6)]);
        assert_eq!(r.len(), 3);
        assert_eq!(r.end_of(4), Some(8));
        assert_eq!(r.end_of(2), None);
        assert_eq!(r.innermost(6), Some(5));
        assert_eq!(r.innermost(7), Some(4));
        assert_eq!(r.innermost(0), Some(0));
        assert_eq!(r.innermost(10), None);
        assert_eq!(r.containing(6), [5, 4, 0]);
    }

    #[test]
    fn fold_map_hides_and_maps_lines() {
        let regions = Regions::new(vec![(1, 3), (2, 3), (6, 9), (11, 12)]);
        // 2 is inside 1's block: it adds nothing.
        let map = FoldMap::new(&[1, 2, 6].into_iter().collect(), &regions);
        // Hidden: 2..4 and 7..10.
        assert!(!map.is_hidden(1) && map.is_hidden(2) && map.is_hidden(3) && !map.is_hidden(4));
        assert_eq!(map.next_visible(2), 4);
        assert_eq!(map.prev_visible(8), 6);
        assert_eq!(map.visible_count(13), 8);
        let visible: Vec<usize> = (0..8).map(|v| map.from_visible(v)).collect();
        assert_eq!(visible, [0, 1, 4, 5, 6, 10, 11, 12]);
        for (v, &l) in visible.iter().enumerate() {
            assert_eq!(map.to_visible(l), v);
        }
        // A hidden line counts as its header.
        assert_eq!(map.to_visible(8), map.to_visible(6));
        // Unknown headers hide nothing.
        assert!(FoldMap::new(&[0].into_iter().collect(), &regions).is_empty());
    }
}
