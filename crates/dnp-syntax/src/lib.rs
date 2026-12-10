//! Syntax highlighting with tree-sitter.
//!
//! - [`detect`] picks a [`Lang`] from the file name or a `#!` line.
//! - A [`Syntax`] keeps the parse tree of one document. Parsing runs on a
//!   background thread and is incremental: changes logged by the document
//!   are applied to the old tree, so only the edited part is re-parsed.
//! - [`Syntax::spans`] runs the highlight query on just the visible byte
//!   range, so the cost per frame does not depend on the file size.
//!
//! Files over [`MAX_SIZE`] are not highlighted at all.

use std::cmp::Reverse;
use std::ops::{ControlFlow, Range};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use dnp_core::job::{Job, JobStatus};
use dnp_core::piece_table::Snapshot;
use dnp_core::{Document, TextChange};
use tree_sitter::{
    InputEdit, Language, Node, ParseOptions, Parser, Point, Query, QueryCursor, StreamingIterator,
    Tree,
};

/// Larger documents are shown as plain text.
/// (A parse tree takes roughly 40-50 bytes of memory per byte of source.)
pub const MAX_SIZE: usize = 4 * 1024 * 1024;
/// Longest node text given to query predicates like `#match?`.
const MAX_PREDICATE_TEXT: usize = 64 * 1024;

/// What a highlighted span is; the GUI maps each kind to a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Keyword,
    String,
    Escape,
    Comment,
    Number,
    Constant,
    Function,
    Type,
    Property,
    Operator,
    Punctuation,
    Tag,
    Attribute,
    Builtin,
}

impl Kind {
    /// Maps a tree-sitter capture name (`function.method`, `string.special`…).
    fn from_capture(name: &str) -> Option<Kind> {
        let mut parts = name.split('.');
        let head = parts.next().unwrap_or_default();
        let sub = parts.next().unwrap_or_default();
        Some(match (head, sub) {
            ("comment", _) => Kind::Comment,
            ("string", "escape") | ("escape", _) => Kind::Escape,
            ("string", _) | ("character", _) => Kind::String,
            (
                "keyword" | "conditional" | "repeat" | "include" | "exception" | "storageclass",
                _,
            ) => Kind::Keyword,
            ("number" | "float" | "boolean", _) => Kind::Number,
            ("constant", "numeric") => Kind::Number,
            ("constant", "builtin") | ("variable", "builtin") => Kind::Builtin,
            ("constant" | "label", _) => Kind::Constant,
            ("function" | "method", _) => Kind::Function,
            // Mostly capitalised names (Rust enum variants, tuple structs).
            ("type" | "module" | "namespace" | "constructor", _) => Kind::Type,
            ("property" | "field", _) | ("variable", "member") => Kind::Property,
            ("operator", _) => Kind::Operator,
            ("punctuation", _) | ("delimiter", _) => Kind::Punctuation,
            ("tag", _) => Kind::Tag,
            ("attribute", _) => Kind::Attribute,
            _ => return None,
        })
    }
}

/// A highlighted byte range of the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

// ----- languages -------------------------------------------------------------

pub struct Lang {
    pub name: &'static str,
    extensions: &'static [&'static str],
    file_names: &'static [&'static str],
    language: fn() -> Language,
    /// Highlight queries, most specific first.
    queries: fn() -> Vec<&'static str>,
    compiled: OnceLock<Result<Arc<Highlights>, String>>,
}

