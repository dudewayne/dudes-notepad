//! The text editor widget.
//!
//! Scrolling is tracked as an integer top line (plus a horizontal pixel
//! offset), never as a pixel position over the whole document, so it stays
//! exact for files with hundreds of millions of lines. Each frame only the
//! visible lines are read from the document, laid out and painted.

use crate::i18n::tr;
use std::ops::Range;
use std::sync::Arc;

use crate::appearance::Shade;
use crate::settings::{ColorItem, ColorOverrides};
use crate::shortcuts::{Command, Shortcuts};
use dnp_core::brackets::{Brace, brace_at};
use dnp_core::folds::{FoldMap, Regions};
use dnp_core::lines::{self, Comment, LineOp, Outcome};
use dnp_core::search::Regex;
use dnp_core::words::{WordList, is_word_byte};
use dnp_core::{Document, StateId};
use dnp_syntax::{Kind, Span, Syntax};

mod column;
pub use column::Block;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Event, EventFilter, FontId, Galley, Key, Modifiers, Pos2,
    Rect, Sense, Stroke, TextStyle, Ui, Vec2, pos2, text::CCursor, vec2,
};

/// Longest slice of a single line that gets laid out. Keeps one huge line
/// (minified JSON, binary junk) from freezing the frame.
/// TODO: lay out long lines in windows around the viewport instead.
const MAX_LINE_BYTES: usize = 16 * 1024;
const TAB_WIDTH: usize = 4;
/// Background of search matches visible on screen.
const SCROLLBAR_W: f32 = 12.0;
const TEXT_PAD: f32 = 4.0;
/// Largest selection copied to the clipboard.
const MAX_COPY_BYTES: usize = 256 * 1024 * 1024;

/// Per-document view state: cursor, selection, scroll position.
pub struct EditorState {
    /// Byte offset of the cursor.
    pub cursor: usize,
    /// Other end of the selection (equals `cursor` when nothing is selected).
    pub anchor: usize,
    top_line: usize,
    /// First visible screen row within `top_line` (word wrap).
    top_sub: usize,
    scroll_x: f32,
    wheel_accum: f32,
    /// x position kept while moving up/down through shorter lines.
    desired_x: Option<f32>,
    selecting: bool,
    /// Pointer offset inside a scrollbar thumb while dragging it.
    thumb_grab: Option<f32>,
    hthumb_grab: Option<f32>,
    /// Widest visible line last frame, for the horizontal scrollbar.
    content_w: f32,
    /// Scroll position to apply once the document is indexed (session restore).
    pending_top: Option<usize>,
    /// A 1-based (line, column) to put the cursor on once the document is
    /// indexed (`dnp --line`).
    pending_goto: Option<(usize, usize)>,
    want_focus: bool,
    /// Message for the status bar (e.g. why an edit was refused).
    pub notice: Option<String>,
    /// Scroll the cursor into view (centred) once the document is ready.
    reveal: bool,
    /// Column (rectangular) selection; the plain cursor then sits on its
    /// active corner.
    pub block: Option<Block>,
    /// Plain drags and Shift+arrows make column selections (for desktops
    /// where Alt+drag moves windows).
    pub column_mode: bool,
    /// Wrap long lines at the window edge (set by the app).
    pub word_wrap: bool,
    /// Search → Mark: matches of this pattern are marked (set by the app's
    /// Mark All, cleared by Clear All Marks).
    pub mark: Option<Regex>,
    /// Show spaces and tabs as dots and arrows (set by the app).
    pub show_whitespace: bool,
    /// Show line endings as CR / LF marks (set by the app).
    pub show_eol: bool,
    /// How the file's language writes comments, for Ctrl+Q (set by the
    /// app); `None` for plain text and JSON.
    pub comment: Option<Comment>,
    /// A line command from the menu, applied next frame.
    pending_lines: Option<LineOp>,
    /// Blocks that can fold (set by the app: from the syntax tree, or from
    /// indentation).
    pub fold_regions: Arc<Regions>,
    /// The hidden lines for (text state, fold revision, regions).
    fold_cache: Option<((StateId, u64, usize), Arc<FoldMap>)>,
    /// Fold revision last seen: a change means the user folded something.
    fold_rev_seen: u64,
    /// A fold command from the menu, applied next frame.
    pending_fold: Option<FoldOp>,
    /// Words to complete from (set by the app), and whether completion
    /// pops up while typing.
    pub words: Arc<WordList>,
    pub auto_complete: bool,
    /// The completion list shown under the cursor.
    popup: Option<Popup>,
    /// The shortcuts in use (set by the app).
    pub shortcuts: Shortcuts,
    /// Which view of a split window this is in (0 left, 1 right; set by the
    /// app). Each view's editor has its own keyboard focus.
    pub pane: u8,
    /// Wrap width used last frame (for macro playback), if wrapping.
    wrap_width: Option<f32>,
    /// Colours chosen in Preferences for the current theme (set by the app).
    pub colors: ColorOverrides,
    /// The theme in use, for the default and syntax colours (set by the app).
    pub shade: Shade,
    /// Highlight other occurrences of a selected whole word (set by the app).
    pub smart_highlight: bool,
    /// The selected word and its compiled pattern, kept between frames.
    word_pattern: Option<(Vec<u8>, Regex)>,
    /// Brace matching for (document state, cursor), kept until either
    /// changes, so the search runs once and not every frame.
    brace: Option<((StateId, usize), Option<Brace>)>,
    /// Events from outside the editor (toolbar Cut/Copy), handled next frame.
    queued: Vec<Event>,
    /// Pass in which the context menu asked for the clipboard: its Paste
    /// event may come before the editor has its focus back.
    paste_requested: Option<u64>,
    /// The web address the context menu was opened on.
    link: Option<String>,
    block_drag: bool,
    /// While recording a macro: the keyboard and clipboard events handled.
    pub recorder: Option<Vec<Event>>,
    /// Visible rows last frame (for PageUp/Down during macro playback).
    rows: usize,
    /// Text size factor (1.0 = normal), set by the app.
    pub zoom: f32,
    /// Ctrl+wheel steps for the app to apply (+ zooms in).
    pub zoom_request: i32,
    zoom_accum: f32,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            cursor: 0,
            anchor: 0,
            top_line: 0,
            top_sub: 0,
            scroll_x: 0.0,
            wheel_accum: 0.0,
            desired_x: None,
            selecting: false,
            thumb_grab: None,
            hthumb_grab: None,
            content_w: 0.0,
            pending_top: None,
            pending_goto: None,
            want_focus: true,
            notice: None,
            reveal: false,
            block: None,
            column_mode: false,
            word_wrap: false,
            mark: None,
            show_whitespace: false,
            show_eol: false,
            comment: None,
            pending_lines: None,
            fold_regions: Arc::default(),
            fold_cache: None,
            fold_rev_seen: 0,
            pending_fold: None,
            shortcuts: Shortcuts::default(),
            pane: 0,
            words: Arc::default(),
            auto_complete: true,
            popup: None,
            wrap_width: None,
            colors: ColorOverrides::new(),
            shade: Shade::default(),
            smart_highlight: true,
            word_pattern: None,
            brace: None,
            queued: Vec::new(),
            paste_requested: None,
            link: None,
            block_drag: false,
            recorder: None,
            rows: 1,
            zoom: 1.0,
            zoom_request: 0,
            zoom_accum: 0.0,
        }
    }
}

impl EditorState {
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Forgets a wish for keyboard focus (for the view that does not have
    /// it, so showing it does not take the focus away).
    pub fn no_focus(&mut self) {
        self.want_focus = false;
    }

    pub fn focus(&mut self) {
        self.want_focus = true;
    }

    /// Puts the cursor and scroll position back (session restore). The
    /// scroll position applies once the document is fully indexed.
    pub fn restore(&mut self, cursor: usize, top_line: usize) {
        self.cursor = cursor;
        self.anchor = cursor;
        self.pending_top = Some(top_line);
    }

    /// Puts the cursor on 1-based `line` and `column` (a character count;
    /// a tab is one) as soon as the document is indexed.
    pub fn go_to(&mut self, line: usize, column: usize) {
        self.pending_goto = Some((line.max(1), column.max(1)));
    }

    /// Selects `range` (cursor at its end) and scrolls it into view.
    pub fn select(&mut self, range: Range<usize>) {
        self.block = None;
        self.anchor = range.start;
        self.cursor = range.end;
        self.desired_x = None;
        self.reveal = true;
    }

    /// Applies a fold command next frame (for the menu).
    pub fn queue_fold_command(&mut self, op: FoldOp) {
        self.pending_fold = Some(op);
        self.want_focus = true;
    }

    /// Applies a line command next frame (for the menu).
    pub fn queue_line_command(&mut self, op: LineOp) {
        self.pending_lines = Some(op);
        self.want_focus = true;
    }

    /// Handles `ev` next frame as if typed (for the toolbar).
    pub fn queue_event(&mut self, ev: Event) {
        self.queued.push(ev);
        self.want_focus = true;
    }

    /// The app asked for the clipboard: accept the Paste event that brings
    /// it even before the editor has the keyboard again.
    pub fn expect_paste(&mut self, ctx: &egui::Context) {
        self.paste_requested = Some(ctx.cumulative_pass_nr());
        self.want_focus = true;
        ctx.request_repaint();
    }

    /// `(lines, columns)` of the column selection, if there is one.
    pub fn block_size(&self) -> Option<(usize, usize)> {
        self.block.map(|b| b.size())
    }

    /// First visible line.
    pub fn top_line(&self) -> usize {
        self.pending_top.unwrap_or(self.top_line)
    }

    /// First visible screen row, as (line, row within the line).
    fn top(&self) -> (usize, usize) {
        (self.top_line, self.top_sub)
    }

    fn set_top(&mut self, (line, sub): (usize, usize)) {
        self.top_line = line;
        self.top_sub = sub;
    }

    fn set_cursor(&mut self, pos: usize, extend: bool) {
        self.block = None;
        self.cursor = pos;
        if !extend {
            self.anchor = pos;
        }
    }
}

/// The editor's colours: the theme's, with the ones chosen in Preferences.
#[derive(Clone, Copy)]
pub struct Palette {
    pub text: Color32,
    /// `None`: selected text keeps its own (syntax) colour.
    pub selected_text: Option<Color32>,
    pub background: Color32,
    pub selection: Color32,
    pub current_line: Color32,
    pub search_match: Color32,
    pub mark: Color32,
    pub word_match: Color32,
    pub brace_match: Color32,
    pub bad_brace: Color32,
    pub line_number: Color32,
    pub cursor: Color32,
    /// The cursor while the editor does not have the keyboard.
    pub cursor_unfocused: Color32,
    pub bookmark: Color32,
    /// Whitespace and line ending symbols.
    pub symbols: Color32,
    pub gutter: Color32,
}

impl Palette {
    pub fn new(v: &egui::Visuals, chosen: &ColorOverrides, shade: Shade) -> Self {
        let get = |item: ColorItem| {
            chosen
                .get(item.key())
                .map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a))
        };
        // Default highlight colours (RGBA): light, dark, Dark Light.
        let pick = |item, [r, g, b, a]: [u8; 4], d: [u8; 4], dl: [u8; 4]| {
            let [r, g, b, a] = match shade {
                Shade::Light => [r, g, b, a],
                Shade::Dark => d,
                Shade::DarkLight => dl,
            };
            get(item).unwrap_or(Color32::from_rgba_unmultiplied(r, g, b, a))
        };
        let text = get(ColorItem::Text).unwrap_or(v.text_color());
        let background = get(ColorItem::Background).unwrap_or(v.extreme_bg_color);
        let cursor = get(ColorItem::Cursor);
        Self {
            text,
            selected_text: get(ColorItem::SelectedText),
            background,
            selection: get(ColorItem::Selection).unwrap_or(v.selection.bg_fill),
            // Solid shades: egui's faint_bg_color is a see-through tint that
            // shows the black window background in light mode.
            current_line: get(ColorItem::CurrentLine)
                .unwrap_or(background.lerp_to_gamma(text, 0.07)),
            // Search hits: amber on dark, yellow marker on light backgrounds.
            search_match: pick(
                ColorItem::SearchMatch,
                [255, 215, 0, 140],
                [160, 125, 0, 90],
                [200, 160, 20, 105],
            ),
            mark: pick(
                ColorItem::Mark,
                [190, 110, 255, 105],
                [150, 80, 220, 120],
                [170, 105, 240, 125],
            ),
            word_match: pick(
                ColorItem::WordMatch,
                [80, 200, 110, 110],
                [60, 170, 90, 80],
                [80, 190, 110, 95],
            ),
            brace_match: pick(
                ColorItem::BraceMatch,
                [90, 140, 255, 110],
                [110, 150, 255, 110],
                [120, 165, 255, 125],
            ),
            bad_brace: pick(
                ColorItem::BadBrace,
                [255, 80, 80, 130],
                [230, 60, 60, 130],
                [240, 80, 80, 145],
            ),
            line_number: get(ColorItem::LineNumber).unwrap_or(v.weak_text_color()),
            cursor: cursor.unwrap_or(v.text_cursor.stroke.color),
            cursor_unfocused: cursor.map_or(v.weak_text_color(), |c| c.gamma_multiply(0.5)),
            bookmark: pick(
                ColorItem::Bookmark,
                [30, 100, 220, 255],
                [80, 150, 255, 255],
                [100, 165, 255, 255],
            ),
            symbols: get(ColorItem::Symbols).unwrap_or(background.lerp_to_gamma(text, 0.4)),
            gutter: background.lerp_to_gamma(text, 0.05),
        }
    }

    /// The colour `item` is shown in.
    pub fn get(&self, item: ColorItem) -> Color32 {
        match item {
            ColorItem::Text => self.text,
            ColorItem::SelectedText => self.selected_text.unwrap_or(self.text),
            ColorItem::Background => self.background,
            ColorItem::Selection => self.selection,
            ColorItem::CurrentLine => self.current_line,
            ColorItem::SearchMatch => self.search_match,
            ColorItem::Mark => self.mark,
            ColorItem::WordMatch => self.word_match,
            ColorItem::BraceMatch => self.brace_match,
            ColorItem::BadBrace => self.bad_brace,
            ColorItem::LineNumber => self.line_number,
            ColorItem::Cursor => self.cursor,
            ColorItem::Bookmark => self.bookmark,
            ColorItem::Symbols => self.symbols,
        }
    }
}

