//! Editor popups: slash command menu, wikilink autocomplete, selection
//! toolbar. This module holds the PURE state machines, filters, and
//! placement math (ports of `src/lib/editorUX/slashMenu.ts`,
//! `src/lib/wikilinkAutocomplete.ts`, `src/lib/editorUX/selectionToolbar.ts`);
//! rendering lives with the editor entity (`crate::editor`), which draws the
//! popups via `deferred(anchored())` inside its own render tree so the
//! editor keeps focus and commits happen on mouse-down.

pub mod autocomplete;
pub mod selection_toolbar;
pub mod slash_menu;
