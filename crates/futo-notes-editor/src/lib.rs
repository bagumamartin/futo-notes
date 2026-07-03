//! Native live-preview markdown editor for the FUTO Notes GPUI desktop app.
//!
//! Layering rule (load-bearing for testability): everything except the
//! element/input/popup layers is pure and gpui-free. The markdown-spec
//! fixture harness drives the pure layers headlessly; gpui renders them.

pub mod buffer;
pub mod history;