/// One laid-out screen row (a whole line, or part of a wrapped one): its
/// galley plus a map from display characters back to byte offsets (tabs
/// expand to several display chars).
struct LineView {
    start: usize,
    galley: Arc<Galley>,
    /// Byte offset (relative to `start`) of each display char, plus one
    /// trailing entry for the end of the row.
    map: Vec<usize>,
    /// The line goes on in the next row: a click past this row's end lands
    /// before its last char, not on the next row's first.
    open_end: bool,
}

/// A laid-out line: one row, or several when word wrap breaks it.
struct LineRows {
    start: usize,
    /// The line's content bytes (capped), for match highlighting.
    bytes: Vec<u8>,
    rows: Vec<LineView>,
}

impl LineRows {
    /// The row showing `pos`; a position at a row break is on the next row.
    fn row_of(&self, pos: usize) -> usize {
        self.rows
            .partition_point(|r| r.start <= pos)
            .saturating_sub(1)
    }
}

/// Where the screen rows of a line start (display char indices; the
/// first is 0). `xs[i]` is the x of char `i` and `xs[n]` the line's width;
/// a row may only start where `split_ok`. Rows break after blanks when
/// they can (blanks at a break may hang past the edge), else mid-word.
fn wrap_starts(xs: &[f32], blank: &[bool], split_ok: &[bool], width: f32) -> Vec<usize> {
    let n = xs.len() - 1;
    let mut starts = vec![0];
    let mut s = 0;
    while xs[n] - xs[s] > width {
        // Chars s..e fit; char e does not.
        let mut e = s + 1;
        while e < n && xs[e + 1] - xs[s] <= width {
            e += 1;
        }
        let k = if blank[e] {
            (e..n).find(|&k| !blank[k]).unwrap_or(n)
        } else {
            let fits = s + 1..=e;
            fits.clone()
                .rev()
                .find(|&k| blank[k - 1] && split_ok[k])
                .or_else(|| fits.rev().find(|&k| split_ok[k]))
                .or_else(|| (e + 1..n).find(|&k| split_ok[k]))
                .unwrap_or(n)
        };
        if k >= n {
            break;
        }
        starts.push(k);
        s = k;
    }
    starts
}

impl LineView {
    fn x_of(&self, pos: usize) -> f32 {
        let rel = pos.saturating_sub(self.start);
        let idx = self
            .map
            .partition_point(|&o| o < rel)
            .min(self.map.len() - 1);
        self.galley.pos_from_cursor(CCursor::new(idx)).min.x
    }

    fn pos_at_x(&self, x: f32) -> usize {
        let idx = self
            .galley
            .cursor_from_pos(vec2(x, self.galley.size().y / 2.0))
            .index
            .0;
        let last = self.map.len() - if self.open_end { 2 } else { 1 };
        self.start + self.map[idx.min(last)]
    }

    fn end_x(&self) -> f32 {
        self.galley.size().x
    }
}

/// Everything the widget needs to know about fonts and geometry this frame.
struct Metrics {
    font: FontId,
    row_h: f32,
    char_w: f32,
    text_color: Color32,
    shade: Shade,
    /// Syntax spans covering the visible lines (sorted).
    spans: Arc<[Span]>,
    /// Row width to wrap lines at, if word wrap is on.
    wrap: Option<f32>,
    /// Lines hidden by folds (replaced when folds change mid-frame).
    folds: std::cell::RefCell<Arc<FoldMap>>,
}

impl Metrics {
    fn folds(&self) -> Arc<FoldMap> {
        Arc::clone(&self.folds.borrow())
    }

    fn set_folds(&self, map: Arc<FoldMap>) {
        *self.folds.borrow_mut() = map;
    }

    fn new(ui: &Ui, zoom: f32, shade: Shade) -> Self {
        let mut font = TextStyle::Monospace.resolve(ui.style());
        font.size = (font.size * zoom).max(4.0);
        let (row_h, char_w) = ui
            .ctx()
            .fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
        Self {
            font,
            row_h: (row_h * 1.2).round(),
            char_w,
            text_color: ui.visuals().text_color(),
            shade,
            spans: Arc::new([]),
            wrap: None,
            folds: Default::default(),
        }
    }

    fn layout(&self, ui: &Ui, doc: &Document, line: usize) -> Option<LineRows> {
        let range = doc.line_content(line)?;
        let truncated = range.len() > MAX_LINE_BYTES;
        let bytes = doc.slice(range.start..range.end.min(range.start + MAX_LINE_BYTES));
        let mut text = String::with_capacity(bytes.len());
        // Byte offset (within the line) of each displayed char.
        let mut map = Vec::with_capacity(bytes.len() + 1);
        let mut col = 0;
        for (off, c) in dnp_core::text::decode(&bytes) {
            match c {
                '\t' => {
                    let n = TAB_WIDTH - col % TAB_WIDTH;
                    text.extend(std::iter::repeat_n(' ', n));
                    map.extend(std::iter::repeat_n(off, n));
                    col += n;
                    continue;
                }
                // Show control characters as their Unicode "symbol for" glyphs.
                '\0'..='\x1f' => text.push(char::from_u32(0x2400 + c as u32).unwrap_or('?')),
                '\x7f' => text.push('\u{2421}'),
                c => text.push(c),
            }
            map.push(off);
            col += 1;
        }
        map.push(bytes.len());
        if truncated {
            text.push_str(" …");
        }
        let n = map.len() - 1;
        let galley = ui
            .painter()
            .layout_job(self.colored(text.clone(), &map, range.start));
        let starts = match self.wrap {
            Some(width) if galley.size().x > width => {
                // x of each char, from the glyphs of the unwrapped layout.
                let xs: Vec<f32> = match galley.rows.as_slice() {
                    [row] if row.row.glyphs.len() >= n => (0..=n)
                        .map(|i| {
                            row.row
                                .glyphs
                                .get(i)
                                .map_or(galley.size().x, |g| row.pos.x + g.pos.x)
                        })
                        .collect(),
                    _ => (0..=n).map(|i| i as f32 * self.char_w).collect(),
                };
                let blank: Vec<bool> = text
                    .chars()
                    .take(n)
                    .map(char::is_whitespace)
                    .chain([false])
                    .collect();
                let split_ok: Vec<bool> = (0..=n)
                    .map(|i| i == 0 || i == n || map[i] != map[i - 1])
                    .collect();
                wrap_starts(&xs, &blank, &split_ok, width)
            }
            _ => vec![0],
        };
        let rows = if starts.len() == 1 {
            vec![LineView {
                start: range.start,
                galley,
                map,
                open_end: false,
            }]
        } else {
            let chars: Vec<char> = text.chars().collect();
            (0..starts.len())
                .map(|k| {
                    let (c0, last) = (starts[k], k + 1 == starts.len());
                    let c1 = starts.get(k + 1).copied().unwrap_or(n);
                    // The last row also gets the " …" of a truncated line.
                    let t: String = chars[c0..if last { chars.len() } else { c1 }]
                        .iter()
                        .collect();
                    let base = map[c0];
                    let rmap: Vec<usize> = map[c0..=c1].iter().map(|o| o - base).collect();
                    let galley =
                        ui.painter()
                            .layout_job(self.colored(t, &rmap, range.start + base));
                    LineView {
                        start: range.start + base,
                        galley,
                        map: rmap,
                        open_end: !last,
                    }
                })
                .collect()
        };
        Some(LineRows {
            start: range.start,
            bytes,
            rows,
        })
    }

    /// Screen rows of `line` (1 without word wrap).
    fn rows_in(&self, ui: &Ui, doc: &Document, line: usize) -> usize {
        match self.wrap {
            None => 1,
            Some(_) => self.layout(ui, doc, line).map_or(1, |l| l.rows.len()),
        }
    }

