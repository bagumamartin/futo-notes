//! The markdown parser: a per-line block classifier with carry state
//! (`block`) and a CommonMark delimiter-stack inline parser (`inline`).
//! Both are pure and gpui-free; pulldown-cmark is a test-only oracle for
//! the inline layer (it cannot ship: setext headings must stay disabled).

pub mod block;
pub mod inline;
pub mod table;
pub mod table_ops;
