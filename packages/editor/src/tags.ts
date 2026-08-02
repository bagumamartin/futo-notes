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

import { RULE_CONSTANTS, rules } from './wasm';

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
  return rules().isValidTagName(name);
}

/**
 * Normalize user-entered tag text to the canonical on-disk name.
 *
 * Examples:
 * - "Whale" -> "whale"
 * - "dog problems" -> "dog_problems"
 */
export function normalizeTagName(name: string): string {
  return rules().normalizeTagName(name);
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
  return rules().scanTags(content) as TagMatch[];
}

/**
 * Raw `TAG_REGEX` capture-group-1 values (names without `#`) in document order,
 * with duplicates (callers dedup). The linear equivalent of iterating
 * `TAG_REGEX` — exposed for conformance and reused by the editor's tag
 * decorations.
 */
export function tagRegexMatches(content: string): string[] {
  return rules().tagRegexMatches(content);
}

/**
 * Extract all unique tags from note content, excluding tags inside code blocks/fences.
 * Returns canonical tags with the # prefix.
 */
export function extractTags(content: string): string[] {
  return rules().extractTags(content);
}

/**
 * Extract the "header tag block" — a contiguous run of lines at the very start
 * of the note where each line consists only of hashtags and whitespace.
 *
 * Returns the tags found and the offset (UTF-16 code units) where the block
 * ends, including any trailing blank line separator.
 */
export function extractHeaderTagBlock(content: string): { tags: string[]; endOffset: number } {
  return rules().extractHeaderTagBlock(content) as { tags: string[]; endOffset: number };
}
