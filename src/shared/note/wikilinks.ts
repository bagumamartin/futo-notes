// Wikilink rules.
//
// PROJECTION, NOT AN IMPLEMENTATION: forwards to `futo_notes_model::wikilinks`
// through the wasm module in `crates/futo-notes-wasm`. The exported names,
// signatures, and behavior are unchanged, so every caller
// (wikilinkDecorations.ts, wikilinkAutocomplete.ts, localNoteStore.ts, the
// tests beside this file) is untouched.

import { RULE_CONSTANTS, rules } from '@futo-notes/editor/wasm';

/**
 * Built from the pattern Rust publishes beside the rule. Callers that iterate
 * it clone the source rather than reusing `lastIndex`, as before.
 */
export const WIKILINK_RE = new RegExp(
  RULE_CONSTANTS.wikilinkRegexPattern,
  RULE_CONSTANTS.wikilinkRegexFlags,
);

export function noteIdLeaf(id: string): string {
  return rules().noteIdLeaf(id);
}

export function shortestUniqueSuffix(targetId: string, allIds: Iterable<string>): string {
  return rules().shortestUniqueSuffix(targetId, Array.from(allIds));
}

export function resolveWikilink(target: string, allIds: Iterable<string>): string | null {
  // wasm-bindgen maps Rust's `None` to `undefined`; callers expect `null`.
  return rules().resolveWikilink(target, Array.from(allIds)) ?? null;
}

export interface WikilinkOccurrence {
  /** Offset of the `[[`, in UTF-16 code units. */
  start: number;
  /** Offset just past the `]]`, in UTF-16 code units. */
  end: number;
  target: string;
}

export function findWikilinks(text: string): WikilinkOccurrence[] {
  return rules().findWikilinks(text) as WikilinkOccurrence[];
}

export function rewriteWikilinks(
  text: string,
  oldId: string,
  newId: string,
  allIds: Iterable<string>,
): { text: string; rewrites: number } {
  return rules().rewriteWikilinks(text, oldId, newId, Array.from(allIds)) as {
    text: string;
    rewrites: number;
  };
}
