// Wikilink rules.
//
// PROJECTION, NOT AN IMPLEMENTATION: forwards to `futo_notes_model::wikilinks`
// through the wasm module in `crates/futo-notes-wasm`. The exported names,
// signatures, and behavior are unchanged, so every caller
// (wikilinkDecorations.ts, wikilinkAutocomplete.ts, localNoteStore.ts, the
// tests beside this file) is untouched.

import { RULE_CONSTANTS } from '@futo-notes/editor/wasm';
import {
  flatOps,
  outAt,
  outText,
  outWords,
  writeInput,
  writeInputList,
} from '@futo-notes/editor/wasm/flat';

/**
 * Built from the pattern Rust publishes beside the rule. Callers that iterate
 * it clone the source rather than reusing `lastIndex`, as before.
 */
export const WIKILINK_RE = new RegExp(
  RULE_CONSTANTS.wikilinkRegexPattern,
  RULE_CONSTANTS.wikilinkRegexFlags,
);

/** Collect a list-shaped rule's arguments: the leading ones, then the rest. */
function args(leading: readonly string[], rest: Iterable<string>): string[] {
  const parts = leading.slice();
  for (const item of rest) parts.push(item);
  return parts;
}

export function noteIdLeaf(id: string): string {
  flatOps().noteIdLeaf(writeInput(id));
  return outText();
}

export function shortestUniqueSuffix(targetId: string, allIds: Iterable<string>): string {
  const parts = args([targetId], allIds);
  flatOps().shortestUniqueSuffix(writeInputList(parts), parts.length);
  return outText();
}

export function resolveWikilink(target: string, allIds: Iterable<string>): string | null {
  // The rule always resolves to one of the ids it was handed, so it answers
  // with that id's POSITION and no string crosses the boundary — see
  // `resolve_wikilink_index` in futo-notes-model. -1 means "unresolved".
  const ids: string[] = Array.isArray(allIds) ? (allIds as string[]) : Array.from(allIds);
  const parts = args([target], ids);
  const index = flatOps().resolveWikilink(writeInputList(parts), parts.length);
  return index < 0 ? null : ids[index];
}

export interface WikilinkOccurrence {
  /** Offset of the `[[`, in UTF-16 code units. */
  start: number;
  /** Offset just past the `]]`, in UTF-16 code units. */
  end: number;
  target: string;
}

export function findWikilinks(text: string): WikilinkOccurrence[] {
  const count = flatOps().findWikilinks(writeInput(text));
  const offsets = outWords();
  const base = outAt(0);
  const out: WikilinkOccurrence[] = new Array<WikilinkOccurrence>(count);
  for (let index = 0; index < count; index += 1) {
    const start = offsets[base + index * 2];
    const end = offsets[base + index * 2 + 1];
    // The target is exactly the text between the brackets, so it is sliced
    // here rather than copied across — see the Rust `findWikilinks` doc.
    out[index] = { start, end, target: text.slice(start + 2, end - 2) };
  }
  return out;
}

export function rewriteWikilinks(
  text: string,
  oldId: string,
  newId: string,
  allIds: Iterable<string>,
): { text: string; rewrites: number } {
  const parts = args([text, oldId, newId], allIds);
  const rewrites = flatOps().rewriteWikilinks(writeInputList(parts), parts.length);
  return { text: outText(), rewrites };
}
