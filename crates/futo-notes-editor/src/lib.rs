//! Native live-preview markdown editor for the FUTO Notes GPUI desktop app.
//!
//! Layering rule (load-bearing for testability): everything except the
//! element/input/popup layers is pure and gpui-free. The markdown-spec
//! fixture harness drives the pure layers headlessly; gpui renders them.

pub mod adopt;
pub mod buffer;
pub mod commands;
pub mod decor;
pub mod display;
pub mod editor;
pub mod element;
pub mod headless;
pub mod history;
pub mod list_continuation;
pub mod motion;
pub mod parse;
pub mod popups;
pub mod tag_bar;

pub use adopt::AdoptOutcome;
pub use commands::Command;
pub use editor::{
    EditorEvent, EditorStyle, ImageStore, MarkdownEditor, NoImages, NoNotes, NotesProvider,
};
pub use tag_bar::TagBar;