impl std::fmt::Debug for Lang {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

impl PartialEq for Lang {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

struct Highlights {
    query: Query,
    /// Kind of each capture index.
    kinds: Vec<Option<Kind>>,
}

impl Lang {
    /// The compiled highlight query (compiled once, on first use).
    fn highlights(&self) -> Result<Arc<Highlights>, String> {
        self.compiled
            .get_or_init(|| {
                let source = (self.queries)().join("\n");
                let query = Query::new(&(self.language)(), &source).map_err(|e| e.to_string())?;
                let kinds = query
                    .capture_names()
                    .iter()
                    .map(|n| Kind::from_capture(n))
                    .collect();
                Ok(Arc::new(Highlights { query, kinds }))
            })
            .clone()
    }
}

macro_rules! lang {
    ($name:expr, [$($ext:expr),*], [$($file:expr),*], $language:expr, [$($query:expr),+]) => {
        Lang {
            name: $name,
            extensions: &[$($ext),*],
            file_names: &[$($file),*],
            language: || $language.into(),
            queries: || vec![$($query),+],
            compiled: OnceLock::new(),
        }
    };
}

/// Every supported language, in menu order.
pub static LANGS: [Lang; 16] = [
    lang!(
        "Bash",
        ["sh", "bash", "ksh"],
        [
            ".bashrc",
            ".bash_profile",
            ".bash_aliases",
            ".profile",
            "PKGBUILD"
        ],
        tree_sitter_bash::LANGUAGE,
        [tree_sitter_bash::HIGHLIGHT_QUERY]
    ),
    lang!(
        "C",
        ["c", "h"],
        [],
        tree_sitter_c::LANGUAGE,
        [tree_sitter_c::HIGHLIGHT_QUERY]
    ),
    lang!(
        "C++",
        [
            "cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++", "ipp", "tpp"
        ],
        [],
        tree_sitter_cpp::LANGUAGE,
        [
            tree_sitter_cpp::HIGHLIGHT_QUERY,
            tree_sitter_c::HIGHLIGHT_QUERY
        ]
    ),
    lang!(
        "CSS",
        ["css"],
        [],
        tree_sitter_css::LANGUAGE,
        [tree_sitter_css::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Go",
        ["go"],
        [],
        tree_sitter_go::LANGUAGE,
        [tree_sitter_go::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "HTML",
        ["html", "htm", "xhtml"],
        [],
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Java",
        ["java"],
        [],
        tree_sitter_java::LANGUAGE,
        [tree_sitter_java::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "JavaScript",
        ["js", "mjs", "cjs", "jsx"],
        [],
        tree_sitter_javascript::LANGUAGE,
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
        ]
    ),
    lang!(
        "JSON",
        ["json", "jsonc", "geojson", "webmanifest"],
        [".prettierrc", ".eslintrc"],
        tree_sitter_json::LANGUAGE,
        [tree_sitter_json::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Python",
        ["py", "pyw", "pyi"],
        [],
        tree_sitter_python::LANGUAGE,
        [tree_sitter_python::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Rust",
        ["rs"],
        [],
        tree_sitter_rust::LANGUAGE,
        [tree_sitter_rust::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "TOML",
        ["toml"],
        ["Cargo.lock", "Pipfile"],
        tree_sitter_toml_ng::LANGUAGE,
        [tree_sitter_toml_ng::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "TypeScript",
        ["ts", "mts", "cts"],
        [],
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        [
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            tree_sitter_javascript::HIGHLIGHT_QUERY
        ]
    ),
    lang!(
        "TSX",
        ["tsx"],
        [],
        tree_sitter_typescript::LANGUAGE_TSX,
        [
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
        ]
    ),
    lang!(
        "XML",
        [
            "xml", "svg", "xsd", "xsl", "xslt", "plist", "csproj", "props"
        ],
        [],
        tree_sitter_xml::LANGUAGE_XML,
        [tree_sitter_xml::XML_HIGHLIGHT_QUERY]
    ),
    lang!(
        "YAML",
        ["yml", "yaml"],
        [],
        tree_sitter_yaml::LANGUAGE,
        [tree_sitter_yaml::HIGHLIGHTS_QUERY]
    ),
];

pub fn by_name(name: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|l| l.name == name)
}

/// Picks a language from the file name, else from a `#!` first line.
pub fn detect(path: Option<&Path>, first_line: &[u8]) -> Option<&'static Lang> {
    if let Some(path) = path {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if let Some(l) = LANGS.iter().find(|l| l.file_names.contains(&name)) {
            return Some(l);
        }
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let ext = ext.to_ascii_lowercase();
            if let Some(l) = LANGS.iter().find(|l| l.extensions.contains(&ext.as_str())) {
                return Some(l);
            }
        }
    }
    let line = first_line.strip_prefix(b"#!")?;
    let line = String::from_utf8_lossy(line);
    let interpreter = line
        .split_whitespace()
        .find(|w| !w.ends_with("/env") && !w.starts_with('-'))?
        .rsplit('/')
        .next()?;
    let name = match interpreter.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
        "sh" | "bash" | "dash" | "ksh" => "Bash",
        "python" => "Python",
        "node" | "nodejs" | "deno" | "bun" => "JavaScript",
        _ => return None,
    };
    by_name(name)
}

// ----- per-document state ----------------------------------------------------

fn point((row, column): (usize, usize)) -> Point {
    Point { row, column }
}

fn input_edit(c: &TextChange) -> InputEdit {
    InputEdit {
        start_byte: c.start,
        old_end_byte: c.old_end,
        new_end_byte: c.new_end,
        start_position: point(c.start_pos),
        old_end_position: point(c.old_end_pos),
        new_end_position: point(c.new_end_pos),
    }
}

/// The parse tree of one document, kept up to date in the background.
pub struct Syntax {
    lang: &'static Lang,
    /// Matches the current text, possibly via edits not yet re-parsed.
    tree: Option<Tree>,
    job: Option<Job<Result<Tree, String>>>,
    /// Edits made after the running job took its snapshot.
    since_job: Vec<InputEdit>,
    dirty: bool,
    error: Option<String>,
    /// Bumped whenever `tree` changes; part of the span cache key.
    generation: u64,
    cache: Option<(u64, Range<usize>, Arc<[Span]>)>,
    cursor: QueryCursor,
}

impl Syntax {
    /// Highlighting for `doc` in `lang`. Starts logging the doc's changes.
    pub fn new(lang: &'static Lang, doc: &mut Document) -> Self {
        doc.take_changes();
        doc.track_changes(true);
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(256);
        Self {
            lang,
            tree: None,
            job: None,
            since_job: Vec::new(),
            dirty: true,
            error: None,
            generation: 0,
            cache: None,
            cursor,
        }
    }

    pub fn lang(&self) -> &'static Lang {
        self.lang
    }

    pub fn is_parsing(&self) -> bool {
        self.job.is_some()
    }

    /// Why highlighting is unavailable (query or parse failure), if it is.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Absorbs the document's changes, picks up a finished parse and starts
    /// the next one when needed. Cheap; call every frame. `on_done` runs on
    /// the worker thread when a parse finishes (e.g. to request a repaint).
    pub fn update(&mut self, doc: &mut Document, on_done: impl FnOnce() + Send + 'static) {
        for change in doc.take_changes() {
            let edit = input_edit(&change);
            if let Some(tree) = &mut self.tree {
                tree.edit(&edit);
                self.generation += 1;
            }
            if self.job.is_some() {
                self.since_job.push(edit);
            } else {
                self.dirty = true;
            }
        }
        if let Some(job) = &self.job {
            match job.poll() {
                JobStatus::Running => {}
                JobStatus::Done(Ok(mut tree)) => {
                    for edit in self.since_job.drain(..) {
                        tree.edit(&edit);
                        self.dirty = true;
                    }
                    self.tree = Some(tree);
                    self.generation += 1;
                    self.job = None;
                }
                JobStatus::Done(Err(e)) => {
                    self.error = Some(e);
                    self.job = None;
                }
                JobStatus::Died => {
                    self.error = Some("parser crashed".into());
                    self.job = None;
                }
            }
        }
        if self.dirty && self.job.is_none() && self.error.is_none() {
            self.dirty = false;
            self.since_job.clear();
            let lang = self.lang;
            let old = self.tree.clone();
            let snap = doc.snapshot();
            self.job = Some(Job::spawn(0, on_done, move |cancel, _| {
                parse(lang, &snap, old.as_ref(), cancel)
            }));
        }
    }

    /// Highlighted spans within `range` (sorted, non-overlapping). Empty
    /// until the first parse finished.
    pub fn spans(&mut self, doc: &Document, range: Range<usize>) -> Arc<[Span]> {
        if let Some((generation, r, spans)) = &self.cache
            && *generation == self.generation
            && *r == range
        {
            return Arc::clone(spans);
        }
        let spans: Arc<[Span]> = match (&self.tree, self.lang.highlights()) {
            (Some(tree), Ok(hl)) => {
                query_spans(&mut self.cursor, tree, &hl, doc, range.clone()).into()
            }
            _ => Arc::new([]),
        };
        self.cache = Some((self.generation, range, Arc::clone(&spans)));
        spans
    }
}

impl Drop for Syntax {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}

fn parse(
    lang: &Lang,
    snap: &Snapshot,
    old: Option<&Tree>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Tree, String> {
    // Compile the query here, off the UI thread, before it is first needed.
    lang.highlights()?;
    let mut parser = Parser::new();
    parser
        .set_language(&(lang.language)())
        .map_err(|e| e.to_string())?;
    let mut progress = |_: &tree_sitter::ParseState| {
        if cancel.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut progress);
    parser
        .parse_with_options(&mut |byte, _| snap.chunk_at(byte), old, Some(options))
        .ok_or_else(|| "parsing was cancelled".to_owned())
}

fn query_spans(
    cursor: &mut QueryCursor,
    tree: &Tree,
    hl: &Highlights,
    doc: &Document,
    range: Range<usize>,
) -> Vec<Span> {
    let len = doc.len();
    let range = range.start.min(len)..range.end.min(len);
    if range.is_empty() {
        return Vec::new();
    }
    cursor.set_byte_range(range.clone());
    let text = |node: Node| {
        let r = node.byte_range();
        let end = r.end.min(len).min(r.start + MAX_PREDICATE_TEXT);
        std::iter::once(doc.slice(r.start.min(end)..end))
    };
    let mut found = Vec::new();
    let mut captures = cursor.captures(&hl.query, tree.root_node(), text);
    while let Some((m, i)) = captures.next() {
        let cap = m.captures()[*i];
        if let Some(kind) = hl.kinds[cap.index as usize] {
            let r = cap.node.byte_range();
            let r = r.start.max(range.start)..r.end.min(range.end);
            if !r.is_empty() {
                found.push((r, m.pattern_index, kind));
            }
        }
    }
    // Paint outer spans first and inner ones over them; for the same range
    // the earliest pattern wins, as in tree-sitter's own highlighter.
    found.sort_by_key(|(r, p, _)| (r.start, Reverse(r.end), Reverse(*p)));
    let mut kinds: Vec<Option<Kind>> = vec![None; range.len()];
    for (r, _, kind) in found {
        kinds[r.start - range.start..r.end - range.start].fill(Some(kind));
    }
    let mut spans: Vec<Span> = Vec::new();
    for (i, k) in kinds.into_iter().enumerate() {
        let Some(kind) = k else { continue };
        let at = range.start + i;
        match spans.last_mut() {
            Some(s) if s.kind == kind && s.range.end == at => s.range.end += 1,
            _ => spans.push(Span {
                range: at..at + 1,
                kind,
            }),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnp_core::source::Source;
    use std::time::{Duration, Instant};

    fn doc(text: &str) -> Document {
        let mut d =
            Document::from_source(None, Source::from_bytes(text.as_bytes().to_vec()), || {});
        let t = Instant::now();
        while !d.is_ready() {
            assert!(t.elapsed() < Duration::from_secs(5));
            d.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        d
    }

    /// Updates until the parse in flight (if any) is done.
    fn settle(s: &mut Syntax, d: &mut Document) {
        let t = Instant::now();
        s.update(d, || {});
        while s.is_parsing() {
            assert!(t.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
            s.update(d, || {});
        }
    }

    fn kinds_of(s: &mut Syntax, d: &Document) -> Vec<(String, Kind)> {
        let text = d.slice(0..d.len());
        s.spans(d, 0..d.len())
            .iter()
            .map(|sp| {
                (
                    String::from_utf8_lossy(&text[sp.range.clone()]).into_owned(),
                    sp.kind,
                )
            })
            .collect()
    }

    #[test]
    fn every_query_compiles() {
        for l in &LANGS {
            let hl = l.highlights().unwrap_or_else(|e| panic!("{}: {e}", l.name));
            assert!(
                hl.kinds.iter().any(Option::is_some),
                "{} maps no captures",
                l.name
            );
            Parser::new().set_language(&(l.language)()).unwrap();
        }
    }

    #[test]
    fn detection() {
        let name =
            |p: &str, first: &str| detect(Some(Path::new(p)), first.as_bytes()).map(|l| l.name);
        assert_eq!(name("src/main.rs", ""), Some("Rust"));
        assert_eq!(name("a/B.CPP", ""), Some("C++"));
        assert_eq!(name("Cargo.lock", ""), Some("TOML"));
        assert_eq!(name("/home/x/.bashrc", ""), Some("Bash"));
        assert_eq!(name("notes.txt", ""), None);
        assert_eq!(name("script", "#!/usr/bin/env python3"), Some("Python"));
        assert_eq!(name("run", "#!/bin/sh -e"), Some("Bash"));
        assert_eq!(
            detect(None, b"#!/usr/bin/env -S node --x"),
            by_name("JavaScript")
        );
        assert_eq!(detect(None, b"plain"), None);
    }

    #[test]
    fn highlights_rust() {
        let mut d = doc("fn main() {\n    let s = \"hi\\n\"; // note\n    s.len()\n}\n");
        let mut s = Syntax::new(by_name("Rust").unwrap(), &mut d);
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(k.contains(&("fn".into(), Kind::Keyword)), "{k:?}");
        assert!(k.contains(&("main".into(), Kind::Function)), "{k:?}");
        assert!(k.contains(&("\\n".into(), Kind::Escape)), "{k:?}");
        assert!(k.contains(&("// note".into(), Kind::Comment)), "{k:?}");
        // Only the requested range is returned.
        let line2 = 12..d.line_range(1).unwrap().end;
        assert!(
            s.spans(&d, line2.clone())
                .iter()
                .all(|sp| sp.range.start >= line2.start && sp.range.end <= line2.end)
        );
    }

    #[test]
    fn follows_edits_incrementally() {
        let mut d = doc("let x = 1;\n");
        let mut s = Syntax::new(by_name("JavaScript").unwrap(), &mut d);
        settle(&mut s, &mut d);
        // Turn the line into a comment, then type a string after it.
        d.replace(0..0, b"// ");
        d.replace(d.len()..d.len(), b"'str'");
        // Before the re-parse lands, the old tree is shifted, not stale.
        s.update(&mut d, || {});
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(
            k.contains(&("// let x = 1;".into(), Kind::Comment)),
            "{k:?}"
        );
        assert!(k.contains(&("'str'".into(), Kind::String)), "{k:?}");
        d.undo();
        d.undo();
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(k.contains(&("let".into(), Kind::Keyword)), "{k:?}");
    }

    #[test]
    fn capture_names_map_to_kinds() {
        assert_eq!(
            Kind::from_capture("function.method.call"),
            Some(Kind::Function)
        );
        assert_eq!(Kind::from_capture("string.special.key"), Some(Kind::String));
        assert_eq!(Kind::from_capture("constant.builtin"), Some(Kind::Builtin));
        assert_eq!(Kind::from_capture("variable"), None);
        assert_eq!(
            Kind::from_capture("punctuation.bracket"),
            Some(Kind::Punctuation)
        );
    }
}