    /// The screen row `delta` rows from `from` (line, row within line),
    /// stopping at the document's ends; also how many rows it moved.
    fn step(
        &self,
        ui: &Ui,
        doc: &Document,
        (mut line, mut sub): (usize, usize),
        delta: i64,
    ) -> ((usize, usize), i64) {
        let f = self.folds();
        let last = f.prev_visible(doc.line_count().max(1) - 1);
        line = f.prev_visible(line);
        if self.wrap.is_none() {
            // Counted in visible lines: folded blocks are skipped.
            let v = f.to_visible(line) as i64;
            let to = (v + delta).clamp(0, f.to_visible(last) as i64);
            return ((f.from_visible(to as usize), 0), to - v);
        }
        let mut left = delta.unsigned_abs() as usize;
        if delta >= 0 {
            loop {
                let n = self.rows_in(ui, doc, line);
                if sub + left < n {
                    return ((line, sub + left), delta);
                }
                if line >= last {
                    let moved = delta - (sub + left - (n - 1)) as i64;
                    return ((line, n - 1), moved);
                }
                left -= n - sub;
                line = f.next_visible(line + 1);
                sub = 0;
            }
        } else {
            loop {
                if left <= sub {
                    return ((line, sub - left), delta);
                }
                if line == 0 {
                    return ((0, 0), delta + (left - sub) as i64);
                }
                left -= sub + 1;
                line = f.prev_visible(line - 1);
                sub = self.rows_in(ui, doc, line) - 1;
            }
        }
    }
}

impl Metrics {
    /// `text` with syntax colours; `map[i]` is the byte offset (relative
    /// to `start`) of the i-th char.
    fn colored(&self, text: String, map: &[usize], start: usize) -> egui::text::LayoutJob {
        let format = |kind: Option<Kind>| {
            let Some(kind) = kind else {
                return egui::TextFormat::simple(self.font.clone(), self.text_color);
            };
            let color = kind_color(kind, self.shade);
            let mut f = egui::TextFormat::simple(self.font.clone(), color);
            f.italics = kind == Kind::Emphasis;
            if kind == Kind::Link {
                f.underline = egui::Stroke::new(1.0, color);
            }
            f
        };
        let mut job = egui::text::LayoutJob::default();
        let first = self.spans.partition_point(|s| s.range.end <= start);
        let mut spans = self.spans[first..].iter().peekable();
        let (mut run_start, mut run_kind) = (0, None);
        for (i, (at, _)) in text.char_indices().enumerate() {
            let kind = match map.get(i) {
                Some(&off) => {
                    let pos = start + off;
                    while spans.next_if(|s| s.range.end <= pos).is_some() {}
                    match spans.peek() {
                        Some(s) if s.range.start <= pos => Some(s.kind),
                        _ => None,
                    }
                }
                None => None, // the " …" of a truncated line
            };
            if kind != run_kind {
                if at > run_start {
                    job.append(&text[run_start..at], 0.0, format(run_kind));
                }
                (run_start, run_kind) = (at, kind);
            }
        }
        job.append(&text[run_start..], 0.0, format(run_kind));
        job
    }
}

/// A tab's arrow from `x0` to `x1`, at height `y` (Show Whitespace).
fn paint_tab_arrow(p: &egui::Painter, x0: f32, x1: f32, y: f32, char_w: f32, color: Color32) {
    let (a, b) = (x0 + char_w * 0.2, x1 - char_w * 0.2);
    if b - a < 2.0 {
        return;
    }
    let stroke = Stroke::new(1.0, color);
    let head = (char_w * 0.3).min(b - a);
    p.line_segment([pos2(a, y), pos2(b, y)], stroke);
    p.line_segment([pos2(b - head, y - head), pos2(b, y)], stroke);
    p.line_segment([pos2(b - head, y + head), pos2(b, y)], stroke);
}

/// A small inverted box with `label` ("CR" or "LF") from `x`, centred on
/// height `y`; returns where it ends (Show End of Line).
fn paint_eol_mark(
    p: &egui::Painter,
    label: &str,
    x: f32,
    y: f32,
    font: &FontId,
    pal: &Palette,
) -> f32 {
    let small = FontId::new((font.size * 0.62).max(5.0), font.family.clone());
    let galley = p.layout_no_wrap(label.to_owned(), small, pal.background);
    let pad = vec2(2.0, 1.0);
    let rect = Rect::from_min_size(
        pos2(x, y - galley.size().y / 2.0 - pad.y),
        galley.size() + pad * 2.0,
    );
    p.rect_filled(rect, 2.0, pal.symbols);
    p.galley(rect.min + pad, galley, pal.background);
    rect.right()
}

/// Colour of a syntax kind in each theme. Dark follows the familiar dark
/// editor colours; Dark Light lifts the darker ones and softens pure white,
/// so all keep their contrast on its grey background.
fn kind_color(kind: Kind, shade: Shade) -> Color32 {
    // (dark, Dark Light, light)
    let (d, dl, l) = match kind {
        Kind::Keyword => ((86, 156, 214), (110, 175, 235), (0, 0, 220)),
        Kind::String => ((206, 145, 120), (218, 162, 136), (163, 21, 21)),
        Kind::Escape => ((215, 186, 125), (224, 194, 132), (190, 90, 0)),
        Kind::Comment => ((106, 153, 85), (128, 175, 106), (0, 128, 0)),
        Kind::Number => ((181, 206, 168), (190, 215, 175), (9, 134, 88)),
        Kind::Constant => ((79, 193, 255), (102, 202, 255), (0, 112, 193)),
        Kind::Builtin => ((197, 134, 192), (212, 152, 207), (175, 0, 219)),
        Kind::Function => ((220, 220, 170), (226, 223, 176), (121, 94, 38)),
        Kind::Type => ((78, 201, 176), (96, 212, 187), (38, 127, 153)),
        Kind::Property => ((156, 220, 254), (164, 216, 250), (0, 16, 128)),
        Kind::Operator => ((190, 190, 190), (202, 204, 208), (60, 60, 60)),
        Kind::Punctuation => ((150, 150, 150), (166, 168, 174), (110, 110, 110)),
        Kind::Tag => ((86, 156, 214), (110, 175, 235), (128, 0, 0)),
        Kind::Attribute => ((156, 220, 254), (164, 216, 250), (200, 0, 0)),
        Kind::Heading => ((86, 156, 214), (110, 175, 235), (0, 0, 160)),
        Kind::Emphasis => ((212, 212, 212), (216, 218, 222), (40, 40, 40)),
        Kind::Strong => ((255, 255, 255), (244, 245, 248), (0, 0, 0)),
        Kind::Link => ((79, 193, 255), (102, 202, 255), (0, 102, 204)),
    };
    let (r, g, b) = match shade {
        Shade::Dark => d,
        Shade::DarkLight => dl,
        Shade::Light => l,
    };
    Color32::from_rgb(r, g, b)
}

/// Byte offset of 1-based `line` and `column` (in characters), clamped to
/// the document's last line and to the end of the line.
fn offset_of(doc: &Document, line: usize, column: usize) -> usize {
    let line = (line - 1).min(doc.line_count().saturating_sub(1));
    let Some(r) = doc.line_content(line) else {
        return doc.len();
    };
    // A character is at most 4 bytes: read no more of the line than needed.
    let end = r.end.min(r.start + column.saturating_mul(4));
    let bytes = doc.slice(r.start..end);
    dnp_core::text::decode(&bytes)
        .nth(column - 1)
        .map_or(r.end, |(o, _)| r.start + o)
}

/// Display column (1-based, tabs expanded) of `pos`, for the status bar.
pub fn display_column(doc: &Document, pos: usize) -> usize {
    let Some(line) = doc.line_content(doc.line_of_offset(pos)) else {
        return 1;
    };
    let end = pos.min(line.end).min(line.start + MAX_LINE_BYTES);
    let bytes = doc.slice(line.start..end);
    let mut col = 0;
    for (_, c) in dnp_core::text::decode(&bytes) {
        col += if c == '\t' {
            TAB_WIDTH - col % TAB_WIDTH
        } else {
            1
        };
    }
    col + 1
}

