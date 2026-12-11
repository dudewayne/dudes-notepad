//! Syntax highlighting with tree-sitter.
//!
//! - [`detect`] picks a [`Lang`] from the file name or a `#!` line.
//! - A [`Syntax`] keeps the parse tree of one document. Parsing runs on a
//!   background thread and is incremental: changes logged by the document
//!   are applied to the old tree, so only the edited part is re-parsed.
//! - [`Syntax::spans`] runs the highlight query on just the visible byte
//!   range, so the cost per frame does not depend on the file size.
//! - Languages embedded in others (JavaScript in HTML, code blocks and
//!   inline markup in Markdown, macro bodies in Rust) are found with the
//!   grammar's injection query after each parse. Each region gets a tree
//!   of its own, parsed in the same background job, whose highlights are
//!   painted over the outer ones.
//!
//! Files over [`Lang::max_size`] are not highlighted at all.

use std::cmp::Reverse;
use std::ops::{ControlFlow, Range};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use dnp_core::folds::Regions;
use dnp_core::job::{Job, JobStatus};
pub use dnp_core::lines::Comment;
use dnp_core::piece_table::Snapshot;
use dnp_core::{Document, TextChange};
use tree_sitter::{
    InputEdit, Language, Node, ParseOptions, Parser, Point, Query, QueryCursor, StreamingIterator,
    Tree,
};

/// Larger documents are shown as plain text.
/// (A parse tree takes roughly 40-50 bytes of memory per byte of source.)
pub const MAX_SIZE: usize = 4 * 1024 * 1024;
/// Markdown parses far slower (about 0.4 s per MiB, edits included).
const MAX_SIZE_MARKDOWN: usize = 1024 * 1024;
/// Longest node text given to query predicates like `#match?`.
const MAX_PREDICATE_TEXT: usize = 64 * 1024;
/// How deep injections nest (Markdown → inline → HTML → JavaScript).
const MAX_DEPTH: u8 = 3;
/// Most embedded regions parsed per document.
const MAX_LAYERS: usize = 50_000;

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
    /// Markup: headings, emphasis, bold text and links.
    Heading,
    Emphasis,
    Strong,
    Link,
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
            ("text", "title") | ("markup", "heading") => Kind::Heading,
            ("text", "emphasis") | ("markup", "italic") => Kind::Emphasis,
            ("text", "strong") | ("markup", "strong") => Kind::Strong,
            ("text", "uri" | "reference") | ("markup", "link") => Kind::Link,
            ("text", "literal") | ("markup", "raw") => Kind::String,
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
    /// Query finding embedded languages ("" if none).
    injections: &'static str,
    max_size: usize,
    compiled_injections: OnceLock<Result<Option<Arc<Injections>>, String>>,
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

/// What a capture does to the text it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Paint {
    Skip,
    /// `@none`: undo outer colours (e.g. the contents of a code block).
    Clear,
    Set(Kind),
}

struct Highlights {
    query: Query,
    /// What each capture index paints.
    paints: Vec<Paint>,
}

struct Injections {
    query: Query,
    content: Option<u32>,
    language: Option<u32>,
    /// Per pattern: a language fixed by `#set! injection.language`.
    fixed: Vec<Option<&'static Lang>>,
    /// Per pattern: `#set! injection.combined` (all regions in one tree).
    combined: Vec<bool>,
}

impl Lang {
    /// How the language writes a comment (for Toggle Comment); `None` if it
    /// has none (JSON).
    pub fn comment(&self) -> Option<Comment> {
        let (start, end) = match self.name {
            "Bash" | "Python" | "TOML" | "YAML" => ("#", ""),
            "C" | "C++" | "Go" | "Java" | "JavaScript" | "Rust" | "TypeScript" | "TSX" => {
                ("//", "")
            }
            "CSS" => ("/*", "*/"),
            "HTML" | "XML" | "Markdown" => ("<!--", "-->"),
            _ => return None,
        };
        Some(Comment { start, end })
    }

