/**
 * Tag parsing utilities for extracting hashtags from note content.
 *
 * Tag syntax: `#[a-z][a-z0-9_-]*` (max 50 chars after `#`)
 * - Must start with a letter after `#`
 * - Canonical names are lowercase; user-entered whitespace normalizes to `_`
 * - Preceded by whitespace or start of line
 * - Not inside code blocks/fences or inline code
 *
 * PROJECTION, NOT AN IMPLEMENTATION. Every function here forwards to
 * `futo_notes_model::tags` through the wasm module in
 * `crates/futo-notes-wasm`. This file used to be a hand-maintained second copy
 * of those rules, kept in lockstep by tests/conformance/tags.json; the copy
 * existed because the editor's per-keystroke paths (live tag decorations, the
 * header tag bar) must compute synchronously in the webview. Calling into
 * wasm is synchronous once the module is instantiated, so the copy is gone
 * and the conformance fixtures now prove a projection rather than a twin.
 *
 * Offsets crossing the boundary are converted to UTF-16 code units by the
 * wasm crate, so `scanTags` positions still index JavaScript strings (and
 * therefore CodeMirror documents) directly.
 *
 * INVARIANT (unchanged, now enforced in Rust): tag matching MUST be linear.
 * `TAG_REGEX` is the canonical *spec* of the rule, but executing it through a
 * backtracking engine over a large note catastrophically backtracks — a
 * ~900 KB note hung the scan for minutes. Rust scans linearly and a Rust
 * differential test holds the pattern and the scan together.
 */

import { RULE_CONSTANTS } from './wasm';
import { flatOps, outAt, outText, outTextParts, outWords, writeInput } from './wasm/flat';
import { boundedCache } from './wasm/memo';

/**
 * The fast-path guard for the two scanning rules. Every tag match contains a
 * `#` by construction, so a document without one has no tags and needs no
 * boundary crossing at all — which is the common case for prose notes and for
 * every keystroke in one. `a_document_without_a_hash_has_no_tags` in
 * `futo-notes-model` is the proof; `TAG_START` comes from the pattern Rust
 * publishes rather than being retyped here.
 */
const TAG_START: string = RULE_CONSTANTS.tagStart;

/**
 * Only look for [`TAG_START`] on documents at least this long. The search is
 * itself O(n), so on a short string it costs about what the scan it might skip
 * would have; the win is on a note body, where one `indexOf` replaces a whole
 * boundary crossing plus a full scan. Purely economic — skipping the guard
 * only ever means the real rule runs.
 */
const GUARD_LIMIT = 48;

function hasNoTagStart(content: string): boolean {
  return content.length >= GUARD_LIMIT && content.indexOf(TAG_START) < 0;
}

/**
 * Cache for the line-level tag scan. Sized for "every visible line of a note,
 * a few times over" — the editor re-scans unchanged lines on every keystroke.
 * See `wasm/memo.ts`.
 */
const scanned = boundedCache<TagMatch[]>(512);

/** Maximum length of a tag name (after the #) */
export const MAX_TAG_LENGTH: number = RULE_CONSTANTS.maxTagLength;

/**
 * Regex for matching a single tag.
 * Uses lookbehind for whitespace-or-start and captures the full #tag.
 *
 * Built from the pattern Rust publishes beside the rule, so the spec and the
 * implementation cannot drift.
 */
export const TAG_REGEX = new RegExp(RULE_CONSTANTS.tagRegexPattern, RULE_CONSTANTS.tagRegexFlags);

/**
 * Test if a single string (without #) is a valid tag name.
 */
export function isValidTagName(name: string): boolean {
  return flatOps().isValidTagName(writeInput(name)) !== 0;
}

/**
 * Normalize user-entered tag text to the canonical on-disk name.
 *
 * Examples:
 * - "Whale" -> "whale"
 * - "dog problems" -> "dog_problems"
 */
export function normalizeTagName(name: string): string {
  flatOps().normalizeTagName(writeInput(name));
  return outText();
}

/** A `TAG_REGEX` match: the captured name (group 1) and its offsets in the
 * source, in UTF-16 code units. `start` points at the `#`; `end` is just past
 * the name. */
export interface TagMatch {
  /** Offset of the `#`. */
  start: number;
  /** Offset just past the last name char (exclusive). */
  end: number;
  /** Captured name WITHOUT the `#` (regex group 1). */
  name: string;
}

/**
 * Find every `TAG_REGEX` match — name + position — in document order.
 */
export function scanTags(content: string): TagMatch[] {
  if (hasNoTagStart(content)) return [];
  const cached = scanned.get(content);
  const matches = cached ?? scanTagsUncached(content);
  // Fresh objects every time: `TagMatch[]` is a plain mutable array and a
  // caller is entitled to treat it as one. Copying is still far cheaper than
  // re-slicing every name out of the document.
  const out: TagMatch[] = new Array<TagMatch>(matches.length);
  for (let index = 0; index < matches.length; index += 1) {
    const match = matches[index];
    out[index] = { start: match.start, end: match.end, name: match.name };
  }
  return out;
}

function scanTagsUncached(content: string): TagMatch[] {
  const count = flatOps().scanTags(writeInput(content));
  const offsets = outWords();
  const base = outAt(0);
  const matches: TagMatch[] = new Array<TagMatch>(count);
  for (let index = 0; index < count; index += 1) {
    const start = offsets[base + index * 2];
    const end = offsets[base + index * 2 + 1];
    // The name is exactly the text between the `#` and the match end, so it
    // never crosses the boundary — see the Rust `scanTags` doc comment.
    matches[index] = { start, end, name: content.slice(start + 1, end) };
  }
  return scanned.set(content, matches);
}

/**
 * Raw `TAG_REGEX` capture-group-1 values (names without `#`) in document order,
 * with duplicates (callers dedup). The linear equivalent of iterating
 * `TAG_REGEX` — exposed for conformance and reused by the editor's tag
 * decorations.
 */
export function tagRegexMatches(content: string): string[] {
  if (hasNoTagStart(content)) return [];
  return outTextParts(flatOps().tagRegexMatches(writeInput(content)));
}

/**
 * Extract all unique tags from note content, excluding tags inside code blocks/fences.
 * Returns canonical tags with the # prefix.
 */
export function extractTags(content: string): string[] {
  if (hasNoTagStart(content)) return [];
  flatOps().extractTags(writeInput(content));
  const joined = outText();
  return joined === '' ? [] : joined.split('\n');
}

/**
 * Extract the "header tag block" — a contiguous run of lines at the very start
 * of the note where each line consists only of hashtags and whitespace.
 *
 * Returns the tags found and the offset (UTF-16 code units) where the block
 * ends, including any trailing blank line separator.
 */
export function extractHeaderTagBlock(content: string): { tags: string[]; endOffset: number } {
  flatOps().extractHeaderTagBlock(writeInput(content));
  const endOffset = outWords()[outAt(0)];
  const joined = outText();
  return { tags: joined === '' ? [] : joined.split('\n'), endOffset };
}