/// Shows the editor for `doc` filling the available space. Matches of
/// `highlight` in the visible lines are marked; `syntax` colours the text.
pub fn show(
    ui: &mut Ui,
    doc: &mut Document,
    st: &mut EditorState,
    highlight: Option<&Regex>,
    syntax: Option<&mut Syntax>,
) -> egui::Response {
    let mut m = Metrics::new(ui, st.zoom, st.shade);
    let pal = Palette::new(ui.visuals(), &st.colors, st.shade);
    m.text_color = pal.text;
    // A fixed id, not egui's automatic one: that one depends on the layout,
    // and keyboard focus would be lost when a panel (like the quick search
    // bar) opens or closes around the editor.
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let id = egui::Id::unique(["dnp-editor", "dnp-editor-right"][usize::from(st.pane.min(1))]);
    let response = ui.interact(rect, id, Sense::click_and_drag());

    st.cursor = st.cursor.min(doc.len());
    st.anchor = st.anchor.min(doc.len());

    let line_count = doc.line_count().max(1);
    let digits = (line_count.ilog10() + 1).max(3) as f32;
    // The gutter: line numbers, the bookmark margin, the fold margin.
    let numbers_w = (digits * m.char_w + 3.0 * TEXT_PAD).round();
    let marks_w = (m.row_h * 0.9).round();
    let fold_w = (m.row_h * 0.8).round();
    let gutter_w = numbers_w + marks_w + fold_w;
    let gutter = Rect::from_min_max(rect.min, pos2(rect.left() + gutter_w, rect.bottom()));
    let marks = Rect::from_min_max(
        pos2(rect.left() + numbers_w, rect.top()),
        pos2(rect.left() + numbers_w + marks_w, rect.bottom()),
    );
    let fold_margin = Rect::from_min_max(
        pos2(marks.right(), rect.top()),
        pos2(gutter.right(), rect.bottom()),
    );
    // Wrapped lines never need the horizontal scrollbar.
    let wrap = st.word_wrap;
    let hbar_h = if wrap { 0.0 } else { SCROLLBAR_W };
    let scrollbar = Rect::from_min_max(
        pos2(rect.right() - SCROLLBAR_W, rect.top()),
        pos2(rect.right(), rect.bottom() - hbar_h),
    );
    let hscrollbar = Rect::from_min_max(
        pos2(gutter.right(), rect.bottom() - hbar_h),
        pos2(scrollbar.left(), rect.bottom()),
    );
    let text_rect = Rect::from_min_max(
        pos2(gutter.right(), rect.top()),
        pos2(scrollbar.left(), hscrollbar.top()),
    );
    let view_w = text_rect.width() - 2.0 * TEXT_PAD;
    st.wrap_width = wrap.then_some(view_w.max(4.0 * m.char_w));
    m.wrap = st.wrap_width;
    if wrap {
        st.scroll_x = 0.0;
        st.block = None;
    }
    if let Some(op) = st.pending_fold.take() {
        fold_command(doc, st, op);
    }
    m.set_folds(fold_map(doc, st));
    if let Some(top) = st.pending_top
        && doc.is_ready()
    {
        st.set_top((top, 0));
        st.pending_top = None;
    }
    if let Some((line, column)) = st.pending_goto
        && doc.is_ready()
    {
        st.pending_goto = None;
        let pos = offset_of(doc, line, column);
        st.select(pos..pos);
    }
    let rows = ((text_rect.height() / m.row_h).floor() as usize).max(1);
    st.rows = rows;
    // The last scroll position: the end of the document at the bottom.
    let max_top_pos = {
        let last = m.folds().prev_visible(line_count - 1);
        let end = (last, m.rows_in(ui, doc, last) - 1);
        m.step(ui, doc, end, 1 - rows as i64).0
    };
    let max_top = max_top_pos.0;
    st.top_line = m.folds().prev_visible(st.top_line.min(line_count - 1));
    st.top_sub = st.top_sub.min(m.rows_in(ui, doc, st.top_line) - 1);

    // ----- focus -----------------------------------------------------------
    if st.want_focus || response.clicked() || response.drag_started() {
        response.request_focus();
        st.want_focus = false;
    }
    let focused = response.has_focus();
    if focused {
        ui.memory_mut(|mem| {
            mem.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    // Esc closes the completion list instead of leaving the text.
                    escape: st.popup.is_some(),
                },
            )
        });
    }

    let mut follow_cursor = false;

    // ----- keyboard & clipboard --------------------------------------------
    let pass = ui.ctx().cumulative_pass_nr();
    let paste_due = st.paste_requested.filter(|&p| pass <= p + 3).is_some();
    if !paste_due {
        st.paste_requested = None;
    }
    if let Some(op) = st.pending_lines.take() {
        line_command(doc, st, op);
        follow_cursor = true;
    }
    let queued = std::mem::take(&mut st.queued);
    if focused || paste_due || !queued.is_empty() {
        let events = st.shortcuts.translate(ui.input(|i| i.events.clone()));
        let n_queued = queued.len();
        for (k, ev) in queued.into_iter().chain(events).enumerate() {
            let is_paste = matches!(ev, Event::Paste(_));
            if !focused && !is_paste && k >= n_queued {
                continue;
            }
            if is_paste {
                st.paste_requested = None;
            }
            if let Some(rec) = &mut st.recorder
                && is_recordable(&ev)
            {
                rec.push(ev.clone());
            }
            if let Some(changed) = completion_key(doc, st, &ev) {
                follow_cursor |= changed;
                continue;
            }
            let had_popup = st.popup.is_some();
            let typed = matches!(&ev, Event::Text(t) if t.bytes().all(is_word_byte));
            let before = (st.cursor, doc.state());
            follow_cursor |= handle_event(ui, doc, st, &m, &ev, rows);
            // Typing a word opens or narrows the list; deleting back
            // within it widens it; anything else closes it.
            let backspace = matches!(
                &ev,
                Event::Key {
                    key: Key::Backspace,
                    pressed: true,
                    ..
                }
            );
            if (typed && st.auto_complete) || (had_popup && (typed || backspace)) {
                update_popup(doc, st, if had_popup { 1 } else { POPUP_MIN });
            } else if (st.cursor, doc.state()) != before {
                st.popup = None;
            }
        }
    }
    // A mouse press on the text closes the list (`clicked()` would also be
    // true for Space and Enter, which egui counts as clicks).
    let pressed_here = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer.interact_pos().is_some_and(|p| {
                response.rect.contains(p)
                    && !st
                        .popup
                        .as_ref()
                        .and_then(|pop| pop.rect)
                        .is_some_and(|r| r.contains(p))
            })
    });
    if !focused || pressed_here {
        st.popup = None;
    }

    // ----- mouse -----------------------------------------------------------
    // Only react to the pointer when no menu, popup or dialog covers us.
    let uncovered = response.contains_pointer();
    let hover_text = uncovered && ui.rect_contains_pointer(text_rect.union(gutter));
    if hover_text {
        let over_marks = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| marks.contains(p) || fold_margin.contains(p));
        ui.ctx().set_cursor_icon(if over_marks {
            CursorIcon::PointingHand
        } else {
            CursorIcon::Text
        });
        // Ctrl+wheel zooms (egui then reports no scrolling): one step per
        // wheel notch, or per 50 points on a touchpad.
        let zoom: f32 = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if modifiers.command => Some(match unit {
                        egui::MouseWheelUnit::Point => delta.y / 50.0,
                        _ => delta.y,
                    }),
                    _ => None,
                })
                .sum()
        });
        if zoom != 0.0 {
            st.zoom_accum += zoom;
            let steps = st.zoom_accum.trunc();
            st.zoom_accum -= steps;
            st.zoom_request += steps as i32;
        }
        let delta = ui.input(|i| i.smooth_scroll_delta);
        if delta != Vec2::ZERO {
            st.wheel_accum -= delta.y;
            let lines = (st.wheel_accum / m.row_h).trunc();
            st.wheel_accum -= lines * m.row_h;
            if lines != 0.0 {
                let top = m.step(ui, doc, st.top(), lines as i64).0;
                st.set_top(top.min(max_top_pos));
            }
            if !wrap {
                let max_x = (st.content_w - view_w).max(st.scroll_x);
                st.scroll_x = (st.scroll_x - delta.x).clamp(0.0, max_x.max(0.0));
            }
        }
    }

    // The screen row at height `y`, if the document reaches it.
    let row_at = |doc: &Document, st: &EditorState, y: f32| -> ((usize, usize), bool) {
        let row = ((y - text_rect.top()) / m.row_h).floor() as i64;
        let (at, moved) = m.step(ui, doc, st.top(), row);
        (at, moved == row)
    };
    let pos_at = |doc: &Document, st: &EditorState, p: Pos2| -> usize {
        let ((line, sub), _) = row_at(doc, st, p.y);
        match m.layout(ui, doc, line) {
            Some(lr) => {
                let lv = &lr.rows[sub.min(lr.rows.len() - 1)];
                lv.pos_at_x(p.x - text_rect.left() - TEXT_PAD + st.scroll_x)
            }
            None => doc.len(),
        }
    };

    // Line and display column under the pointer, for column selections.
    let line_col_at = |doc: &Document, st: &EditorState, p: Pos2| -> (usize, usize) {
        let row = ((p.y - text_rect.top()) / m.row_h).floor() as i64;
        let line = m.step(ui, doc, (st.top_line, 0), row).0.0;
        let x = p.x - text_rect.left() - TEXT_PAD + st.scroll_x;
        (line, (x / m.char_w).round().max(0.0) as usize)
    };
    let (pressed, down, pointer, shift, alt) = ui.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
            i.modifiers.shift,
            i.modifiers.alt,
        )
    });
    if let Some(p) = pointer {
        if pressed && uncovered && text_rect.contains(p) && (alt || st.column_mode) && !wrap {
            doc.break_undo_group();
            let at = line_col_at(doc, st, p);
            match &mut st.block {
                Some(b) if shift => b.active = at,
                _ if shift => {
                    let from = (
                        doc.line_of_offset(st.cursor),
                        column::col_of_pos(doc, st.cursor),
                    );
                    st.block = Some(Block {
                        anchor: from,
                        active: at,
                    });
                }
                _ => st.block = Some(Block::at(at.0, at.1)),
            }
            column::sync_cursor(doc, st);
            st.block_drag = true;
            st.desired_x = None;
        } else if st.block_drag && down {
            let at = line_col_at(doc, st, p);
            if let Some(b) = &mut st.block {
                b.active = at;
            }
            column::sync_cursor(doc, st);
            if p.y < text_rect.top() {
                st.set_top(m.step(ui, doc, st.top(), -1).0);
            } else if p.y > text_rect.bottom() {
                st.set_top(m.step(ui, doc, st.top(), 1).0.min(max_top_pos));
            }
            if p.y < text_rect.top() || p.y > text_rect.bottom() {
                ui.ctx().request_repaint();
            }
        } else if pressed && uncovered && text_rect.contains(p) {
            doc.break_undo_group();
            st.set_cursor(pos_at(doc, st, p), shift);
            st.selecting = true;
            st.desired_x = None;
        } else if pressed && uncovered && marks.contains(p) {
            // Clicking the margin toggles a bookmark.
            if let ((line, _), true) = row_at(doc, st, p.y) {
                doc.toggle_bookmark(line);
            }
        } else if pressed && uncovered && fold_margin.contains(p) {
            // Clicking a fold marker folds or unfolds its block.
            if let ((line, _), true) = row_at(doc, st, p.y)
                && st.fold_regions.end_of(line).is_some()
            {
                let folded = doc.is_folded(line) && m.folds().is_hidden(line + 1);
                doc.set_folded(line, !folded);
            }
        } else if pressed && uncovered && gutter.contains(p) {
            // Clicking a line number selects the whole line.
            let line = pos_at(doc, st, p);
            let line = doc.line_of_offset(line);
            if let Some(r) = doc.line_range(line) {
                st.anchor = r.start;
                st.cursor = doc.next_char(r.end);
            }
        } else if st.selecting && down {
            st.cursor = pos_at(doc, st, p);
            // Auto-scroll while dragging past the edges.
            if p.y < text_rect.top() {
                st.set_top(m.step(ui, doc, st.top(), -1).0);
            } else if p.y > text_rect.bottom() {
                st.set_top(m.step(ui, doc, st.top(), 1).0.min(max_top_pos));
            }
            if p.y < text_rect.top() || p.y > text_rect.bottom() {
                ui.ctx().request_repaint();
            }
        }
    }
    if !down {
        st.selecting = false;
        st.block_drag = false;
    }
    let in_marks = ui
        .input(|i| i.pointer.interact_pos())
        .is_some_and(|p| marks.contains(p) || fold_margin.contains(p));
    if st.block.is_some() || in_marks {
        // Double and triple clicks select words and lines, not columns; in
        // the bookmark margin each click just toggles.
    } else if response.triple_clicked() {
        let line = doc.line_of_offset(st.cursor);
        if let Some(r) = doc.line_range(line) {
            st.anchor = r.start;
            st.cursor = doc.next_char(r.end);
        }
    } else if response.double_clicked() {
        let w = doc.word_at(st.cursor);
        st.anchor = w.start;
        st.cursor = w.end;
    }

    // ----- context menu ----------------------------------------------------
    if response.secondary_clicked() {
        // Only on the text itself: beside or below it, `pos_at` gives the
        // nearest text, which the click was not meant for.
        st.link = response
            .interact_pointer_pos()
            .filter(|p| text_rect.contains(*p))
            .and_then(|p| {
                let ((line, sub), true) = row_at(doc, st, p.y) else {
                    return None;
                };
                let row = m.layout(ui, doc, line)?;
                let x = p.x - text_rect.left() - TEXT_PAD + st.scroll_x;
                if x > row.rows[sub.min(row.rows.len() - 1)].end_x() {
                    return None;
                }
                let link = doc.link_at(pos_at(doc, st, p))?;
                String::from_utf8(doc.slice(link)).ok()
            });
    }
    // A right-click outside the selection first moves the cursor there.
    if response.secondary_clicked()
        && st.block.is_none()
        && let Some(p) = response.interact_pointer_pos()
        && text_rect.contains(p)
    {
        let at = pos_at(doc, st, p);
        let sel = st.selection();
        if !(sel.start <= at && at <= sel.end && !sel.is_empty()) {
            doc.break_undo_group();
            st.set_cursor(at, false);
            st.desired_x = None;
        }
    }
    response.context_menu(|ui| {
        follow_cursor |= context_menu(ui, doc, st, &m, rows);
    });

    // ----- scrollbar -------------------------------------------------------
    // Measured in visible lines: folded blocks take no room.
    let sb = ui.interact(scrollbar, id.with("vscroll"), Sense::click_and_drag());
    let track_h = scrollbar.height();
    let max_top_v = m.folds().to_visible(max_top);
    let visible_lines = m.folds().visible_count(line_count).max(1);
    let thumb_h = if max_top_v == 0 {
        track_h
    } else {
        (track_h * rows as f32 / visible_lines as f32).max(24.0)
    };
    let thumb_room = (track_h - thumb_h).max(1.0);
    let thumb_folds = m.folds();
    let thumb_y = |top: usize| -> f32 {
        if max_top_v == 0 {
            0.0
        } else {
            (thumb_folds.to_visible(top) as f64 / max_top_v as f64 * thumb_room as f64) as f32
        }
    };
    if let Some(p) = sb.interact_pointer_pos() {
        let y = p.y - scrollbar.top();
        let grab = *st.thumb_grab.get_or_insert_with(|| {
            let t = thumb_y(st.top_line);
            if (t..t + thumb_h).contains(&y) {
                y - t
            } else {
                thumb_h / 2.0
            }
        });
        let frac = ((y - grab) / thumb_room).clamp(0.0, 1.0) as f64;
        let line = m
            .folds()
            .from_visible((frac * max_top_v as f64).round() as usize);
        st.set_top((line, 0).min(max_top_pos));
    } else {
        st.thumb_grab = None;
    }

    let hsb = ui.interact(hscrollbar, id.with("hscroll"), Sense::click_and_drag());
    let content_w = (st.content_w + 4.0 * m.char_w).max(st.scroll_x + view_w);
    let track_w = hscrollbar.width();
    let hthumb_w = (track_w * view_w / content_w).clamp(24.0_f32.min(track_w), track_w);
    let hroom = (track_w - hthumb_w).max(1.0);
    let max_scroll_x = (content_w - view_w).max(0.0);
    let thumb_x = |sx: f32| {
        if max_scroll_x == 0.0 {
            0.0
        } else {
            sx / max_scroll_x * hroom
        }
    };
    if let Some(p) = hsb.interact_pointer_pos().filter(|_| !wrap) {
        let x = p.x - hscrollbar.left();
        let grab = *st.hthumb_grab.get_or_insert_with(|| {
            let t = thumb_x(st.scroll_x);
            if (t..t + hthumb_w).contains(&x) {
                x - t
            } else {
                hthumb_w / 2.0
            }
        });
        st.scroll_x = ((x - grab) / hroom).clamp(0.0, 1.0) * max_scroll_x;
    } else {
        st.hthumb_grab = None;
    }

    // ----- folds and the cursor ------------------------------------------
    // Folding a block with the cursor inside moves the cursor to its
    // header; the cursor getting into a folded block (search, go to line,
    // typing) unfolds it.
    let folded_now = doc.fold_rev() != st.fold_rev_seen;
    st.fold_rev_seen = doc.fold_rev();
    m.set_folds(fold_map(doc, st));
    let line = doc.line_of_offset(st.cursor);
    if m.folds().is_hidden(line) {
        if folded_now {
            let header = m.folds().prev_visible(line);
            let to = doc.line_content(header).map_or(0, |r| r.end);
            st.set_cursor(to, false);
        } else {
            for h in st.fold_regions.containing(line) {
                doc.set_folded(h, false);
            }
            st.fold_rev_seen = doc.fold_rev();
            m.set_folds(fold_map(doc, st));
        }
    }

    // ----- keep cursor visible ---------------------------------------------
    let cursor_line = doc.line_of_offset(st.cursor);
    let cursor_rows = m.layout(ui, doc, cursor_line);
    let cursor_sub = cursor_rows.as_ref().map_or(0, |l| l.row_of(st.cursor));
    let cursor_row = (cursor_line, cursor_sub);
    let below_screen = |st: &EditorState| cursor_row > m.step(ui, doc, st.top(), rows as i64 - 1).0;
    if st.reveal && doc.is_ready() {
        st.reveal = false;
        follow_cursor = true;
        // Jumps (search results, go to line) land mid-screen, like Notepad++.
        if cursor_row < st.top() || below_screen(st) {
            st.set_top(m.step(ui, doc, cursor_row, -((rows / 2) as i64)).0);
        }
    }
    if follow_cursor {
        if cursor_row < st.top() {
            st.set_top(cursor_row);
        } else if below_screen(st) {
            st.set_top(m.step(ui, doc, cursor_row, 1 - rows as i64).0);
        }
        if let Some(lv) = cursor_rows.as_ref().map(|l| &l.rows[cursor_sub])
            && !wrap
        {
            let x = lv.x_of(st.cursor);
            let margin = 4.0 * m.char_w;
            let width = view_w;
            if x < st.scroll_x + margin {
                st.scroll_x = (x - margin).max(0.0);
            } else if x > st.scroll_x + width - margin {
                st.scroll_x = x - width + margin;
            }
        }
    }
    if st.top() > max_top_pos {
        st.set_top(max_top_pos);
    }

    // ----- paint -----------------------------------------------------------
    let v = ui.visuals();
    let painter = ui.painter_at(rect);
    let cursor_color = if focused {
        pal.cursor
    } else {
        pal.cursor_unfocused
    };
    // The line whose bookmark a click would toggle (outline preview).
    let hover_mark = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|p| uncovered && marks.contains(*p) && p.y >= text_rect.top())
        .and_then(|p| match row_at(doc, st, p.y) {
            ((line, _), true) => Some(line),
            _ => None,
        });
    let hover_fold = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|p| uncovered && fold_margin.contains(*p) && p.y >= text_rect.top())
        .and_then(|p| match row_at(doc, st, p.y) {
            ((line, _), true) => Some(line),
            _ => None,
        });
    painter.rect_filled(text_rect, 0.0, pal.background);
    painter.rect_filled(gutter, 0.0, pal.gutter);
    let text_painter = painter.with_clip_rect(text_rect);
    let sel = st.selection();
    let text_x = text_rect.left() + TEXT_PAD - st.scroll_x;

    // Smart highlighting: a selected whole word marks its other occurrences.
    let word = (st.smart_highlight && st.block.is_none() && doc.is_ready())
        .then(|| doc.selected_word(sel.clone()))
        .flatten();
    match word {
        Some(w) if st.word_pattern.as_ref().is_none_or(|(k, _)| *k != w) => {
            st.word_pattern = dnp_core::search::word_regex(&w).map(|re| (w, re));
        }
        Some(_) => {}
        None => st.word_pattern = None,
    }
    let word_re = st.word_pattern.as_ref().map(|(_, re)| re.clone());

    // Brace matching: the bracket next to the cursor and its partner.
    let braces: Vec<(usize, Color32)> = if sel.is_empty() && st.block.is_none() && doc.is_ready() {
        let key = (doc.state(), st.cursor);
        let found = match st.brace {
            Some((k, found)) if k == key => found,
            _ => {
                let found = brace_at(doc, st.cursor);
                st.brace = Some((key, found));
                found
            }
        };
        match found {
            Some(Brace::Pair(a, b)) => vec![(a, pal.brace_match), (b, pal.brace_match)],
            Some(Brace::Unmatched(a)) => vec![(a, pal.bad_brace)],
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };

    if let Some(syn) = syntax {
        // Per run of visible lines: a folded block in between is skipped.
        let first_v = m.folds().to_visible(st.top_line);
        let mut runs: Vec<Range<usize>> = Vec::new();
        for v in first_v..=first_v + rows {
            let l = m.folds().from_visible(v);
            match runs.last_mut() {
                Some(r) if r.end == l => r.end = l + 1,
                _ => runs.push(l..l + 1),
            }
        }
        let byte_range = |r: &Range<usize>| {
            let a = doc.line_range(r.start).map_or(doc.len(), |x| x.start);
            let b = doc.line_range(r.end - 1).map_or(doc.len(), |x| x.end);
            a..b
        };
        m.spans = if let [one] = runs.as_slice() {
            syn.spans(doc, byte_range(one))
        } else {
            let mut all = Vec::new();
            for r in &runs {
                all.extend_from_slice(&syn.spans(doc, byte_range(r)));
            }
            all.into()
        };
    }
    let mut widest = 0.0_f32;
    let mut cursor_at = None;
    let (mut line, mut sub) = st.top();
    let mut row = 0;
    'lines: while row <= rows {
        let Some(lr) = m.layout(ui, doc, line) else {
            break;
        };
        // Matches are found per line, then painted on the rows they cross.
        let hits = |re: &Regex, skip_sel: bool| -> Vec<Range<usize>> {
            re.find_iter(&lr.bytes)
                .take(1000)
                .map(|h| lr.start + h.start()..lr.start + h.end())
                .filter(|h| !h.is_empty() && !(skip_sel && *h == sel))
                .collect()
        };
        let word_hits = word_re.as_ref().map_or(Vec::new(), |re| hits(re, true));
        let search_hits = highlight.map_or(Vec::new(), |re| hits(re, false));
        let mark_hits = st.mark.as_ref().map_or(Vec::new(), |re| hits(re, false));
        let full = doc.line_range(line).unwrap_or(lr.start..lr.start);
        let line_end_incl = doc.next_char(full.end).max(full.end + 1);
        let n_rows = lr.rows.len();
        for (k, lv) in lr.rows.iter().enumerate().skip(sub) {
            if row > rows {
                break 'lines;
            }
            let last = k + 1 == n_rows;
            let row_end = lv.start + lv.map.last().copied().unwrap_or(0);
            let y = text_rect.top() + row as f32 * m.row_h;
            let row_rect =
                Rect::from_min_size(pos2(text_rect.left(), y), vec2(text_rect.width(), m.row_h));
            let span_rect = |a: usize, b: usize| {
                Rect::from_min_max(
                    pos2(text_x + lv.x_of(a.max(lv.start)), y),
                    pos2(text_x + lv.x_of(b.min(row_end)), y + m.row_h),
                )
            };

            if line == cursor_line && sel.is_empty() && st.block.is_none() {
                text_painter.rect_filled(row_rect, 0.0, pal.current_line);
            }
            // Where this row's text is selected, for the selected-text colour.
            let mut sel_rect = None;
            if let Some(b) = st.block
                && b.lines().contains(&line)
            {
                let cols = b.cols();
                let x0 = text_x + cols.start as f32 * m.char_w;
                if cols.is_empty() {
                    text_painter.line_segment(
                        [pos2(x0, y + 1.0), pos2(x0, y + m.row_h - 1.0)],
                        Stroke::new(2.0, cursor_color),
                    );
                } else {
                    let x1 = text_x + cols.end as f32 * m.char_w;
                    let r = Rect::from_min_max(pos2(x0, y), pos2(x1, y + m.row_h));
                    text_painter.rect_filled(r, 0.0, pal.selection);
                    sel_rect = Some(r);
                }
            }
            for (list, color) in [
                (&mark_hits, pal.mark),
                (&word_hits, pal.word_match),
                (&search_hits, pal.search_match),
            ] {
                for h in list
                    .iter()
                    .filter(|h| h.end > lv.start && h.start < row_end)
                {
                    text_painter.rect_filled(span_rect(h.start, h.end), 2.0, color);
                }
            }
            for &(at, color) in &braces {
                if at >= lv.start && at < row_end {
                    text_painter.rect_filled(span_rect(at, at + 1), 2.0, color);
                }
            }
            // Selection, including a sliver for a selected line break.
            let reach = if last { line_end_incl } else { row_end };
            if sel.start < reach && sel.end > lv.start {
                let mut r = span_rect(sel.start, sel.end);
                if last && sel.end > full.end {
                    r.max.x = text_x + lv.end_x() + m.char_w * 0.6;
                } else if !last && sel.end >= row_end {
                    r.max.x = text_x + lv.end_x();
                }
                text_painter.rect_filled(r, 0.0, pal.selection);
                sel_rect = Some(r);
            }
            widest = widest.max(lv.end_x());
            let gy = y + (m.row_h - lv.galley.size().y) / 2.0;
            text_painter.galley(pos2(text_x, gy), lv.galley.clone(), m.text_color);
            // Selected text in its own colour: the row drawn again on top,
            // clipped to the selection.
            if let (Some(color), Some(r)) = (pal.selected_text, sel_rect) {
                text_painter
                    .with_clip_rect(r.intersect(text_rect))
                    .galley_with_override_text_color(pos2(text_x, gy), lv.galley.clone(), color);
            }
            // View → Show Symbol: dots for spaces, arrows for tabs, and the
            // line ending after the line's last row.
            let mid = y + m.row_h / 2.0;
            if st.show_whitespace {
                let from = lv.start - lr.start;
                let to = (row_end - lr.start).min(lr.bytes.len());
                for (i, &b) in lr.bytes[from.min(to)..to].iter().enumerate() {
                    let at = lv.start + i;
                    let (x0, x1) = (text_x + lv.x_of(at), text_x + lv.x_of(at + 1));
                    match b {
                        b' ' => {
                            text_painter.circle_filled(
                                pos2((x0 + x1) / 2.0, mid),
                                (m.row_h * 0.07).max(1.0),
                                pal.symbols,
                            );
                        }
                        b'\t' => paint_tab_arrow(&text_painter, x0, x1, mid, m.char_w, pal.symbols),
                        _ => {}
                    }
                }
            }
            if st.show_eol && last {
                let cr = full.end > full.start && doc.byte_at(full.end - 1) == Some(b'\r');
                let lf = full.end < doc.len();
                let mut x = text_x + lv.end_x() + m.char_w * 0.4;
                for (on, label) in [(cr, "CR"), (lf, "LF")] {
                    if on {
                        x = paint_eol_mark(&text_painter, label, x, mid, &m.font, &pal) + 2.0;
                    }
                }
                widest = widest.max(x - text_x);
            }
            if (line, k) == cursor_row {
                cursor_at = Some(pos2(text_x + lv.x_of(st.cursor), y));
            }
            // A folded block: a "…" box after its header, a line under it.
            if last && m.folds().is_hidden(line + 1) {
                let x = text_x + lv.end_x() + m.char_w * 0.8;
                let r = Rect::from_min_size(
                    pos2(x, y + m.row_h * 0.2),
                    vec2(m.char_w * 2.6, m.row_h * 0.6),
                );
                text_painter.rect_stroke(
                    r,
                    3.0,
                    Stroke::new(1.0, pal.line_number),
                    egui::StrokeKind::Inside,
                );
                text_painter.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    "…",
                    m.font.clone(),
                    pal.line_number,
                );
                text_painter.hline(
                    text_rect.x_range(),
                    y + m.row_h - 0.5,
                    Stroke::new(1.0, pal.symbols),
                );
                widest = widest.max(r.right() - text_x);
            }

            // Number and bookmark on a line's first row only.
            if k == 0 {
                let num_color = if line == cursor_line {
                    pal.text
                } else {
                    pal.line_number
                };
                let mark_at = pos2(marks.center().x, y + m.row_h / 2.0);
                let radius = (marks_w.min(m.row_h) * 0.3).max(2.0);
                if doc.is_bookmarked(line) {
                    painter.circle_filled(mark_at, radius, pal.bookmark);
                } else if hover_mark == Some(line) {
                    painter.circle_stroke(mark_at, radius, Stroke::new(1.0, pal.bookmark));
                }
                painter.text(
                    pos2(marks.left() - TEXT_PAD, y + m.row_h / 2.0),
                    Align2::RIGHT_CENTER,
                    (line + 1).to_string(),
                    m.font.clone(),
                    num_color,
                );
                // Fold marker: ▸ folded, ▾ open.
                if st.fold_regions.end_of(line).is_some() {
                    let folded = m.folds().is_hidden(line + 1);
                    let c = pos2(fold_margin.center().x, y + m.row_h / 2.0);
                    let s = (m.row_h * 0.22).max(2.5);
                    let pts = if folded {
                        vec![
                            c + vec2(-s * 0.6, -s),
                            c + vec2(s * 0.8, 0.0),
                            c + vec2(-s * 0.6, s),
                        ]
                    } else {
                        vec![
                            c + vec2(-s, -s * 0.6),
                            c + vec2(s, -s * 0.6),
                            c + vec2(0.0, s * 0.8),
                        ]
                    };
                    let color = if hover_fold == Some(line) || folded {
                        pal.text
                    } else {
                        pal.line_number
                    };
                    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
                }
            }
            row += 1;
        }
        line = m.folds().next_visible(line + 1);
        sub = 0;
    }

    // The completion list, under the cursor.
    if let (Some(pop), Some(at)) = (&mut st.popup, cursor_at)
        && let Some(k) = draw_popup(ui, &m, &pal, pop, at)
    {
        accept_completion(doc, st, Some(k));
        st.want_focus = true;
    }

    // Cursor (steady, no blinking: keeps idle CPU at zero).
    if st.block.is_none()
        && let Some(at) = cursor_at
    {
        text_painter.line_segment(
            [pos2(at.x, at.y + 1.0), pos2(at.x, at.y + m.row_h - 1.0)],
            Stroke::new(2.0, cursor_color),
        );
    }

    // Scrollbar.
    painter.rect_filled(scrollbar, 0.0, pal.background);
    if max_top_v > 0 {
        let top = scrollbar.top() + thumb_y(st.top_line);
        let thumb = Rect::from_min_size(
            pos2(scrollbar.left() + 2.0, top),
            vec2(SCROLLBAR_W - 4.0, thumb_h),
        );
        let color = if sb.hovered() || sb.dragged() {
            v.widgets.hovered.bg_fill
        } else {
            v.widgets.inactive.bg_fill
        };
        painter.rect_filled(thumb, 3.0, color);
    }
    st.content_w = widest;
    painter.rect_filled(hscrollbar, 0.0, pal.background);
    painter.rect_filled(
        Rect::from_min_max(hscrollbar.right_top(), rect.max),
        0.0,
        pal.gutter,
    );
    if max_scroll_x > 0.0 && !wrap {
        let left = hscrollbar.left() + thumb_x(st.scroll_x);
        let thumb = Rect::from_min_size(
            pos2(left, hscrollbar.top() + 2.0),
            vec2(hthumb_w, SCROLLBAR_W - 4.0),
        );
        let color = if hsb.hovered() || hsb.dragged() {
            v.widgets.hovered.bg_fill
        } else {
            v.widgets.inactive.bg_fill
        };
        painter.rect_filled(thumb, 3.0, color);
    }

    response
}

