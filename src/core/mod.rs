//! Pure, GTK-free application core.
//!
//! Everything in this module is deliberately free of toolkit types so that
//! document handling, baseline mapping, hunk application and undo can be
//! exercised by `cargo test` without a display server.

pub mod appearance;
pub mod baseline_batch;
pub mod baseline_store;
pub mod behavior;
pub mod cli;
pub mod diff;
pub mod document;
pub mod edit_history;
pub mod elapsed;
pub mod eol;
pub mod explorer;
pub mod file_chooser;
pub mod find_in_files;
pub mod folder_compare;
pub mod fsutil;
pub mod indent;
pub mod inline;
pub mod insert;
pub mod markdown;
pub mod orphan_folders;
pub mod pending;
pub mod process;
pub mod process_stream;
pub mod recent;
pub mod recent_comparisons;
pub mod relink;
pub mod rename;
pub mod review_target;
pub mod scratchpads;
pub mod script_state;
pub mod scripts;
pub mod session;
pub mod session_layout;
pub mod sort;
pub mod spelling;
pub mod tab_history;
pub mod textlines;
pub mod textstats;
pub mod themes;
pub mod trash;
pub mod undo;
pub mod whitespace;
pub mod workspace;
pub mod wrap;

pub const LARGE_FILE_WARNING_BYTES: u64 = 1024 * 1024;

/// Files larger than this are refused at open and reload, and a document above
/// this size cannot be saved or written as a baseline. GtkTextBuffer copies
/// the whole text for many operations, so a larger document makes the editor
/// unresponsive. This matches the hard limit for Add Text from File.
pub const MAX_OPEN_BYTES: u64 = 16 * 1024 * 1024;