    /// The language's keywords and other fixed words, for completion: the
    /// quoted words of its highlight queries ("fn", "while", "self"…).
    pub fn keywords(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for q in (self.queries)() {
            let mut rest = q;
            while let Some(a) = rest.find('"') {
                let after = &rest[a + 1..];
                let Some(b) = after.find('"') else { break };
                let w = &after[..b];
                if w.len() >= 2
                    && w.starts_with(|c: char| c.is_ascii_alphabetic())
                    && w.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    out.push(w);
                }
                rest = &after[b + 1..];
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Larger documents in this language are not highlighted.
    pub fn max_size(&self) -> usize {
        self.max_size
    }

    /// The compiled highlight query (compiled once, on first use).
    fn highlights(&self) -> Result<Arc<Highlights>, String> {
        self.compiled
            .get_or_init(|| {
                let source = (self.queries)().join("\n");
                let query = Query::new(&(self.language)(), &source).map_err(|e| e.to_string())?;
                let paints = query
                    .capture_names()
                    .iter()
                    .map(|&n| match Kind::from_capture(n) {
                        _ if n == "none" => Paint::Clear,
                        Some(k) => Paint::Set(k),
                        None => Paint::Skip,
                    })
                    .collect();
                Ok(Arc::new(Highlights { query, paints }))
            })
            .clone()
    }

    /// Whether an injection pattern combines regions into one tree: such
    /// layers are rebuilt from the whole document after each edit.
    fn has_combined(&self) -> Result<bool, String> {
        Ok(self
            .injections()?
            .is_some_and(|i| i.combined.iter().any(|&c| c)))
    }

    /// The compiled injection query, if the language has one.
    fn injections(&self) -> Result<Option<Arc<Injections>>, String> {
        self.compiled_injections
            .get_or_init(|| {
                if self.injections.is_empty() {
                    return Ok(None);
                }
                let query = Query::new(&(self.language)(), self.injections)
                    .map_err(|e| format!("{} injections: {e}", self.name))?;
                let n = query.pattern_count();
                let setting = |i: usize, key: &str| {
                    query
                        .property_settings(i)
                        .iter()
                        .find(|p| &*p.key == key)
                        .map(|p| p.value.as_deref().unwrap_or_default().to_owned())
                };
                let fixed = (0..n)
                    .map(|i| setting(i, "injection.language").and_then(|l| by_injection_name(&l)))
                    .collect();
                let combined = (0..n)
                    .map(|i| setting(i, "injection.combined").is_some())
                    .collect();
                Ok(Some(Arc::new(Injections {
                    content: query.capture_index_for_name("injection.content"),
                    language: query.capture_index_for_name("injection.language"),
                    fixed,
                    combined,
                    query,
                })))
            })
            .clone()
    }
}

macro_rules! lang {
    ($name:expr, [$($ext:expr),*], [$($file:expr),*], $language:expr, [$($query:expr),+]) => {
        lang!($name, [$($ext),*], [$($file),*], $language, [$($query),+], "")
    };
    ($name:expr, [$($ext:expr),*], [$($file:expr),*], $language:expr, [$($query:expr),+], $inj:expr) => {
        lang!($name, [$($ext),*], [$($file),*], $language, [$($query),+], $inj, MAX_SIZE)
    };
    ($name:expr, [$($ext:expr),*], [$($file:expr),*], $language:expr, [$($query:expr),+], $inj:expr, $max:expr) => {
        Lang {
            name: $name,
            extensions: &[$($ext),*],
            file_names: &[$($file),*],
            language: || $language.into(),
            queries: || vec![$($query),+],
            compiled: OnceLock::new(),
            injections: $inj,
            compiled_injections: OnceLock::new(),
            max_size: $max,
        }
    };
}

/// Every supported language, in menu order.
pub static LANGS: [Lang; 17] = [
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
        [tree_sitter_html::HIGHLIGHTS_QUERY],
        tree_sitter_html::INJECTIONS_QUERY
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
        ],
        tree_sitter_javascript::INJECTIONS_QUERY
    ),
    lang!(
        "JSON",
        ["json", "jsonc", "geojson", "webmanifest"],
        [".prettierrc", ".eslintrc"],
        tree_sitter_json::LANGUAGE,
        [tree_sitter_json::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Markdown",
        ["md", "markdown", "mdown", "mkd", "mkdn"],
        [],
        tree_sitter_md::LANGUAGE,
        [tree_sitter_md::HIGHLIGHT_QUERY_BLOCK],
        tree_sitter_md::INJECTION_QUERY_BLOCK,
        MAX_SIZE_MARKDOWN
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
        [tree_sitter_rust::HIGHLIGHTS_QUERY],
        tree_sitter_rust::INJECTIONS_QUERY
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

/// Inline Markdown (emphasis, links, code spans) inside Markdown blocks;
/// only ever embedded, so not in the menu.
static MARKDOWN_INLINE: Lang = lang!(
    "Markdown inline",
    [],
    [],
    tree_sitter_md::INLINE_LANGUAGE,
    [tree_sitter_md::HIGHLIGHT_QUERY_INLINE],
    tree_sitter_md::INJECTION_QUERY_INLINE
);

pub fn by_name(name: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|l| l.name == name)
}

/// A language by name or file extension, ignoring case: `rust`, `rs`,
/// `C++`, `cpp`, `.py` (for `dnp --lang`).
pub fn lookup(name: &str) -> Option<&'static Lang> {
    let n = name.trim().trim_start_matches('.').to_ascii_lowercase();
    LANGS
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(&n) || l.extensions.contains(&n.as_str()))
}

/// The names of all languages, for `dnp --help`.
pub fn names() -> impl Iterator<Item = &'static str> {
    LANGS.iter().map(|l| l.name)
}

