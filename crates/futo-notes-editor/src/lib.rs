//! Native live-preview markdown editor for the FUTO Notes GPUI desktop app.
//!
//! Layering rule (load-bearing for testability): everything except the
//! element/input/popup layers is pure and gpui-free. The markdown-spec
//! fixture harness drives the pure layers headlessly; gpui renders them.
//! That rule is enforced by the `gpui` cargo feature (on by default): with
//! `--no-default-features` only the pure layers compile, which is how the
//! engine builds for iOS targets.

pub mod adopt;
pub mod buffer;
pub mod commands;
pub mod decor;
pub mod display;
#[cfg(feature = "gpui")]
pub mod editor;
#[cfg(feature = "gpui")]
pub mod element;
pub mod headless;
pub mod history;
pub mod list_continuation;
pub mod motion;
pub mod parse;
#[cfg(feature = "gpui")]
pub mod popups;
pub mod tag_bar;

pub use adopt::AdoptOutcome;
pub use commands::Command;
#[cfg(feature = "gpui")]
pub use editor::{
    EditorEvent, EditorStyle, ImageStore, MarkdownEditor, NoImages, NoNotes, NotesProvider,
};
#[cfg(feature = "gpui")]
pub use tag_bar::TagBar;