/// The right-click menu. Each entry runs as the matching keyboard
/// shortcut would, so column selections and macro recording work alike.
fn context_menu(
    ui: &mut Ui,
    doc: &mut Document,
    st: &mut EditorState,
    m: &Metrics,
    rows: usize,
) -> bool {
    let key = |key: Key, modifiers: Modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let has_sel = st.block.is_some() || !st.selection().is_empty();
    let editable = doc.is_editable();
    let entry = |ui: &mut Ui, label: &str, shortcut: String, enabled: bool| {
        ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
            .clicked()
    };
    if let Some(link) = st.link.clone() {
        // The hint shows where it leads: the text may be wrapped or cut off.
        let url = web_url(&link);
        if ui.button(tr!("Open Link")).on_hover_text(&url).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
            st.focus();
        }
        if ui.button(tr!("Copy Link")).on_hover_text(&link).clicked() {
            ui.ctx().copy_text(link);
            st.focus();
        }
        ui.separator();
    }
    let keys = crate::i18n::keys;
    let mut event = None;
    if entry(ui, tr!("Undo"), st.shortcuts.shown(Command::Undo), editable) {
        event = Some(key(Key::Z, Modifiers::COMMAND));
    }
    if entry(ui, tr!("Redo"), st.shortcuts.shown(Command::Redo), editable) {
        event = Some(key(Key::Y, Modifiers::COMMAND));
    }
    ui.separator();
    if entry(ui, tr!("Cut"), keys("Ctrl+X"), has_sel && editable) {
        event = Some(Event::Cut);
    }
    if entry(ui, tr!("Copy"), keys("Ctrl+C"), has_sel) {
        event = Some(Event::Copy);
    }
    let mut clicked = false;
    if entry(ui, tr!("Paste"), keys("Ctrl+V"), editable) {
        // The clipboard arrives as a Paste event on the next frame.
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        ui.ctx().request_repaint();
        st.paste_requested = Some(ui.ctx().cumulative_pass_nr());
        clicked = true;
    }
    if entry(ui, tr!("Delete"), keys("Del"), has_sel && editable) {
        event = Some(key(Key::Delete, Modifiers::NONE));
    }
    ui.separator();
    if entry(
        ui,
        tr!("Select All"),
        st.shortcuts.shown(Command::SelectAll),
        true,
    ) {
        st.block = None;
        st.anchor = 0;
        st.cursor = doc.len();
        st.desired_x = None;
        clicked = true;
    }
    if clicked || event.is_some() {
        st.focus();
    }
    let Some(ev) = event else { return false };
    if let Some(rec) = &mut st.recorder {
        rec.push(ev.clone());
    }
    handle_event(ui, doc, st, m, &ev, rows)
}

