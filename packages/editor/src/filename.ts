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

import { RULE_CONSTANTS } from './wasm';
import {
  flatOps,
  outAt,
  outText,
  outTextParts,
  outWords,
  writeInput,
  writeInputList,
} from './wasm/flat';
import { BoundedCache } from './wasm/memo';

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

/**
 * The fast-path guard: a title matching this is one that BOTH title rules
 * provably leave alone, so the editor answers without crossing into wasm at
 * all.
 *
 * The pattern is composed in Rust beside the rules it guards
 * (`IDENTITY_SAFE_TITLE_PATTERN`) — a guard hand-written here would be exactly
 * the second copy of the rules this package exists to not have. Soundness is
 * proved on both sides: `identity_safe_titles_are_untouched_by_both_title_rules`
 * walks every Unicode scalar in Rust, and `wasm/guards.test.ts` holds this
 * compiled JavaScript regex to that same Rust predicate over every fixture
 * input plus a seeded fuzz corpus.
 *
 * Conservative in one direction only: a title it rejects may still be
 * untouched, and simply pays for the real call.
 */
const IDENTITY_SAFE_TITLE_RE = new RegExp(
  RULE_CONSTANTS.identitySafeTitlePattern,
  RULE_CONSTANTS.identitySafeTitleFlags,
);

/**
 * Only run the guard on titles this short. Purely an economic threshold, not a
 * rule: `RegExp.test` costs ~12 ns fixed plus ~0.8 ns per character, while the
 * call it avoids is a flat ~30 ns, so past roughly sixty characters the guard
 * is more expensive than the thing it is guarding. Skipping it is always safe
 * — it only ever means the real rule runs.
 */
const GUARD_LIMIT = 64;

/**
 * Caches for the two title rules the guard cannot answer. See `wasm/memo.ts`
 * for why this is the last lever rather than the first; the sizes are "more
 * than a session's worth of distinct titles", not tuned.
 */
const sanitized = new BoundedCache<string>(256);
const validated = new BoundedCache<number[]>(256);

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

/**
 * The issue kinds an integer on the wire indexes into and — for the title
 * rule, whose message is fixed per kind — the messages too. Both published by
 * Rust, so a title issue crosses the boundary as nothing but a number.
 */
const ISSUE_KINDS = RULE_CONSTANTS.filenameIssueKinds as readonly FilenameIssueKind[];
const TITLE_ISSUE_KINDS = RULE_CONSTANTS.titleIssueKinds as readonly FilenameIssueKind[];
const TITLE_ISSUE_MESSAGES = RULE_CONSTANTS.titleIssueMessages as readonly string[];

function titleIssue(index: number): FilenameIssue {
  return { kind: TITLE_ISSUE_KINDS[index], message: TITLE_ISSUE_MESSAGES[index] };
}

/**
 * The folder validators carry a context-dependent message per issue, so each
 * one crosses as `[kindIndex, byteLength]` plus its own bytes.
 */
function readIssues(count: number): FilenameIssue[] {
  const messages = outTextParts(count, 2, 1);
  const numbers = outWords();
  const base = outAt(0);
  const issues: FilenameIssue[] = new Array<FilenameIssue>(count);
  for (let index = 0; index < count; index += 1) {
    issues[index] = { kind: ISSUE_KINDS[numbers[base + index * 2]], message: messages[index] };
  }
  return issues;
}

/** Collect a list-shaped rule's arguments: a leading string, then the rest. */
function withLeading(first: string, rest: Iterable<string>): string[] {
  const parts = [first];
  for (const item of rest) parts.push(item);
  return parts;
}

/** True if `name` (sans extension) is a Windows-reserved device name. */
export function isWindowsReservedName(name: string): boolean {
  return flatOps().isWindowsReservedName(writeInput(name)) !== 0;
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
  if (title.length <= GUARD_LIMIT && IDENTITY_SAFE_TITLE_RE.test(title)) return title;
  const cached = sanitized.get(title);
  if (cached !== undefined) return cached;
  // -1 means the rule changed nothing, so the string never crosses back.
  const result = flatOps().sanitizeTitle(writeInput(title)) < 0 ? title : outText();
  return sanitized.set(title, result);
}

/**
 * Validate a title and return a list of specific issues found.
 * Does NOT modify the title — use sanitizeTitle() for that.
 */
export function validateTitle(title: string): FilenameIssue[] {
  if (title.length <= GUARD_LIMIT && IDENTITY_SAFE_TITLE_RE.test(title)) return [];
  const cached = validated.get(title);
  const kinds = cached ?? validateTitleKinds(title);
  // Fresh objects every time: `FilenameIssue[]` is a plain mutable array and
  // callers may treat it as one, so the cache holds the kind indices only.
  const issues: FilenameIssue[] = new Array<FilenameIssue>(kinds.length);
  for (let index = 0; index < kinds.length; index += 1) issues[index] = titleIssue(kinds[index]);
  return issues;
}

function validateTitleKinds(title: string): number[] {
  const count = flatOps().validateTitle(writeInput(title));
  const numbers = outWords();
  const base = outAt(0);
  const kinds: number[] = new Array<number>(count);
  for (let index = 0; index < count; index += 1) kinds[index] = numbers[base + index];
  return validated.set(title, kinds);
}

/** Convenience: returns true if the title has no validation issues. */
export function isValidTitle(title: string): boolean {
  if (title.length <= GUARD_LIMIT && IDENTITY_SAFE_TITLE_RE.test(title)) return true;
  return flatOps().isValidTitle(writeInput(title)) !== 0;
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
  return readIssues(flatOps().validateFolderName(writeInput(name)));
}

/** Convenience: returns true if the folder name has no validation issues. */
export function isValidFolderName(name: string): boolean {
  return flatOps().isValidFolderName(writeInput(name)) !== 0;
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
  const parts = withLeading(name, siblings);
  return flatOps().hasCaseInsensitiveSiblingCollision(writeInputList(parts), parts.length) !== 0;
}

/**
 * Validate a relative folder path: each component is a valid folder name,
 * total depth doesn't exceed MAX_FOLDER_DEPTH, no `.` / `..` / empty.
 */
export function validateFolderPath(relPath: string): FilenameIssue[] {
  return readIssues(flatOps().validateFolderPath(writeInput(relPath)));
}

/** Returns true if a relative folder path is valid. */
export function isValidFolderPath(relPath: string): boolean {
  return flatOps().isValidFolderPath(writeInput(relPath)) !== 0;
}

/**
 * Compute the folder depth of a relative path (number of folder
 * components above the leaf — a flat note has depth 0). `relPath` is
 * the relative path of the note WITHOUT the `.md` extension; the leaf
 * filename is excluded from the count.
 */
export function pathDepth(relPath: string): number {
  return flatOps().pathDepth(writeInput(relPath));
}
