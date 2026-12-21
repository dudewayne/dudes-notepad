//! dnp-core: the GUI-independent text engine of dnp.
//!
//! Design goals (huge files first):
//! - Files are memory-mapped, never read up front ([`source`]).
//! - Edits go into a piece table, the original stays untouched ([`piece_table`]).
//! - Line starts are found on a background thread ([`line_index`]).
//! - The GUI only ever asks for the handful of lines that are visible.

pub mod brackets;
pub mod document;
pub mod encoding;
pub mod error;
pub mod folds;
mod history;
pub mod job;
pub mod line_index;
pub mod lines;
mod links;
pub mod mapguard;
pub mod piece_table;
pub mod search;
pub mod source;
pub mod text;
pub mod words;

pub use document::{DiskState, Document, SaveOutcome, TextChange};
pub use encoding::{LineEnding, TextEncoding};
pub use error::{Error, Result};
pub use history::StateId;
pub use line_index::LineIndexer;
pub use piece_table::PieceTable;
pub use source::Source;