/// The address to open for a link in the text: "www.…" lacks the scheme.
fn web_url(link: &str) -> String {
    if link.contains("://") && !link.to_ascii_lowercase().starts_with("www.") {
        link.to_owned()
    } else {
        format!("https://{link}")
    }
}

/// Events a macro records: typing, editing keys and the clipboard.
fn is_recordable(ev: &Event) -> bool {
    matches!(
        ev,
        Event::Text(_)
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::Key { pressed: true, .. }
    )
}

/// Replays recorded macro events, as if typed. Returns false when the
/// document refused an edit (read-only), so a repeat loop can stop.
pub fn play(ui: &Ui, doc: &mut Document, st: &mut EditorState, events: &[Event]) -> bool {
    let mut m = Metrics::new(ui, st.zoom, st.shade);
    m.wrap = st.wrap_width;
    doc.break_undo_group();
    for ev in events {
        // Moving steps over folded blocks, as it does when typed.
        m.set_folds(fold_map(doc, st));
        handle_event(ui, doc, st, &m, ev, st.rows);
        if st.notice.is_some() {
            return false;
        }
    }
    doc.break_undo_group();
    st.reveal = true;
    true
}

/// Applies one input event. Returns true if the cursor should be scrolled
/// into view.
fn handle_event(
    ui: &Ui,
    doc: &mut Document,
    st: &mut EditorState,
    m: &Metrics,
    ev: &Event,
    rows: usize,
) -> bool {
    if let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = ev
        && let Some(op) = fold_key(*key, *modifiers)
    {
        fold_command(doc, st, op);
        return true;
    }
    if let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = ev
        && let Some(op) = line_key(st, *key, *modifiers)
    {
        return match op {
            Some(op) => {
                line_command(doc, st, op);
                true
            }
            None => false,
        };
    }
    if let Some(handled) = column::handle_event(ui, doc, st, ev) {
        return handled;
    }
    match ev {
        Event::Text(t) => insert(doc, st, t.as_bytes()),
        Event::Paste(t)
            if st.selection().is_empty()
                && let Some(lines) = column::as_copied_block(t) =>
        {
            column::paste_block_at_cursor(doc, st, &lines)
        }
        Event::Paste(t) => {
            let t = normalize_newlines(t, doc.line_ending.as_str());
            insert(doc, st, t.as_bytes())
        }
        Event::Copy => {
            copy(ui, doc, st);
            false
        }
        Event::Cut => {
            if copy(ui, doc, st) {
                insert(doc, st, b"");
            }
            true
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => handle_key(ui, doc, st, m, *key, *modifiers, rows),
        _ => false,
    }
}

fn handle_key(
    ui: &Ui,
    doc: &mut Document,
    st: &mut EditorState,
    m: &Metrics,
    key: Key,
    mods: Modifiers,
    rows: usize,
) -> bool {
    if let Some(d) = column::block_arrow(key, mods, st.column_mode)
        && m.wrap.is_none()
    {
        column::extend(doc, st, d);
        return true;
    }
    let ctrl = mods.command;
    let shift = mods.shift;
    let sel = st.selection();
    let vertical = matches!(
        key,
        Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown
    );
    if !vertical {
        st.desired_x = None;
    }
    let mut moved = true;
    match key {
        Key::ArrowLeft => {
            doc.break_undo_group();
            let to = if !sel.is_empty() && !shift {
                sel.start
            } else if ctrl {
                doc.word_left(st.cursor)
            } else {
                doc.prev_char(st.cursor)
            };
            st.set_cursor(skip_folded(doc, m, to, false), shift);
        }
        Key::ArrowRight => {
            doc.break_undo_group();
            let to = if !sel.is_empty() && !shift {
                sel.end
            } else if ctrl {
                doc.word_right(st.cursor)
            } else {
                doc.next_char(st.cursor)
            };
            st.set_cursor(skip_folded(doc, m, to, true), shift);
        }
        Key::ArrowUp | Key::ArrowDown if ctrl => {
            let d = if key == Key::ArrowUp { -1 } else { 1 };
            st.set_top(m.step(ui, doc, st.top(), d).0);
            moved = false;
        }
        Key::ArrowUp => move_vertical(ui, doc, st, m, -1, shift),
        Key::ArrowDown => move_vertical(ui, doc, st, m, 1, shift),
        Key::PageUp | Key::PageDown => {
            let d = if key == Key::PageUp {
                -(rows as i64)
            } else {
                rows as i64
            };
            st.set_top(m.step(ui, doc, st.top(), d).0);
            move_vertical(ui, doc, st, m, d, shift);
        }
        Key::Home => {
            doc.break_undo_group();
            let to = if ctrl {
                0
            } else {
                // Smart home: first non-blank, then column 0.
                let line = doc.line_of_offset(st.cursor);
                let fnb = doc.first_non_blank(line);
                if st.cursor == fnb {
                    doc.line_range(line).map_or(0, |r| r.start)
                } else {
                    fnb
                }
            };
            st.set_cursor(to, shift);
        }
        Key::End => {
            doc.break_undo_group();
            let to = if ctrl {
                doc.len()
            } else {
                doc.line_content(doc.line_of_offset(st.cursor))
                    .map_or(doc.len(), |r| r.end)
            };
            st.set_cursor(to, shift);
        }
        Key::Backspace => {
            if sel.is_empty() {
                let from = if ctrl {
                    doc.word_left(st.cursor)
                } else {
                    doc.prev_char(st.cursor)
                };
                st.anchor = from;
            }
            return insert(doc, st, b"");
        }
        Key::Delete => {
            if sel.is_empty() {
                let to = if ctrl {
                    doc.word_right(st.cursor)
                } else {
                    doc.next_char(st.cursor)
                };
                st.anchor = to;
            }
            return insert(doc, st, b"");
        }
        Key::Enter => {
            // Auto-indent: carry over the current line's leading whitespace.
            let line = doc.line_of_offset(sel.start);
            let line_start = doc.line_range(line).map_or(0, |r| r.start);
            let indent_end = doc.first_non_blank(line).min(sel.start);
            let mut text = doc.line_ending.as_str().as_bytes().to_vec();
            text.extend(doc.slice(line_start..indent_end));
            return insert(doc, st, &text);
        }
        Key::Tab if !ctrl => return insert(doc, st, b"\t"),
        Key::A if ctrl => {
            st.anchor = 0;
            st.cursor = doc.len();
            moved = false;
        }
        Key::Z if ctrl && shift => return redo(doc, st),
        Key::Z if ctrl => return undo(doc, st),
        Key::Y if ctrl => return redo(doc, st),
        Key::D if ctrl => {
            // Duplicate the current line (Notepad++ Ctrl+D).
            let line = doc.line_of_offset(st.cursor);
            if let Some(r) = doc.line_content(line) {
                let mut text = doc.line_ending.as_str().as_bytes().to_vec();
                text.extend(doc.slice(r.clone()));
                let (c, a) = (st.cursor, st.anchor);
                if doc.replace(r.end..r.end, &text).is_some() {
                    doc.break_undo_group();
                    (st.cursor, st.anchor) = (c, a);
                } else {
                    refuse(doc, st);
                }
            }
        }
        Key::Escape => {
            st.anchor = st.cursor;
            moved = false;
        }
        _ => moved = false,
    }
    moved
}

fn move_vertical(
    ui: &Ui,
    doc: &mut Document,
    st: &mut EditorState,
    m: &Metrics,
    delta: i64,
    extend: bool,
) {
    doc.break_undo_group();
    let line = doc.line_of_offset(st.cursor);
    let here = m.layout(ui, doc, line);
    let sub = here.as_ref().map_or(0, |l| l.row_of(st.cursor));
    let x = match st.desired_x {
        Some(x) => x,
        None => here.map_or(0.0, |l| l.rows[sub].x_of(st.cursor)),
    };
    // Moves by screen rows, so through the rows of a wrapped line too.
    let ((target, tsub), moved) = m.step(ui, doc, (line, sub), delta);
    let to = if moved == 0 && delta < 0 {
        0
    } else if moved == 0 && delta > 0 {
        doc.len()
    } else {
        m.layout(ui, doc, target).map_or(st.cursor, |l| {
            l.rows[tsub.min(l.rows.len() - 1)].pos_at_x(x)
        })
    };
    st.set_cursor(to, extend);
    st.desired_x = Some(x);
}

/// Replaces the selection with `text`.
fn insert(doc: &mut Document, st: &mut EditorState, text: &[u8]) -> bool {
    let sel = st.selection();
    if sel.is_empty() && text.is_empty() {
        return true;
    }
    match doc.replace(sel, text) {
        Some(pos) => st.set_cursor(pos, false),
        None => refuse(doc, st),
    }
    true
}

fn refuse(doc: &Document, st: &mut EditorState) {
    st.notice = Some(if doc.is_read_only() {
        tr!("This document is read-only").to_owned()
    } else if doc.is_ready() {
        tr!(
            "Read-only: editing {encoding} files is not supported yet",
            encoding = doc.encoding.label()
        )
    } else {
        tr!("Read-only until line indexing finishes").to_owned()
    });
}

/// The completion list: words for the word before the cursor, which
/// starts at `start`.
struct Popup {
    start: usize,
    items: Vec<Box<str>>,
    sel: usize,
    /// First item shown (the list scrolls with the selection).
    first: usize,
    /// Where it was drawn last frame.
    rect: Option<Rect>,
}

/// Items shown at once.
const POPUP_ROWS: usize = 10;
/// Words typed before the list pops up by itself.
const POPUP_MIN: usize = 3;

/// Keys for the completion list: Ctrl+Space opens it; while it is open,
/// Up/Down choose, Tab/Enter take a word, Esc closes it. `Some` if the
/// event was used here (true: the text changed).
fn completion_key(doc: &mut Document, st: &mut EditorState, ev: &Event) -> Option<bool> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = ev
    else {
        return None;
    };
    if *key == Key::Space && modifiers.command {
        update_popup(doc, st, 1);
        return Some(false);
    }
    let pop = st.popup.as_mut()?;
    if !modifiers.is_none() {
        return None;
    }
    let n = pop.items.len();
    match key {
        Key::ArrowDown => pop.sel = (pop.sel + 1) % n,
        Key::ArrowUp => pop.sel = (pop.sel + n - 1) % n,
        Key::PageDown => pop.sel = (pop.sel + POPUP_ROWS).min(n - 1),
        Key::PageUp => pop.sel = pop.sel.saturating_sub(POPUP_ROWS),
        Key::Escape => st.popup = None,
        Key::Tab | Key::Enter => {
            accept_completion(doc, st, None);
            return Some(true);
        }
        _ => return None,
    }
    if let Some(pop) = &mut st.popup {
        pop.first = pop
            .first
            .clamp(pop.sel.saturating_sub(POPUP_ROWS - 1), pop.sel);
    }
    Some(false)
}