/// The language an injection asks for: a name from a query, or the info
/// string of a Markdown code block (```` ```py ````).
fn by_injection_name(name: &str) -> Option<&'static Lang> {
    let name = name.trim().to_ascii_lowercase();
    let canonical = match name.as_str() {
        "markdown_inline" => return Some(&MARKDOWN_INLINE),
        "js" | "javascript" | "jsx" | "node" | "mjs" | "cjs" => "JavaScript",
        "ts" | "typescript" => "TypeScript",
        "py" | "python" | "python3" => "Python",
        "rs" | "rust" => "Rust",
        "sh" | "bash" | "shell" | "zsh" | "ksh" => "Bash",
        "c++" | "cpp" | "cxx" | "cc" | "hpp" => "C++",
        "golang" | "go" => "Go",
        "yml" | "yaml" => "YAML",
        "md" | "markdown" => "Markdown",
        "htm" | "html" | "xhtml" => "HTML",
        "svg" | "xml" => "XML",
        "jsonc" | "json" => "JSON",
        other => {
            return LANGS
                .iter()
                .find(|l| l.name.eq_ignore_ascii_case(other) || l.extensions.contains(&other));
        }
    };
    by_name(canonical)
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

/// An embedded language's own tree, over one region of the document (or
/// several, for a combined injection).
#[derive(Clone)]
struct Layer {
    lang: &'static Lang,
    depth: u8,
    /// Bytes the layer covers, kept in step with edits until re-parsed.
    range: Range<usize>,
    /// Shared with the parse job, so starting one copies no trees.
    tree: Arc<Mutex<LayerTree>>,
}

struct LayerTree {
    tree: Tree,
    /// How much of the edit log the tree has applied: edits reach a tree
    /// only when it is painted or reused, not on every keystroke.
    seen: usize,
}

impl LayerTree {
    fn new(tree: Tree) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self { tree, seen: 0 }))
    }

    fn catch_up(&mut self, log: &[InputEdit]) {
        for edit in &log[self.seen.min(log.len())..] {
            self.tree.edit(edit);
        }
        self.seen = log.len();
    }
}

