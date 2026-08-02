/**
 * Filename/title sanitization rules.
 *
 * PROJECTION, NOT AN IMPLEMENTATION. Every function here forwards to the
 * canonical Rust rule (`futo_notes_core::files::filenames` and
 * `futo_notes_model::filename`) through the wasm module in
 * `crates/futo-notes-wasm`; the constants are read out of that same module at
 * build time. There is one implementation of these rules and it is not this
 * file — see packages/editor/src/wasm/index.ts.
 *
 * The exported names, signatures, and behavior are unchanged, so callers
 * (`src/lib/rules.ts`, `scripts/gen-title-spec.ts`, the tests beside this
 * file) need no changes.
 */

import { RULE_CONSTANTS, rules } from './wasm';

/**
 * The visible (non-control) characters forbidden in a title. The native
 * title-spec generator (`scripts/gen-title-spec.ts`) derives
 * `TitleSpec.swift` / `TitleSpec.kt` from this.
 */
export const FORBIDDEN_TITLE_CHARS_VISIBLE: string = RULE_CONSTANTS.forbiddenTitleCharsVisible;

/**
 * Global regex for replacing forbidden characters (use with `.replace()`).
 *
 * Built from the pattern Rust publishes beside the rule, so the two cannot
 * drift. `\p{Cc}` under `/u` is exactly Rust's `char::is_control()`.
 */
export const FORBIDDEN_CHARS_RE = new RegExp(
  RULE_CONSTANTS.forbiddenTitleCharsPattern,
  RULE_CONSTANTS.forbiddenTitleCharsFlags,
);

/** Human-readable list of forbidden characters for UI messages. */
export const FORBIDDEN_CHARS_DISPLAY: string = RULE_CONSTANTS.forbiddenTitleCharsDisplay;

/** Maximum title length (UTF-16 code units, before .md extension). */
export const MAX_TITLE_LENGTH: number = RULE_CONSTANTS.maxTitleLength;

/** Fallback title when input is empty or all-invalid. */
export const FALLBACK_TITLE: string = RULE_CONSTANTS.fallbackTitle;

/**
 * Legacy replacement char retained for compatibility with existing imports.
 *
 * NOT a rule and not part of the Rust surface — nothing in the repo reads it.
 * Left alone rather than deleted: removing an export is a separate decision
 * from moving the rules.
 */
export const REPLACEMENT_CHAR = '-';

export type FilenameIssueKind =
  | 'forbidden_chars'
  | 'leading_dots'
  | 'trailing_dots'
  | 'too_long'
  | 'empty'
  | 'reserved_name'
  | 'case_collision'
  | 'depth_exceeded';

/**
 * Maximum folder nesting depth from the notes root. Reject create/move
 * operations that would exceed this. Matches §UI/Sidebar in the spec.
 */
export const MAX_FOLDER_DEPTH: number = RULE_CONSTANTS.maxFolderDepth;

export interface FilenameIssue {
  kind: FilenameIssueKind;
  message: string;
}

/** True if `name` (sans extension) is a Windows-reserved device name. */
export function isWindowsReservedName(name: string): boolean {
  return rules().isWindowsReservedName(name);
}

/**
 * Canonical title sanitization. Strips filesystem-breaking characters, then
 * leading/trailing dots (Windows drops trailing dots; a leading dot makes a
 * hidden dotfile the vault scan skips) and the whitespace those dots expose,
 * then de-reserves Windows device names (CON → CON_) so the result is a legal
 * filename on EVERY platform, not just macOS/Linux. IDEMPOTENT — the sync
 * boundary reuses it to heal peer-pushed names. Does not silently truncate.
 */
export function sanitizeTitle(title: string): string {
  return rules().sanitizeTitle(title);
}

/**
 * Validate a title and return a list of specific issues found.
 * Does NOT modify the title — use sanitizeTitle() for that.
 */
export function validateTitle(title: string): FilenameIssue[] {
  return rules().validateTitle(title) as FilenameIssue[];
}

/** Convenience: returns true if the title has no validation issues. */
export function isValidTitle(title: string): boolean {
  return rules().isValidTitle(title);
}

/**
 * Validate a single folder name (one path component). Layered on top of
 * `validateTitle`: same character/length/dots rules, plus Windows-reserved
 * name rejection.
 *
 * Sibling case-collision and depth checks live separately because they
 * need context (the parent folder's existing children, the parent's
 * depth) that this single-name check does not have.
 */
export function validateFolderName(name: string): FilenameIssue[] {
  return rules().validateFolderName(name) as FilenameIssue[];
}

/** Convenience: returns true if the folder name has no validation issues. */
export function isValidFolderName(name: string): boolean {
  return rules().isValidFolderName(name);
}

/**
 * Check whether a proposed folder name collides with an existing sibling.
 * Compares case-insensitively across siblings — refuses to create two
 * folders at the same level whose names differ only in case. The
 * underlying filesystem may or may not be case-sensitive; we enforce this
 * ourselves to keep sync deterministic across mixed environments.
 */
export function hasCaseInsensitiveSiblingCollision(
  name: string,
  siblings: Iterable<string>,
): boolean {
  return rules().hasCaseInsensitiveSiblingCollision(name, Array.from(siblings));
}

/**
 * Validate a relative folder path: each component is a valid folder name,
 * total depth doesn't exceed MAX_FOLDER_DEPTH, no `.` / `..` / empty.
 */
export function validateFolderPath(relPath: string): FilenameIssue[] {
  return rules().validateFolderPath(relPath) as FilenameIssue[];
}

/** Returns true if a relative folder path is valid. */
export function isValidFolderPath(relPath: string): boolean {
  return rules().isValidFolderPath(relPath);
}

/**
 * Compute the folder depth of a relative path (number of folder
 * components above the leaf — a flat note has depth 0). `relPath` is
 * the relative path of the note WITHOUT the `.md` extension; the leaf
 * filename is excluded from the count.
 */
export function pathDepth(relPath: string): number {
  return rules().pathDepth(relPath);
}
