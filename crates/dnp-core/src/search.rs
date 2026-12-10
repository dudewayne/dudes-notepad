//! Search and replace.
//!
//! - [`Query`] turns what the user typed (Normal, Extended or Regex mode,
//!   match case, whole word) into a byte regex.
//! - Scanning works on a [`Snapshot`] in windows of a few MiB with overlap,
//!   so a multi-GB document is never copied whole. A match is found in full
//!   as long as it is at most [`MAX_MATCH`] bytes long.
//! - Every operation runs as a cancellable background [`Job`].

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

pub use regex::bytes::{Captures, Regex};

use crate::piece_table::Snapshot;
use crate::source::Source;

const WINDOW: usize = 8 * 1024 * 1024;
/// Longest match that is guaranteed to be found whole.
pub const MAX_MATCH: usize = 64 * 1024;
/// Bytes before a window that assertions like `^` and `\b` may look at.
const CONTEXT: usize = 4;
/// Longest preview line kept for a Find in Files hit.
const PREVIEW_MAX: usize = 240;

// ----- queries ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Plain text.
    #[default]
    Normal,
    /// Plain text with escapes: `\n \r \t \0 \\ \xHH`.
    Extended,
    /// Regular expression (Rust `regex` syntax).
    Regex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub mode: Mode,
    pub match_case: bool,
    pub whole_word: bool,
}

impl Query {
    /// Builds the regex. `^`/`$` match at line starts/ends (also before `\r\n`).
    pub fn compile(&self) -> Result<Regex, String> {
        if self.text.is_empty() {
            return Err("Nothing to search for".into());
        }
        let mut pattern = match self.mode {
            Mode::Normal => regex::escape(&self.text),
            Mode::Extended => escape_bytes(&unescape(&self.text)),
            Mode::Regex => self.text.clone(),
        };
        if self.whole_word {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        regex::bytes::RegexBuilder::new(&pattern)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .crlf(true)
            .size_limit(64 << 20)
            .build()
            .map_err(|e| match e {
                regex::Error::Syntax(msg) => msg
                    .lines()
                    .last()
                    .unwrap_or("invalid regex")
                    .trim()
                    .to_owned(),
                other => other.to_string(),
            })
    }

    /// How `replacement` is applied in this query's mode.
    pub fn template(&self, replacement: &str) -> Template {
        match self.mode {
            Mode::Normal => Template::Literal(replacement.as_bytes().to_vec()),
            Mode::Extended => Template::Literal(unescape(replacement)),
            Mode::Regex => Template::Expand(regex_replacement(replacement)),
        }
    }
}

/// A replacement string, ready to apply to a match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Template {
    Literal(Vec<u8>),
    /// `regex` expansion syntax: `$1`, `${name}`, `$$`.
    Expand(Vec<u8>),
}

impl Template {
    pub fn apply(&self, caps: &Captures<'_>, out: &mut Vec<u8>) {
        match self {
            Template::Literal(b) => out.extend_from_slice(b),
            Template::Expand(t) => caps.expand(t, out),
        }
    }
}

/// Decodes Extended-mode escapes. Unknown escapes stay as typed.
pub fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut b = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            continue;
        }
        match chars.next() {
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('0') => out.push(0),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = (0..2)
                    .filter_map(|_| chars.next_if(char::is_ascii_hexdigit))
                    .collect();
                match u8::from_str_radix(&hex, 16) {
                    Ok(b) if hex.len() == 2 => out.push(b),
                    _ => out.extend_from_slice(format!("\\x{hex}").as_bytes()),
                }
            }
            Some(other) => {
                out.push(b'\\');
                let mut b = [0; 4];
                out.extend_from_slice(other.encode_utf8(&mut b).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    out
}

/// A regex matching exactly `bytes` (which need not be UTF-8).
fn escape_bytes(bytes: &[u8]) -> String {
    let mut p = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        if b.is_ascii() {
            p.push_str(&regex::escape(&(b as char).to_string()));
        } else {
            p.push_str(&format!("(?-u:\\x{b:02X})"));
        }
    }
    p
}