impl Layer {
    fn lock(&self) -> std::sync::MutexGuard<'_, LayerTree> {
        self.tree
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What a parse job hands back: the main tree and the embedded ones.
struct Parsed {
    tree: Tree,
    /// Sorted by `range.start`.
    layers: Vec<Layer>,
    /// How many layers were parsed anew (the rest were kept).
    fresh: usize,
    /// Blocks that can fold, from the main tree.
    folds: Regions,
}

/// Moves `r` along with an edit (exact outside the edit, approximate in it).
fn shift(r: &mut Range<usize>, e: &InputEdit) {
    let moved = |at: usize| {
        if at >= e.old_end_byte {
            at - e.old_end_byte + e.new_end_byte
        } else {
            at.min(e.new_end_byte)
        }
    };
    if r.end <= e.start_byte {
        return;
    }
    if r.start >= e.start_byte {
        r.start = moved(r.start);
    }
    r.end = moved(r.end).max(r.start);
}

/// The parse tree of one document, kept up to date in the background.
pub struct Syntax {
    lang: &'static Lang,
    /// Matches the current text, possibly via edits not yet re-parsed.
    tree: Option<Tree>,
    layers: Vec<Layer>,
    /// Bytes edited since `layers` were parsed: layers elsewhere are kept.
    touched: Vec<Range<usize>>,
    /// Edits since `layers` were parsed (see [`Layer::seen`]).
    edit_log: Vec<InputEdit>,
    /// Layers parsed anew by the last job.
    fresh: usize,
    /// The longest single-region layer, to bound the search in `spans`.
    longest_layer: usize,
    job: Option<Job<Result<Parsed, String>>>,
    /// Edits made after the running job took its snapshot.
    since_job: Vec<InputEdit>,
    dirty: bool,
    error: Option<String>,
    /// Bumped whenever `tree` changes; part of the span cache key.
    generation: u64,
    /// Blocks that can fold, from the last finished parse.
    folds: Option<Arc<Regions>>,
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
            layers: Vec::new(),
            touched: Vec::new(),
            edit_log: Vec::new(),
            fresh: 0,
            longest_layer: 0,
            job: None,
            since_job: Vec::new(),
            dirty: true,
            error: None,
            generation: 0,
            folds: None,
            cache: None,
            cursor,
        }
    }

    pub fn lang(&self) -> &'static Lang {
        self.lang
    }

    /// Blocks that can fold, once the first parse finished. Edits since
    /// the last parse may have moved them a little until the next one.
    pub fn folds(&self) -> Option<Arc<Regions>> {
        self.folds.clone()
    }

    pub fn is_parsing(&self) -> bool {
        self.job.is_some()
    }

    /// Why highlighting is unavailable (query or parse failure), if it is.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn apply_edit(&mut self, edit: &InputEdit) {
        if let Some(tree) = &mut self.tree {
            tree.edit(edit);
            self.generation += 1;
        }
        for layer in &mut self.layers {
            shift(&mut layer.range, edit);
        }
        self.edit_log.push(*edit);
        for r in &mut self.touched {
            shift(r, edit);
        }
        self.touched.push(edit.start_byte..edit.new_end_byte);
    }

    /// Absorbs the document's changes, picks up a finished parse and starts
    /// the next one when needed. Cheap; call every frame. `on_done` runs on
    /// the worker thread when a parse finishes (e.g. to request a repaint).
    pub fn update(&mut self, doc: &mut Document, on_done: impl FnOnce() + Send + 'static) {
        for change in doc.take_changes() {
            let edit = input_edit(&change);
            self.apply_edit(&edit);
            if self.job.is_some() {
                self.since_job.push(edit);
            } else {
                self.dirty = true;
            }
        }
        if let Some(job) = &self.job {
            match job.poll() {
                JobStatus::Running => {}
                JobStatus::Done(Ok(parsed)) => {
                    self.tree = Some(parsed.tree);
                    self.layers = parsed.layers;
                    self.fresh = parsed.fresh;
                    self.folds = Some(Arc::new(parsed.folds));
                    // Only edits made since the job started count now.
                    self.touched.clear();
                    self.edit_log.clear();
                    let edits = std::mem::take(&mut self.since_job);
                    for edit in &edits {
                        self.apply_edit(edit);
                        self.dirty = true;
                    }
                    self.longest_layer =
                        self.layers.iter().map(|l| l.range.len()).max().unwrap_or(0);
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
            let old_layers = self.layers.clone(); // cheap: trees are shared
            let log = self.edit_log.clone();
            let touched = merged(std::mem::take(&mut self.touched));
            let snap = doc.snapshot();
            self.job = Some(Job::spawn(0, on_done, move |cancel, _| {
                let reuse = Reuse {
                    layers: &old_layers,
                    touched: &touched,
                    log: &log,
                    budget: std::cell::Cell::new(MAX_LAYERS),
                    fresh: std::cell::Cell::new(0),
                };
                parse(lang, &snap, old.as_ref(), &reuse, cancel)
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
        let len = doc.len();
        let range = range.start.min(len)..range.end.min(len);
        let spans: Arc<[Span]> = match (&self.tree, self.lang.highlights()) {
            (Some(tree), Ok(hl)) if !range.is_empty() => {
                let mut paints = vec![None; range.len()];
                paint(&mut self.cursor, tree, &hl, doc, range.clone(), &mut paints);
                // Layers overlapping the range: they start before its end,
                // and no earlier than the longest layer allows.
                let from = range.start.saturating_sub(self.longest_layer);
                let first = self.layers.partition_point(|l| l.range.start < from);
                let last = self.layers.partition_point(|l| l.range.start < range.end);
                let mut visible: Vec<&Layer> = self.layers[first..last]
                    .iter()
                    .filter(|l| l.range.end > range.start)
                    .collect();
                visible.sort_by_key(|l| l.depth); // inner languages paint last
                for layer in visible {
                    if let Ok(hl) = layer.lang.highlights() {
                        let r = range.start.max(layer.range.start)..range.end.min(layer.range.end);
                        let at = r.start - range.start;
                        let mut lt = layer.lock();
                        lt.catch_up(&self.edit_log);
                        paint(
                            &mut self.cursor,
                            &lt.tree,
                            &hl,
                            doc,
                            r.clone(),
                            &mut paints[at..at + r.len()],
                        );
                    }
                }
                to_spans(&paints, range.start).into()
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

/// Parses with `parser` over `ranges` only (all of it if empty).
fn parse_ranges(
    parser: &mut Parser,
    lang: &Lang,
    snap: &Snapshot,
    ranges: &[tree_sitter::Range],
    old: Option<&Tree>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Tree, String> {
    parser
        .set_language(&(lang.language)())
        .map_err(|e| e.to_string())?;
    parser
        .set_included_ranges(ranges)
        .map_err(|_| "bad injection ranges".to_owned())?;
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

/// Sorts and joins overlapping or adjacent ranges.
fn merged(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// The layers of the previous parse, and what was edited since.
struct Reuse<'a> {
    /// Sorted by `range.start`.
    layers: &'a [Layer],
    /// Sorted, disjoint.
    touched: &'a [Range<usize>],
    /// Edits the old layers' trees may not have applied yet.
    log: &'a [InputEdit],
    /// How many more layers may be added.
    budget: std::cell::Cell<usize>,
    /// Layers parsed anew.
    fresh: std::cell::Cell<usize>,
}

impl Reuse<'_> {
    /// Whether an edit touched `r` (or its edges).
    fn touches(&self, r: &Range<usize>) -> bool {
        let i = self.touched.partition_point(|t| t.end < r.start);
        self.touched.get(i).is_some_and(|t| t.start <= r.end)
    }

    /// The old layer for this region, if it can be kept as it is.
    fn find(&self, lang: &Lang, depth: u8, span: &Range<usize>) -> Option<&Layer> {
        if self.touches(span) {
            return None;
        }
        let i = self.layers.partition_point(|l| l.range.start < span.start);
        self.layers[i..]
            .iter()
            .take_while(|l| l.range.start == span.start)
            .find(|l| l.lang == lang && l.depth == depth && l.range == *span)
    }

    /// An old layer, brought up to date, for the new result (which starts
    /// a new edit log).
    fn keep(&self, layer: &Layer) -> Layer {
        let mut lt = layer.lock();
        lt.catch_up(self.log);
        Layer {
            tree: LayerTree::new(lt.tree.clone()),
            range: layer.range.clone(),
            ..*layer
        }
    }

    /// Takes one layer from the budget; false once it is spent.
    fn spend(&self) -> bool {
        let left = self.budget.get();
        self.budget.set(left.saturating_sub(1));
        left > 0
    }

    /// Old layers nested in `span` below `depth`.
    fn nested(&self, depth: u8, span: &Range<usize>) -> impl Iterator<Item = &Layer> {
        let i = self.layers.partition_point(|l| l.range.start < span.start);
        self.layers[i..]
            .iter()
            .take_while(move |l| l.range.start < span.end)
            .filter(move |l| l.depth > depth && l.range.end <= span.end)
    }
}

fn parse(
    lang: &'static Lang,
    snap: &Snapshot,
    old: Option<&Tree>,
    reuse: &Reuse,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Parsed, String> {
    // Compile the query here, off the UI thread, before it is first needed.
    lang.highlights()?;
    let mut parser = Parser::new();
    let tree = parse_ranges(&mut parser, lang, snap, &[], old, cancel)?;
    let mut layers = Vec::new();
    // After an edit, only look for embedded regions where the text or the
    // tree changed; everywhere else the old layers stay as they are.
    let dirty = old.map(|old| {
        let mut d: Vec<Range<usize>> = reuse.touched.to_vec();
        d.extend(old.changed_ranges(&tree).map(|r| r.start_byte..r.end_byte));
        merged(d)
    });
    match dirty {
        Some(dirty) if dirty.len() <= MAX_DIRTY && !lang.has_combined()? => {
            let mut regions = Vec::new();
            for d in &dirty {
                // One byte either side, to catch regions ending at the edit.
                let r = d.start.saturating_sub(1)..d.end + 1;
                regions.extend(find_regions(lang, &tree, 1, Some(r), snap, cancel)?);
            }
            regions.sort_by_key(|(l, r)| (r[0].start_byte, r[0].end_byte, *l as *const Lang));
            regions.dedup_by(|b, a| b.0 == a.0 && bytes(&b.1[0]) == bytes(&a.1[0]));
            let mut blocked = dirty;
            blocked.extend(regions.iter().map(|(_, r)| bytes(&r[0])));
            let blocked = merged(blocked);
            layers.extend(
                reuse
                    .layers
                    .iter()
                    .filter(|l| !overlaps(&blocked, &l.range))
                    .map(|l| reuse.keep(l)),
            );
            // The regions found replace the layers dropped here.
            let dropped = reuse.layers.len() - layers.len();
            reuse
                .budget
                .set(MAX_LAYERS.saturating_sub(layers.len()) + dropped);
            build_layers(&mut parser, regions, 1, snap, reuse, cancel, &mut layers)?;
        }
        _ => inject(
            &mut parser,
            lang,
            &tree,
            1,
            snap,
            reuse,
            cancel,
            &mut layers,
        )?,
    }
    layers.sort_by_key(|l| l.range.start);
    let folds = fold_regions(&tree, cancel)?;
    Ok(Parsed {
        tree,
        layers,
        fresh: reuse.fresh.get(),
        folds,
    })
}

/// Blocks that can fold: every named node spanning lines, the root aside
/// (functions, blocks, classes, elements, Markdown sections…).
fn fold_regions(tree: &Tree, cancel: &std::sync::atomic::AtomicBool) -> Result<Regions, String> {
    let mut pairs = Vec::new();
    let mut c = tree.walk();
    let mut seen = 0u32;
    'walk: loop {
        let node = c.node();
        let start = node.start_position().row;
        let e = node.end_position();
        // A node ending at the start of a line (with its line break) ends
        // on the line before.
        let end = if e.column == 0 {
            e.row.saturating_sub(1)
        } else {
            e.row
        };
        if end > start && node.is_named() && c.depth() > 0 {
            pairs.push((start, end));
        }
        // Only nodes spanning lines can hold nodes that do.
        if end > start && c.goto_first_child() {
            continue;
        }
        loop {
            if c.goto_next_sibling() {
                break;
            }
            if !c.goto_parent() {
                break 'walk;
            }
        }
        seen += 1;
        if seen.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) {
            return Err("parsing was cancelled".to_owned());
        }
    }
    Ok(Regions::new(pairs))
}

fn bytes(r: &tree_sitter::Range) -> Range<usize> {
    r.start_byte..r.end_byte
}

/// More separate edits than this since the last parse: look everywhere.
const MAX_DIRTY: usize = 1000;

/// Whether `r` overlaps or touches one of the sorted, disjoint `ranges`.
fn overlaps(ranges: &[Range<usize>], r: &Range<usize>) -> bool {
    let i = ranges.partition_point(|t| t.end < r.start);
    ranges.get(i).is_some_and(|t| t.start <= r.end)
}

/// An embedded region: its language and byte ranges (one, unless combined).
type Region = (&'static Lang, Vec<tree_sitter::Range>);

/// Finds the languages embedded in `tree` (of `lang`) and parses each,
/// recursing into those up to [`MAX_DEPTH`]. Regions no edit touched keep
/// their old trees, nested ones included.
#[allow(clippy::too_many_arguments)]
fn inject(
    parser: &mut Parser,
    lang: &'static Lang,
    tree: &Tree,
    depth: u8,
    snap: &Snapshot,
    reuse: &Reuse,
    cancel: &std::sync::atomic::AtomicBool,
    out: &mut Vec<Layer>,
) -> Result<(), String> {
    let regions = find_regions(lang, tree, depth, None, snap, cancel)?;
    build_layers(parser, regions, depth, snap, reuse, cancel, out)
}

/// Runs `lang`'s injection query over `tree` (within `within`, if given).
fn find_regions(
    lang: &'static Lang,
    tree: &Tree,
    depth: u8,
    within: Option<Range<usize>>,
    snap: &Snapshot,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<Region>, String> {
    let Some(inj) = lang.injections()? else {
        return Ok(Vec::new());
    };
    if depth > MAX_DEPTH {
        return Ok(Vec::new());
    }
    let text = |node: Node| {
        let r = node.byte_range();
        let mut v = Vec::new();
        snap.read(r.start..r.end.min(r.start + MAX_PREDICATE_TEXT), &mut v);
        std::iter::once(v)
    };
    // Each region on its own, unless the pattern says to combine them.
    let mut single: Vec<Region> = Vec::new();
    let mut combined: Vec<Region> = Vec::new();
    let mut cursor = QueryCursor::new();
    if let Some(r) = within {
        cursor.set_byte_range(r);
    }
    let mut matches = cursor.matches(&inj.query, tree.root_node(), text);
    while let Some(m) = matches.next() {
        if cancel.load(Ordering::Relaxed) {
            return Err("parsing was cancelled".into());
        }
        let named = m
            .captures()
            .iter()
            .find(|c| Some(c.index) == inj.language)
            .and_then(|c| {
                let mut v = Vec::new();
                snap.read(c.node.byte_range(), &mut v);
                by_injection_name(std::str::from_utf8(&v).ok()?)
            });
        let Some(target) = named.or(inj.fixed[m.pattern_index]) else {
            continue;
        };
        // Rust macros hold Rust; their own macros need not be parsed again.
        if target == lang && depth > 1 {
            continue;
        }
        for c in m.captures().iter().filter(|c| Some(c.index) == inj.content) {
            let r = c.node.range();
            if r.start_byte >= r.end_byte {
                continue;
            }
            if inj.combined[m.pattern_index] {
                match combined.iter_mut().find(|(l, _)| *l == target) {
                    Some((_, ranges)) => ranges.push(r),
                    None => combined.push((target, vec![r])),
                }
            } else {
                single.push((target, vec![r]));
            }
        }
    }
    combined.extend(single);
    Ok(combined)
}

/// Parses each region (or keeps its old layer) and what is embedded in it.
fn build_layers(
    parser: &mut Parser,
    regions: Vec<Region>,
    depth: u8,
    snap: &Snapshot,
    reuse: &Reuse,
    cancel: &std::sync::atomic::AtomicBool,
    out: &mut Vec<Layer>,
) -> Result<(), String> {
    for (target, mut ranges) in regions {
        if !reuse.spend() {
            break;
        }
        ranges.sort_by_key(|r| r.start_byte);
        ranges.dedup_by(|b, a| b.start_byte < a.end_byte); // drop overlaps
        let span = ranges[0].start_byte..ranges[ranges.len() - 1].end_byte;
        if ranges.len() == 1
            && let Some(old) = reuse.find(target, depth, &span)
        {
            out.push(reuse.keep(old));
            out.extend(reuse.nested(depth, &span).map(|l| reuse.keep(l)));
            continue;
        }
        reuse.fresh.set(reuse.fresh.get() + 1);
        let tree = parse_ranges(parser, target, snap, &ranges, None, cancel)?;
        inject(parser, target, &tree, depth + 1, snap, reuse, cancel, out)?;
        out.push(Layer {
            lang: target,
            depth,
            range: span,
            tree: LayerTree::new(tree),
        });
    }
    Ok(())
}

/// Paints the captures of `tree` within `range` into `out` (one entry per
/// byte of the range). Outer nodes first, inner ones over them; for the
/// same range the earliest pattern wins, as in tree-sitter's highlighter.
fn paint(
    cursor: &mut QueryCursor,
    tree: &Tree,
    hl: &Highlights,
    doc: &Document,
    range: Range<usize>,
    out: &mut [Option<Kind>],
) {
    let len = doc.len();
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
        let paint = hl.paints[cap.index as usize];
        if paint != Paint::Skip {
            let r = cap.node.byte_range();
            let r = r.start.max(range.start)..r.end.min(range.end);
            if !r.is_empty() {
                found.push((r, m.pattern_index, paint));
            }
        }
    }
    found.sort_by_key(|(r, p, _)| (r.start, Reverse(r.end), Reverse(*p)));
    for (r, _, paint) in found {
        let kind = match paint {
            Paint::Set(k) => Some(k),
            _ => None,
        };
        out[r.start - range.start..r.end - range.start].fill(kind);
    }
}

/// Merges per-byte kinds into spans.
fn to_spans(paints: &[Option<Kind>], start: usize) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for (i, k) in paints.iter().enumerate() {
        let Some(kind) = *k else { continue };
        let at = start + i;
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
        for l in LANGS.iter().chain([&MARKDOWN_INLINE]) {
            let hl = l.highlights().unwrap_or_else(|e| panic!("{}: {e}", l.name));
            assert!(
                hl.paints.iter().any(|p| matches!(p, Paint::Set(_))),
                "{} maps no captures",
                l.name
            );
            l.injections().unwrap_or_else(|e| panic!("{e}"));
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
        assert_eq!(name("README.md", ""), Some("Markdown"));
        assert_eq!(name("script", "#!/usr/bin/env python3"), Some("Python"));
        assert_eq!(name("run", "#!/bin/sh -e"), Some("Bash"));
        assert_eq!(
            detect(None, b"#!/usr/bin/env -S node --x"),
            by_name("JavaScript")
        );
        assert_eq!(detect(None, b"plain"), None);
    }

    #[test]
    fn every_language_but_json_has_a_comment_syntax() {
        for l in &LANGS {
            assert_eq!(l.comment().is_none(), l.name == "JSON", "{}", l.name);
        }
        assert_eq!(by_name("Rust").unwrap().comment().unwrap().start, "//");
        assert_eq!(by_name("CSS").unwrap().comment().unwrap().end, "*/");
    }

    #[test]
    fn keywords_come_from_the_queries() {
        let k = by_name("Rust").unwrap().keywords();
        for w in ["fn", "while", "impl", "struct"] {
            assert!(k.contains(&w), "{w}");
        }
        assert!(!k.iter().any(|w| w.contains(['^', '[', ' '])));
    }

    #[test]
    fn syntax_folds_cover_blocks() {
        let src = "fn main() {\n    if x {\n        y();\n    }\n}\n\nstruct S;\n";
        let mut d = doc(src);
        let mut s = Syntax::new(by_name("Rust").unwrap(), &mut d);
        settle(&mut s, &mut d);
        let f = s.folds().unwrap();
        // The function (0-4) and the if (1-3); "struct S;" is one line.
        assert_eq!(f.end_of(0), Some(4));
        assert_eq!(f.end_of(1), Some(3));
        assert_eq!(f.end_of(6), None);
        // Markdown sections end before the next heading.
        let mut d = doc("# A\ntext\n\n# B\nmore\n");
        let mut s = Syntax::new(by_name("Markdown").unwrap(), &mut d);
        settle(&mut s, &mut d);
        let f = s.folds().unwrap();
        assert_eq!(f.end_of(0), Some(2));
        assert_eq!(f.end_of(3), Some(4));
    }

    #[test]
    fn languages_are_found_by_name_or_extension() {
        let name = |s: &str| lookup(s).map(|l| l.name);
        assert_eq!(name("rust"), Some("Rust"));
        assert_eq!(name("RS"), Some("Rust"));
        assert_eq!(name(".py"), Some("Python"));
        assert_eq!(name("c++"), Some("C++"));
        assert_eq!(name("cpp"), Some("C++"));
        assert_eq!(name("Markdown"), Some("Markdown"));
        assert_eq!(name("cobol"), None);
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

    fn has(k: &[(String, Kind)], text: &str, kind: Kind) -> bool {
        k.contains(&(text.into(), kind))
    }

    #[test]
    fn markdown_blocks_inline_and_code() {
        let text = "# Title here\n\nSome *soft* and **bold** with `code` and [a link](https://x.org).\n\n```rust\nfn main() {}\n```\n\nA stray * here\n\nnot *emphasis* across\n";
        let mut d = doc(text);
        let mut s = Syntax::new(by_name("Markdown").unwrap(), &mut d);
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(has(&k, "Title here", Kind::Heading), "{k:?}");
        assert!(has(&k, "soft", Kind::Emphasis), "{k:?}");
        assert!(has(&k, "bold", Kind::Strong), "{k:?}");
        assert!(has(&k, "https://x.org", Kind::Link), "{k:?}");
        // The code block is Rust inside, not one "literal" blob.
        assert!(has(&k, "fn", Kind::Keyword), "{k:?}");
        assert!(has(&k, "main", Kind::Function), "{k:?}");
        // A lone "*" does not run into the next paragraph.
        let at = text.find("not *").unwrap();
        assert!(
            s.spans(&d, at..at + 4)
                .iter()
                .all(|sp| sp.kind != Kind::Emphasis),
            "{k:?}"
        );
    }

    #[test]
    fn html_script_and_style() {
        let mut d = doc(
            "<p>hi</p>\n<script>let n = 42; // js</script>\n<style>a { color: red; }</style>\n",
        );
        let mut s = Syntax::new(by_name("HTML").unwrap(), &mut d);
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(has(&k, "let", Kind::Keyword), "{k:?}");
        assert!(has(&k, "42", Kind::Number), "{k:?}");
        assert!(has(&k, "// js", Kind::Comment), "{k:?}");
        assert!(k.iter().any(|(t, _)| t.contains("color")), "{k:?}");
        // Editing keeps the injected spans in place until re-parsed.
        d.replace(0..0, b"<!-- x -->\n");
        s.update(&mut d, || {});
        settle(&mut s, &mut d);
        let k = kinds_of(&mut s, &d);
        assert!(has(&k, "let", Kind::Keyword), "{k:?}");
    }

    #[test]
    fn markdown_edit_reparses_only_what_changed() {
        let mut d = doc("one *a* two\n\nthree four\n\nfive *b* six\n");
        let mut s = Syntax::new(by_name("Markdown").unwrap(), &mut d);
        settle(&mut s, &mut d);
        assert_eq!(s.fresh, 3);
        let at = 13 + 6; // "three |four"
        d.replace(at..at, b"*new* ");
        settle(&mut s, &mut d);
        // Only the edited paragraph was parsed again.
        assert_eq!(s.fresh, 1);
        let k = kinds_of(&mut s, &d);
        assert!(has(&k, "new", Kind::Emphasis), "{k:?}");
        assert!(has(&k, "a", Kind::Emphasis), "{k:?}");
        assert!(has(&k, "b", Kind::Emphasis), "{k:?}");
        // The last paragraph moved by 6 bytes, and its tree with it.
        let last = s.layers.iter().find(|l| l.range.start == 31).unwrap();
        assert_eq!(last.lock().tree.root_node().start_byte(), 31);
    }

    #[test]
    fn injection_names() {
        assert_eq!(by_injection_name("py"), by_name("Python"));
        assert_eq!(by_injection_name(" TSX "), by_name("TSX"));
        assert_eq!(by_injection_name("toml"), by_name("TOML"));
        assert_eq!(by_injection_name("brainfuck"), None);
    }

    /// Run with `cargo test --release -p dnp-syntax -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing, not a check"]
    fn large_markdown_timing() {
        let block = "## Section\n\nSome *text* with `code` and a [link](http://x).\n\n```rust\nfn f() -> u32 { 42 }\n```\n\n- item one\n- item two\n\n";
        let text = block.repeat(MAX_SIZE_MARKDOWN / block.len() - 1);
        let mut d = doc(&text);
        let mut s = Syntax::new(by_name("Markdown").unwrap(), &mut d);
        let t = Instant::now();
        settle(&mut s, &mut d);
        let full = t.elapsed();
        d.replace(10..10, b"x");
        let t = Instant::now();
        settle(&mut s, &mut d);
        let edit = t.elapsed();
        s.spans(&d, 1_000_000..1_004_000);
        let t = Instant::now();
        let n = s.spans(&d, 2_000_000..2_004_000).len();
        println!(
            "{} KiB, {} layers: first parse {full:?}, after an edit {edit:?}, spans for one screen {:?} ({n})",
            text.len() / 1024,
            s.layers.len(),
            t.elapsed()
        );
    }

    #[test]
    #[ignore = "timing, not a check"]
    fn large_rust_timing() {
        let block = "fn f(x: u32) -> Vec<u32> {\n    println!(\"x = {}\", x + 1);\n    assert_eq!(x, 2, \"msg\");\n    vec![x, 1, 2]\n}\n\n";
        let text = block.repeat(MAX_SIZE / block.len() - 1);
        let mut d = doc(&text);
        let mut s = Syntax::new(by_name("Rust").unwrap(), &mut d);
        let t = Instant::now();
        settle(&mut s, &mut d);
        let full = t.elapsed();
        d.replace(10..10, b"x");
        let t = Instant::now();
        s.update(&mut d, || {});
        let ui = t.elapsed();
        settle(&mut s, &mut d);
        println!(
            "Rust {} KiB, {} layers: first parse {full:?}, after an edit {:?} (UI thread {ui:?}), {} parsed again",
            text.len() / 1024,
            s.layers.len(),
            t.elapsed(),
            s.fresh
        );
    }
}
