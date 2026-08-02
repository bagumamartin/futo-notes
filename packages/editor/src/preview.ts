// Note-preview rule.
//
// PROJECTION, NOT AN IMPLEMENTATION: forwards to `futo_notes_model::note`'s
// `make_preview` through the wasm module in `crates/futo-notes-wasm`. The
// optimistic-cache hot path (src/features/notes/notesIndex.ts) therefore
// produces the sidebar preview by running the SAME code the Rust scan runs,
// rather than a copy of it held in step by tests/conformance/preview.json.

import { RULE_CONSTANTS } from './wasm';
import { flatOps, outText, writeInput } from './wasm/flat';

/** Max preview length in Unicode scalar values (code points). */
export const PREVIEW_MAX_CHARS: number = RULE_CONSTANTS.previewMaxChars;

/**
 * ~100-char preview with CR/LF/TAB collapsed to single spaces and trimmed.
 *
 *   1. Replace `\r\n`, then bare `\n`, then `\t` with a single space each.
 *      (`\r\n` collapses to ONE space, not two. A bare `\r` not followed by
 *      `\n` is intentionally left as-is.)
 *   2. Trim leading/trailing whitespace.
 *   3. Take the first `PREVIEW_MAX_CHARS` *code points*, not UTF-16 units, so
 *      astral characters like emoji are never split mid-pair.
 *
 * Note the order: collapse + trim happen BEFORE truncation, so the budget is
 * spent on visible content, not on whitespace that gets dropped.
 */
export function makePreview(content: string): string {
  flatOps().makePreview(writeInput(content));
  return outText();
}