/// Converts Notepad++-style replacement escapes (`\1`, `\n`, `\t`, `\\`) into
/// `regex` expansion syntax. `$1` / `${name}` work as well.
fn regex_replacement(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut b = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            continue;
        }
        match chars.next() {
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('\\') => out.push(b'\\'),
            Some(d @ '0'..='9') => out.extend_from_slice(format!("${{{d}}}").as_bytes()),
            Some(other) => {
                out.push(b'\\');
                let mut b = [0; 4];
                out.extend_from_slice(other.encode_utf8(&mut b).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    out
}

// ----- scanning --------------------------------------------------------------

/// Calls `f(start, captures)` for every match whose start lies in `starts`,
/// in order, until `f` returns false. Returns false if cancelled.
pub fn scan(
    snap: &Snapshot,
    re: &Regex,
    starts: Range<usize>,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
    mut f: impl FnMut(usize, &Captures<'_>) -> bool,
) -> bool {
    let len = snap.len();
    // A match may start at `len` itself (empty match at the very end).
    let starts = starts.start.min(len)..starts.end.min(len + 1);
    let mut buf = Vec::new();
    let mut win = starts.start;
    // End of the previous match, to skip overlaps and adjacent empty matches.
    let mut last_end: Option<usize> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let win_end = (win + WINDOW).min(starts.end);
        let ctx = win.saturating_sub(CONTEXT);
        let read_end = (win_end + MAX_MATCH + CONTEXT).min(len);
        buf.clear();
        snap.read(ctx..read_end, &mut buf);
        let mut at = last_end.filter(|&e| e > win).unwrap_or(win) - ctx;
        while at <= buf.len() {
            let Some(caps) = re.captures_at(&buf, at) else {
                break;
            };
            let m = caps.get(0).expect("group 0 always matches");
            let abs = ctx + m.start();
            if abs >= win_end {
                break;
            }
            if m.is_empty() && last_end == Some(abs) {
                at = m.end() + 1;
                continue;
            }
            if !f(abs, &caps) {
                return true;
            }
            last_end = Some(ctx + m.end());
            at = if m.is_empty() { m.end() + 1 } else { m.end() };
        }
        progress.store(win_end.min(len), Ordering::Relaxed);
        // From `ctx`: reading the context bytes paged the end of the
        // previous window back in (a whole large folio, up to 2 MiB).
        snap.release(ctx..win_end.min(len));
        if win_end >= starts.end {
            return true;
        }
        win = win_end;
    }
}

/// The first match at or after `from` (an empty match exactly at `from` is
/// skipped so repeated Find Next moves on), wrapping around if asked.
pub fn find_next(
    snap: &Snapshot,
    re: &Regex,
    from: usize,
    wrap: bool,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Option<Range<usize>> {
    let first_in = |starts: Range<usize>| {
        let mut found = None;
        scan(snap, re, starts, cancel, progress, |start, caps| {
            let m = caps.get(0).expect("group 0");
            if m.is_empty() && start == from {
                return true;
            }
            found = Some(start..start + m.len());
            false
        });
        found
    };
    first_in(from..snap.len() + 1).or_else(|| if wrap { first_in(0..from) } else { None })
}

/// The last match starting before `before`, wrapping around if asked.
pub fn find_prev(
    snap: &Snapshot,
    re: &Regex,
    before: usize,
    wrap: bool,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Option<Range<usize>> {
    let last_in = |range: Range<usize>| -> Option<Range<usize>> {
        // Walk windows backwards; the last match in the latest window wins.
        let mut end = range.end;
        while end > range.start {
            let start = end.saturating_sub(WINDOW).max(range.start);
            let mut found = None;
            let completed = scan(snap, re, start..end, cancel, progress, |s, caps| {
                let m = caps.get(0).expect("group 0");
                if !(m.is_empty() && s == before) {
                    found = Some(s..s + m.len());
                }
                true
            });
            if found.is_some() || !completed {
                return found;
            }
            end = start;
        }
        None
    };
    last_in(0..before).or_else(|| {
        if wrap {
            last_in(before..snap.len() + 1)
        } else {
            None
        }
    })
}

#[derive(Debug, Default)]
pub struct FindAll {
    /// Matches, up to the requested limit.
    pub hits: Vec<Range<usize>>,
    /// All matches, including those beyond the limit.
    pub total: usize,
    pub complete: bool,
}

pub fn find_all(
    snap: &Snapshot,
    re: &Regex,
    limit: usize,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> FindAll {
    let mut r = FindAll::default();
    r.complete = scan(snap, re, 0..snap.len() + 1, cancel, progress, |s, caps| {
        r.total += 1;
        if r.hits.len() < limit {
            r.hits.push(s..s + caps.get(0).expect("group 0").len());
        }
        true
    });
    r
}

/// Everything Replace All needs, computed off the UI thread and applied in
/// one step with [`crate::Document::replace_ranges`].
#[derive(Debug, Default)]
pub struct ReplacePlan {
    /// Sorted `(document range, range into repl)` pairs.
    pub edits: Vec<(Range<usize>, Range<usize>)>,
    pub repl: Vec<u8>,
}

/// `None` if cancelled.
pub fn plan_replace_all(
    snap: &Snapshot,
    re: &Regex,
    template: &Template,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Option<ReplacePlan> {
    let mut plan = ReplacePlan::default();
    let completed = scan(snap, re, 0..snap.len() + 1, cancel, progress, |s, caps| {
        let at = plan.repl.len();
        template.apply(caps, &mut plan.repl);
        plan.edits.push((
            s..s + caps.get(0).expect("group 0").len(),
            at..plan.repl.len(),
        ));
        true
    });
    completed.then_some(plan)
}

// ----- find in files ---------------------------------------------------------

#[derive(Clone, Debug)]
pub struct FilesQuery {
    pub dir: PathBuf,
    /// File name patterns separated by `;`, `,` or spaces; `!pat` excludes.
    /// Empty means all files.
    pub filters: String,
    /// Also look into folders whose name starts with a dot.
    pub hidden: bool,
}

#[derive(Clone, Debug)]
pub struct FileHit {
    pub path: PathBuf,
    pub range: Range<usize>,
    /// 0-based line number.
    pub line: usize,
    pub preview: String,
}

#[derive(Debug, Default)]
pub struct FilesResult {
    pub hits: Vec<FileHit>,
    pub total: usize,
    pub files_searched: usize,
    pub files_matched: usize,
    pub complete: bool,
}

/// Searches every matching file below `q.dir`. Binary files (a NUL byte in
/// the first 8 KiB) and symlinks are skipped. `progress` counts files.
pub fn find_in_files(
    q: &FilesQuery,
    re: &Regex,
    limit: usize,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> FilesResult {
    let (include, exclude) = parse_filters(&q.filters);
    let mut r = FilesResult::default();
    let mut dirs = vec![q.dir.clone()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        // Pushed in reverse so folders are visited in name order.
        for e in entries.iter().rev() {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if ft.is_dir() && (q.hidden || !name.starts_with('.')) {
                dirs.push(e.path());
            }
        }
        for e in &entries {
            if cancel.load(Ordering::Relaxed) {
                return r;
            }
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let wanted = (include.is_empty() || include.iter().any(|p| glob_match(p, &name)))
                && !exclude.iter().any(|p| glob_match(p, &name));
            if !ft.is_file() || !wanted {
                continue;
            }
            search_file(&e.path(), re, limit, &mut r);
            r.files_searched += 1;
            progress.store(r.files_searched, Ordering::Relaxed);
        }
    }
    r.complete = true;
    r
}

fn search_file(path: &Path, re: &Regex, limit: usize, r: &mut FilesResult) {
    let Ok(source) = Source::open(path) else {
        return;
    };
    let bytes = source.as_bytes();
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return;
    }
    let (mut line, mut counted_to) = (0, 0);
    let mut matched = false;
    for m in re.find_iter(bytes) {
        matched = true;
        r.total += 1;
        if r.hits.len() >= limit {
            continue;
        }
        line += memchr::memchr_iter(b'\n', &bytes[counted_to..m.start()]).count();
        counted_to = m.start();
        let ls = memchr::memrchr(b'\n', &bytes[..m.start()]).map_or(0, |i| i + 1);
        let le = memchr::memchr(b'\n', &bytes[m.start()..]).map_or(bytes.len(), |i| m.start() + i);
        let shown = &bytes[ls..le.min(ls + PREVIEW_MAX)];
        let preview = String::from_utf8_lossy(shown)
            .trim_end_matches('\r')
            .replace('\t', "    ");
        r.hits.push(FileHit {
            path: path.to_owned(),
            range: m.range(),
            line,
            preview,
        });
    }
    if matched {
        r.files_matched += 1;
    }
    source.release(0..bytes.len());
}

fn parse_filters(filters: &str) -> (Vec<String>, Vec<String>) {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for p in filters.split([';', ',', ' ']).filter(|p| !p.is_empty()) {
        match p.strip_prefix('!') {
            Some(x) if !x.is_empty() => exclude.push(x.to_owned()),
            Some(_) => {}
            None if p == "*" || p == "*.*" => {}
            None => include.push(p.to_owned()),
        }
    }
    (include, exclude)
}

/// `*` and `?` wildcards, case-sensitive, on a file name.
fn glob_match(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut star_n) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            star_n = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            star_n += 1;
            ni = star_n;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

// ----- background jobs -------------------------------------------------------

/// Outcome of polling a [`Job`].
pub enum JobStatus<T> {
    Running,
    Done(T),
    /// The worker thread panicked.
    Died,
}

/// Work running on its own thread, with progress and cancellation.
pub struct Job<T> {
    rx: mpsc::Receiver<T>,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    total: usize,
}

impl<T: Send + 'static> Job<T> {
    /// `total` is the progress value meaning 100% (0 if unknown).
    pub fn spawn(
        total: usize,
        on_done: impl FnOnce() + Send + 'static,
        work: impl FnOnce(&AtomicBool, &AtomicUsize) -> T + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicUsize::new(0));
        let (c, p) = (Arc::clone(&cancel), Arc::clone(&progress));
        std::thread::Builder::new()
            .name("dnp-search".into())
            .spawn(move || {
                let _ = tx.send(work(&c, &p));
                on_done();
            })
            .expect("failed to spawn search thread");
        Self {
            rx,
            cancel,
            progress,
            total,
        }
    }

    pub fn poll(&self) -> JobStatus<T> {
        match self.rx.try_recv() {
            Ok(v) => JobStatus::Done(v),
            Err(mpsc::TryRecvError::Empty) => JobStatus::Running,
            Err(mpsc::TryRecvError::Disconnected) => JobStatus::Died,
        }
    }

    /// Asks the worker to stop; it still reports what it found so far.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Fraction done, if the total is known.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| self.progress.load(Ordering::Relaxed) as f32 / self.total as f32)
    }

    /// Raw progress counter (e.g. files searched).
    pub fn units(&self) -> usize {
        self.progress.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::piece_table::PieceTable;

    fn q(text: &str, mode: Mode) -> Query {
        Query {
            text: text.into(),
            mode,
            match_case: true,
            whole_word: false,
        }
    }

    fn all(text: &str, query: &Query) -> Vec<Range<usize>> {
        let snap = PieceTable::from_bytes(text.as_bytes()).snapshot();
        let re = query.compile().unwrap();
        find_all(
            &snap,
            &re,
            usize::MAX,
            &AtomicBool::new(false),
            &AtomicUsize::new(0),
        )
        .hits
    }

    fn none() -> (AtomicBool, AtomicUsize) {
        (AtomicBool::new(false), AtomicUsize::new(0))
    }

    #[test]
    fn modes_and_options() {
        assert_eq!(all("a.b axb", &q("a.b", Mode::Normal)), vec![0..3]);
        assert_eq!(all("a.b axb", &q("a.b", Mode::Regex)), vec![0..3, 4..7]);
        assert_eq!(all("x\ty\nz", &q(r"\t", Mode::Extended)), vec![1..2]);
        assert!(all("x\ty", &q(r"\t", Mode::Normal)).is_empty());
        let mut ci = q("ab", Mode::Normal);
        ci.match_case = false;
        assert_eq!(all("AB ab", &ci), vec![0..2, 3..5]);
        let mut ww = q("cat", Mode::Normal);
        ww.whole_word = true;
        assert_eq!(all("cat concat cat.", &ww), vec![0..3, 11..14]);
        assert!(q("(", Mode::Regex).compile().is_err());
        assert!(q("", Mode::Normal).compile().is_err());
    }

    #[test]
    fn line_anchors_with_crlf() {
        assert_eq!(
            all("ab\r\ncd\nef", &q("^", Mode::Regex)),
            vec![0..0, 4..4, 7..7]
        );
        assert_eq!(all("ab\r\ncd", &q("b$", Mode::Regex)), vec![1..2]);
    }

    #[test]
    fn matches_across_window_and_piece_boundaries() {
        // Needle straddles the first window boundary.
        let mut text = vec![b'.'; WINDOW - 2];
        text.extend_from_slice(b"NEEDLE");
        text.extend(std::iter::repeat_n(b'.', 100));
        text.extend_from_slice(b"NEEDLE");
        let mut t = PieceTable::from_bytes(&text);
        t.insert(10, b"NEE");
        t.insert(13, b"DLE"); // separate piece
        let snap = t.snapshot();
        let re = q("NEEDLE", Mode::Normal).compile().unwrap();
        let (c, p) = none();
        let r = find_all(&snap, &re, usize::MAX, &c, &p);
        assert_eq!(
            r.hits,
            vec![10..16, WINDOW + 4..WINDOW + 10, WINDOW + 110..WINDOW + 116]
        );
        assert!(r.complete);
    }

    #[test]
    fn next_and_prev_wrap() {
        let snap = PieceTable::from_bytes(b"one two one two").snapshot();
        let re = q("two", Mode::Normal).compile().unwrap();
        let (c, p) = none();
        assert_eq!(find_next(&snap, &re, 0, true, &c, &p), Some(4..7));
        assert_eq!(find_next(&snap, &re, 7, true, &c, &p), Some(12..15));
        assert_eq!(find_next(&snap, &re, 15, true, &c, &p), Some(4..7));
        assert_eq!(find_next(&snap, &re, 15, false, &c, &p), None);
        assert_eq!(find_prev(&snap, &re, 12, true, &c, &p), Some(4..7));
        assert_eq!(find_prev(&snap, &re, 4, true, &c, &p), Some(12..15));
        assert_eq!(find_prev(&snap, &re, 4, false, &c, &p), None);
    }

    #[test]
    fn empty_matches_make_progress() {
        let snap = PieceTable::from_bytes(b"a\nb\nc").snapshot();
        let re = q("^", Mode::Regex).compile().unwrap();
        let (c, p) = none();
        assert_eq!(find_next(&snap, &re, 0, true, &c, &p), Some(2..2));
        assert_eq!(find_next(&snap, &re, 2, true, &c, &p), Some(4..4));
        assert_eq!(find_next(&snap, &re, 4, true, &c, &p), Some(0..0));
    }

    #[test]
    fn replace_all_plan_with_groups() {
        let mut t = PieceTable::from_bytes(b"key=1\nname=two\n");
        let query = q(r"^(\w+)=(\w+)$", Mode::Regex);
        let re = query.compile().unwrap();
        let template = query.template(r"\2: $1\t!");
        let (c, p) = none();
        let plan = plan_replace_all(&t.snapshot(), &re, &template, &c, &p).unwrap();
        t.replace_ranges(&plan.edits, &plan.repl);
        assert_eq!(t.slice(0..t.len()), b"1: key\t!\ntwo: name\t!\n");
    }

    #[test]
    fn replace_all_prefixing_lines() {
        let mut t = PieceTable::from_bytes(b"a\nb\n");
        let query = q("^", Mode::Regex);
        let plan = plan_replace_all(
            &t.snapshot(),
            &query.compile().unwrap(),
            &query.template("> "),
            &none().0,
            &none().1,
        )
        .unwrap();
        t.replace_ranges(&plan.edits, &plan.repl);
        assert_eq!(t.slice(0..t.len()), b"> a\n> b\n> ");
    }

    #[test]
    fn cancel_stops_scan() {
        let snap = PieceTable::from_bytes(&vec![b'x'; 3 * WINDOW]).snapshot();
        let re = q("x", Mode::Normal).compile().unwrap();
        let cancel = AtomicBool::new(true);
        let r = find_all(&snap, &re, 10, &cancel, &AtomicUsize::new(0));
        assert!(!r.complete);
    }

    #[test]
    fn globs_and_filters() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(!glob_match("*.rs", "main.rsx"));
        assert!(glob_match("ma?n.*", "main.rs"));
        assert!(glob_match("*", ""));
        let (inc, exc) = parse_filters("*.rs; *.toml !*.lock *.*");
        assert_eq!(inc, vec!["*.rs", "*.toml"]);
        assert_eq!(exc, vec!["*.lock"]);
    }

    #[test]
    fn files_search() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::write(d.join("a.txt"), "hello\nworld hello\n").unwrap();
        fs::write(d.join("b.rs"), "fn hello() {}\n").unwrap();
        fs::write(d.join("bin.dat"), b"hello\0\0").unwrap();
        fs::create_dir(d.join(".git")).unwrap();
        fs::write(d.join(".git/x.txt"), "hello").unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("sub/c.txt"), "\n\nsay hello").unwrap();
        let re = q("hello", Mode::Normal).compile().unwrap();
        let (c, p) = none();
        let fq = FilesQuery {
            dir: d.to_owned(),
            filters: "*.txt".into(),
            hidden: false,
        };
        let r = find_in_files(&fq, &re, 100, &c, &p);
        let got: Vec<_> = r
            .hits
            .iter()
            .map(|h| {
                (
                    h.path.strip_prefix(d).unwrap().display().to_string(),
                    h.line,
                    h.preview.clone(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("a.txt".into(), 0, "hello".into()),
                ("a.txt".into(), 1, "world hello".into()),
                ("sub/c.txt".into(), 2, "say hello".into()),
            ]
        );
        assert_eq!((r.files_searched, r.files_matched, r.total), (2, 2, 3));
        let all = FilesQuery {
            filters: String::new(),
            ..fq
        };
        assert_eq!(find_in_files(&all, &re, 100, &c, &p).files_matched, 3); // a, b, c; not bin, not .git
    }
}
