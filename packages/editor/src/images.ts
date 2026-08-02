// Image filename rules.
//
// PROJECTION, NOT AN IMPLEMENTATION: the extension set and the predicate both
// come from `futo_notes_core::image` via the wasm module in
// `crates/futo-notes-wasm` (the set at build time, the predicate at call
// time).

import { RULE_CONSTANTS } from './wasm';
import { flatOps, writeInput } from './wasm/flat';

/** Image extensions accepted by the editor and note vault. */
export const IMAGE_EXTENSIONS: readonly string[] = RULE_CONSTANTS.imageExtensions;

/** Check whether a filename has an accepted image extension. */
export function isImageFilename(filename: string): boolean {
  return flatOps().isImageFilename(writeInput(filename)) !== 0;
}