/// Replaces the word before the cursor with the chosen item (or item `pick`).
fn accept_completion(doc: &mut Document, st: &mut EditorState, pick: Option<usize>) {
    let Some(pop) = st.popup.take() else { return };
    let Some(word) = pop.items.get(pick.unwrap_or(pop.sel)) else {
        return;
    };
    if pop.start <= st.cursor {
        doc.break_undo_group();
        st.block = None;
        st.anchor = pop.start;
        insert(doc, st, word.as_bytes());
        doc.break_undo_group();
    }
}

/// Shows, refreshes or closes the list for the word before the cursor:
/// open while it has `min` or more characters and words to offer.
fn update_popup(doc: &Document, st: &mut EditorState, min: usize) {
    st.popup = None;
    if !st.selection().is_empty() || st.block.is_some() {
        return;
    }
    let from = st.cursor.saturating_sub(64);
    let before = doc.slice(from..st.cursor);
    let n = before
        .iter()
        .rev()
        .take_while(|&&b| is_word_byte(b))
        .count();
    // Not in the middle of a word.
    let after = doc.slice(st.cursor..(st.cursor + 1).min(doc.len()));
    if n < min || after.first().is_some_and(|&b| is_word_byte(b)) {
        return;
    }
    let Ok(prefix) = std::str::from_utf8(&before[before.len() - n..]) else {
        return;
    };
    let items: Vec<Box<str>> = st
        .words
        .complete(prefix, 200)
        .into_iter()
        .map(Box::from)
        .collect();
    if !items.is_empty() {
        st.popup = Some(Popup {
            start: st.cursor - n,
            items,
            sel: 0,
            first: 0,
            rect: None,
        });
    }
}

/// Draws the list under the cursor at `at`; returns the item clicked
/// (taken on the press, before the editor could lose the focus).
fn draw_popup(ui: &Ui, m: &Metrics, pal: &Palette, pop: &mut Popup, at: Pos2) -> Option<usize> {
    let mut clicked = None;
    let area = egui::Area::new(egui::Id::unique("dnp-completion"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(at.x - 4.0, at.y + m.row_h + 2.0))
        .interactable(true)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(2.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let end = (pop.first + POPUP_ROWS).min(pop.items.len());
                    for k in pop.first..end {
                        let text = egui::RichText::new(&*pop.items[k])
                            .font(m.font.clone())
                            .color(pal.text);
                        let r = ui.add(
                            egui::Button::selectable(k == pop.sel, text)
                                .min_size(vec2(m.char_w * 12.0, m.row_h)),
                        );
                        if r.is_pointer_button_down_on() {
                            clicked = Some(k);
                        }
                    }
                    if pop.items.len() > POPUP_ROWS {
                        ui.weak(tr!(
                            "{n} of {total}",
                            n = pop.sel + 1,
                            total = pop.items.len()
                        ));
                    }
                });
        });
    pop.rect = Some(area.response.rect);
    clicked
}

/// Fold commands (View menu and keys).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldOp {
    FoldAll,
    UnfoldAll,
    /// The innermost open block around the cursor.
    Fold,
    /// The folded blocks around the cursor.
    Unfold,
}

pub fn fold_command(doc: &mut Document, st: &mut EditorState, op: FoldOp) {
    let line = doc.line_of_offset(st.cursor);
    let regions = Arc::clone(&st.fold_regions);
    match op {
        FoldOp::FoldAll => doc.set_all_folded(regions.headers()),
        FoldOp::UnfoldAll => doc.set_all_folded([]),
        FoldOp::Fold => {
            if let Some(h) = regions
                .containing(line)
                .into_iter()
                .find(|&h| !doc.is_folded(h))
            {
                doc.set_folded(h, true);
            }
        }
        FoldOp::Unfold => {
            for h in regions.containing(line) {
                doc.set_folded(h, false);
            }
        }
    }
}

/// Alt+0 / Alt+Shift+0 fold / unfold all; Ctrl+Alt+F / Ctrl+Alt+Shift+F
/// fold / unfold the block at the cursor (as in Notepad++).
fn fold_key(key: Key, mods: Modifiers) -> Option<FoldOp> {
    match (key, mods.command, mods.alt, mods.shift) {
        (Key::Num0, false, true, false) => Some(FoldOp::FoldAll),
        (Key::Num0, false, true, true) => Some(FoldOp::UnfoldAll),
        (Key::F, true, true, false) => Some(FoldOp::Fold),
        (Key::F, true, true, true) => Some(FoldOp::Unfold),
        _ => None,
    }
}

/// The lines folds hide, rebuilt only when the text, the folds or the
/// regions changed.
fn fold_map(doc: &Document, st: &mut EditorState) -> Arc<FoldMap> {
    let key = (
        doc.state(),
        doc.fold_rev(),
        Arc::as_ptr(&st.fold_regions) as usize,
    );
    match &st.fold_cache {
        Some((k, map)) if *k == key => Arc::clone(map),
        _ => {
            let map = Arc::new(FoldMap::new(doc.folded(), &st.fold_regions));
            st.fold_cache = Some((key, Arc::clone(&map)));
            map
        }
    }
}

/// A cursor position moved past a folded block: to the next visible line's
/// start going forward, to the end of the block's header going back.
fn skip_folded(doc: &Document, m: &Metrics, pos: usize, forward: bool) -> usize {
    let line = doc.line_of_offset(pos);
    if !m.folds().is_hidden(line) {
        return pos;
    }
    if forward {
        let next = m.folds().next_visible(line);
        doc.line_range(next).map_or(doc.len(), |r| r.start)
    } else {
        let header = m.folds().prev_visible(line);
        doc.line_content(header).map_or(pos, |r| r.end)
    }
}

/// The line command a key runs: `Some(None)` for a key that is taken but
/// does nothing (Ctrl+Q in a language without comments).
fn line_key(st: &mut EditorState, key: Key, mods: Modifiers) -> Option<Option<LineOp>> {
    if !mods.command || mods.alt {
        return None;
    }
    Some(Some(match (key, mods.shift) {
        (Key::ArrowUp, true) => LineOp::MoveUp,
        (Key::ArrowDown, true) => LineOp::MoveDown,
        (Key::L, true) => LineOp::Delete,
        (Key::Q, false) => match st.comment {
            Some(c) => LineOp::ToggleComment(c),
            None => {
                st.notice = Some(
                    tr!("No comment syntax for this language (pick one in the Language menu)")
                        .into(),
                );
                return Some(None);
            }
        },
        _ => return None,
    }))
}

/// Runs a line command on the selected lines (or the cursor's line).
pub fn line_command(doc: &mut Document, st: &mut EditorState, op: LineOp) {
    match lines::apply(doc, st.anchor, st.cursor, op) {
        Outcome::Done { anchor, cursor } => {
            st.block = None;
            st.anchor = anchor;
            st.cursor = cursor;
            st.desired_x = None;
        }
        Outcome::Unchanged => {}
        Outcome::NotEditable => refuse(doc, st),
        Outcome::TooLarge => {
            st.notice = Some(tr!(
                "Too much text for a line command (limit {n} MiB)",
                n = lines::MAX_BYTES >> 20
            ));
        }
    }
}

pub fn undo(doc: &mut Document, st: &mut EditorState) -> bool {
    if let Some(r) = doc.undo() {
        st.set_cursor(r.end, false);
    }
    true
}

pub fn redo(doc: &mut Document, st: &mut EditorState) -> bool {
    if let Some(r) = doc.redo() {
        st.set_cursor(r.end, false);
    }
    true
}

/// Copies the selection to the clipboard. Returns false if nothing was copied.
fn copy(ui: &Ui, doc: &Document, st: &mut EditorState) -> bool {
    let sel = st.selection();
    if sel.is_empty() {
        return false;
    }
    if sel.len() > MAX_COPY_BYTES {
        st.notice = Some(tr!(
            "Selection too large to copy (limit {n} MiB)",
            n = MAX_COPY_BYTES >> 20
        ));
        return false;
    }
    let text = String::from_utf8_lossy(&doc.slice(sel)).into_owned();
    ui.ctx().copy_text(text);
    true
}

/// Converts any mix of `\r\n`, `\r` and `\n` to `ending`.
fn normalize_newlines(text: &str, ending: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    if ending == "\n" {
        unified
    } else {
        unified.replace('\n', ending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row starts for `text` in a monospace font, `width` chars wide; `#`
    /// stands for a tab's extra display chars (no break before them).
    fn rows_of(text: &str, width: usize) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let xs: Vec<f32> = (0..=n).map(|i| i as f32).collect();
        let blank: Vec<bool> = chars
            .iter()
            .map(|&c| c == ' ' || c == '#')
            .chain([false])
            .collect();
        let split_ok: Vec<bool> = (0..=n)
            .map(|i| i == 0 || i == n || chars[i] != '#')
            .collect();
        let starts = wrap_starts(&xs, &blank, &split_ok, width as f32);
        let mut ends = starts[1..].to_vec();
        ends.push(n);
        starts
            .iter()
            .zip(ends)
            .map(|(&a, b)| chars[a..b].iter().collect())
            .collect()
    }

    #[test]
    fn chosen_colors_replace_the_theme_ones() {
        let dark = egui::Visuals::dark();
        let theme = Palette::new(&dark, &ColorOverrides::new(), Shade::Dark);
        assert_eq!(theme.text, dark.text_color());
        assert_eq!(theme.selected_text, None);
        assert_eq!(theme.get(ColorItem::SelectedText), theme.text);

        let mut chosen = ColorOverrides::new();
        chosen.insert("text".into(), [200, 10, 10, 255]);
        chosen.insert("selected_text".into(), [1, 2, 3, 255]);
        chosen.insert("background".into(), [250, 250, 240, 255]);
        chosen.insert("from_a_newer_dnp".into(), [9, 9, 9, 9]);
        let p = Palette::new(&dark, &chosen, Shade::Dark);
        assert_eq!(p.text, Color32::from_rgb(200, 10, 10));
        assert_eq!(p.selected_text, Some(Color32::from_rgb(1, 2, 3)));
        assert_eq!(p.background, Color32::from_rgb(250, 250, 240));
        // Shades derived from text and background follow the chosen ones.
        assert_ne!(p.current_line, theme.current_line);
        assert_ne!(p.gutter, theme.gutter);
        assert_eq!(p.selection, theme.selection);
        // Translucent highlights keep their alpha.
        chosen.insert("search_match".into(), [255, 0, 0, 100]);
        let p = Palette::new(&dark, &chosen, Shade::Dark);
        assert_eq!(p.search_match.to_srgba_unmultiplied(), [255, 0, 0, 100]);
    }

    #[test]
    fn dark_light_code_colours_are_readable() {
        // WCAG contrast ratio of each syntax colour on Dark Light's editor
        // background: at least 4.5:1, as for normal text.
        fn lum(c: Color32) -> f64 {
            let ch = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        }
        let bg = Shade::DarkLight.visuals().extreme_bg_color;
        for kind in [
            Kind::Keyword,
            Kind::String,
            Kind::Escape,
            Kind::Comment,
            Kind::Number,
            Kind::Constant,
            Kind::Builtin,
            Kind::Function,
            Kind::Type,
            Kind::Property,
            Kind::Operator,
            Kind::Punctuation,
            Kind::Tag,
            Kind::Attribute,
            Kind::Heading,
            Kind::Emphasis,
            Kind::Strong,
            Kind::Link,
        ] {
            let c = kind_color(kind, Shade::DarkLight);
            let ratio = (lum(c) + 0.05) / (lum(bg) + 0.05);
            assert!(ratio >= 4.5, "{kind:?}: {ratio:.2}");
        }
        // Its own palette differs from the dark one.
        let dl = Palette::new(
            &Shade::DarkLight.visuals(),
            &ColorOverrides::new(),
            Shade::DarkLight,
        );
        let d = Palette::new(&Shade::Dark.visuals(), &ColorOverrides::new(), Shade::Dark);
        assert_ne!(dl.background, d.background);
        assert_ne!(dl.search_match, d.search_match);
    }

    #[test]
    fn word_wrap_breaks() {
        // Fits: one row.
        assert_eq!(rows_of("short line", 10), ["short line"]);
        // Breaks after blanks; a blank at the edge hangs.
        assert_eq!(
            rows_of("the quick brown fox jumps", 10),
            ["the quick ", "brown fox ", "jumps"]
        );
        assert_eq!(rows_of("aaaa bbbb   cccc", 9), ["aaaa bbbb   ", "cccc"]);
        // A word longer than a row breaks mid-word.
        assert_eq!(rows_of("abcdefghijklmnop", 6), ["abcdef", "ghijkl", "mnop"]);
        assert_eq!(rows_of("ab abcdefghij", 6), ["ab ", "abcdef", "ghij"]);
        // Never inside a tab's display chars.
        assert_eq!(rows_of("abcd ###x yz", 6), ["abcd ###", "x yz"]);
        assert_eq!(rows_of("ab ###cdefgh", 6), ["ab ###", "cdefgh"]);
        assert_eq!(rows_of("abcde ###xy", 7), ["abcde ###", "xy"]);
        // Narrower than one char: one char per row.
        assert_eq!(rows_of("abc", 0), ["a", "b", "c"]);
    }

    #[test]
    fn links_open_with_a_scheme() {
        assert_eq!(web_url("http://a.b/"), "http://a.b/");
        assert_eq!(web_url("www.a.b"), "https://www.a.b");
        assert_eq!(
            web_url("www.a.b/?u=http://c"),
            "https://www.a.b/?u=http://c"
        );
    }

    #[test]
    fn newline_normalisation() {
        assert_eq!(normalize_newlines("a\r\nb\rc\nd", "\n"), "a\nb\nc\nd");
        assert_eq!(normalize_newlines("a\nb", "\r\n"), "a\r\nb");
    }
}
