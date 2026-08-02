// The JavaScript half of the flat call boundary.
//
// Read `crates/futo-notes-wasm/src/arena.rs` first — it defines the protocol
// and explains why it exists. In one line: a rule call is ONE wasm call taking
// integers and returning an integer, with strings moved through reusable
// buffers whose pointers live at a fixed address in linear memory.
//
// Everything below is GENERIC: it knows about buffers, offsets and lengths and
// nothing about titles, tags or wikilinks. A rule wrapper writes its arguments
// with `writeInput`/`writeInputList`, calls its own export DIRECTLY, and reads
// the result with the accessors here.
//
// WHY THE WRAPPERS CALL THE EXPORT THEMSELVES rather than handing it to a
// `call(op, text)` helper: a shared helper's `op(...)` becomes one call site
// that sees a dozen different functions, and V8 turns megamorphic at four.
// Measured, that indirection cost 75 ns per call — more than the entire rule.
// So the helpers stop at the buffer edge and each wrapper owns its own,
// permanently monomorphic, call site.

import { rules, wasmMemory, type Bindings } from './index';

/** Header slot indices — mirrors the `H_*` constants in `arena.rs`. */
const H_IN_PTR = 0;
const H_IN_CAP = 1;
const H_ARGS_PTR = 2;
const H_ARGS_CAP = 3;
const H_I32_PTR = 4;
// Slot 5 is the integer buffer's length. Every caller already knows how many
// entries to read from the op's return value, so nothing reads it.
const H_U8_PTR = 6;
const H_U8_LEN = 7;
const HEADER_SLOTS = 8;

/**
 * Below this many UTF-16 units a `charCodeAt` loop beats `TextEncoder`.
 * Measured in Node 22: the loop runs at ~0.53 ns/char with no fixed cost,
 * `encodeInto` has a ~65 ns floor and then runs ~25× faster. They cross around
 * 128 characters — roughly where "a note title" stops and "a note body"
 * starts.
 */
const ASCII_LOOP_LIMIT = 128;

/** Worst-case UTF-8 bytes per UTF-16 code unit (a BMP character is 3). */
const MAX_BYTES_PER_UNIT = 3;

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { ignoreBOM: true, fatal: false });

let ops: Bindings | null = null;
let memory: WebAssembly.Memory;
let headerPtr = 0;
let header: Int32Array;
let bytes: Uint8Array;
let words: Int32Array;
/**
 * A view of the input buffer alone, kept so `encodeInto` — which needs a
 * bounded target — does not allocate a fresh `subarray` on every call. Rebuilt
 * only when the buffer moves.
 */
let inputView: Uint8Array;

function rebuildViews(): void {
  bytes = new Uint8Array(memory.buffer);
  words = new Int32Array(memory.buffer);
  header = new Int32Array(memory.buffer, headerPtr, HEADER_SLOTS);
  rebuildInputView();
}

function rebuildInputView(): void {
  inputView = new Uint8Array(memory.buffer, header[H_IN_PTR], header[H_IN_CAP]);
}

function attach(): Bindings {
  const bindings = rules();
  memory = wasmMemory();
  headerPtr = bindings.arenaHeader();
  bytes = new Uint8Array(memory.buffer);
  words = new Int32Array(memory.buffer);
  header = new Int32Array(memory.buffer, headerPtr, HEADER_SLOTS);
  ops = bindings;
  // Nothing is reserved yet, so give the arena its first (and for a note
  // title, only) allocation here rather than on the first keystroke.
  reserve(1024, 8);
  return bindings;
}

/**
 * The rule entry points, with the arena attached. Every wrapper calls this
 * once per rule call and then invokes its own export off the result.
 *
 * It also refreshes the typed-array views when wasm memory has grown: growing
 * detaches the previous `ArrayBuffer`, which is what `byteLength === 0`
 * detects — the same check wasm-bindgen's own glue uses.
 */
export function flatOps(): Bindings {
  if (ops === null) return attach();
  if (bytes.byteLength === 0) rebuildViews();
  return ops;
}

/** Grow the input buffers and re-read the pointers the header publishes. */
function reserve(byteCapacity: number, stringCapacity: number): void {
  // Round up so a growing document does not re-reserve on every keystroke.
  let target = 1024;
  while (target < byteCapacity) target *= 2;
  (ops as Bindings).arenaReserve(target, Math.max(stringCapacity, 8));
  if (bytes.byteLength === 0) rebuildViews();
  else rebuildInputView();
}

/**
 * Write `text` as UTF-8 at `at` bytes into the input buffer and return how
 * many bytes it took. The caller must already have reserved room.
 *
 * The two paths produce identical bytes; the ASCII loop exists only because it
 * is faster below [`ASCII_LOOP_LIMIT`]. It stores a byte only after proving it
 * is < 0x80, which is what lets `arena::input` skip UTF-8 validation.
 */
function writeAt(text: string, at: number): number {
  const units = text.length;
  if (units < ASCII_LOOP_LIMIT) {
    let index = 0;
    for (; index < units; index += 1) {
      const code = text.charCodeAt(index);
      if (code > 0x7f) break;
      inputView[at + index] = code;
    }
    if (index === units) return units;
  }
  return encoder.encodeInto(text, at === 0 ? inputView : inputView.subarray(at)).written;
}

/** Write one string into the input buffer; returns its byte length. */
export function writeInput(text: string): number {
  if (text.length * MAX_BYTES_PER_UNIT > header[H_IN_CAP]) {
    reserve(text.length * MAX_BYTES_PER_UNIT, 0);
  }
  return writeAt(text, 0);
}

/**
 * Write every string in `parts` back to back, plus the UTF-16 length table
 * that tells Rust where each one ends. Returns the total byte length; the
 * op also needs `parts.length`.
 *
 * Lengths rather than a separator: a note id may contain any character, so no
 * byte value would be safe to split on. Room for the whole list is reserved up
 * front, because growing the buffer mid-write would move the bytes already
 * placed.
 */
export function writeInputList(parts: readonly string[]): number {
  let units = 0;
  for (let index = 0; index < parts.length; index += 1) units += parts[index].length;
  if (units * MAX_BYTES_PER_UNIT > header[H_IN_CAP] || parts.length > header[H_ARGS_CAP]) {
    reserve(units * MAX_BYTES_PER_UNIT, parts.length);
  }
  const table = header[H_ARGS_PTR] >> 2;
  let written = 0;
  for (let index = 0; index < parts.length; index += 1) {
    written += writeAt(parts[index], written);
    words[table + index] = parts[index].length;
  }
  return written;
}

// ── Reading the result ──────────────────────────────────────────────────────
//
// Every accessor below describes the buffers the op that JUST ran left behind,
// and is valid only until the next one.
//
// Each one re-checks for a detached buffer first: a rule can grow linear memory
// WHILE IT RUNS (a megabyte note's tag list is built inside the call), which
// invalidates the views the caller refreshed on the way in.

/** The integer buffer, as a view over all of wasm memory. Index from [`outAt`]. */
export function outWords(): Int32Array {
  if (bytes.byteLength === 0) rebuildViews();
  return words;
}

/** Index into [`outWords`] of the current result's `n`th integer. */
export function outAt(n: number): number {
  if (bytes.byteLength === 0) rebuildViews();
  return (header[H_I32_PTR] >> 2) + n;
}

/** The text result, decoded in one call. */
export function outText(): string {
  if (bytes.byteLength === 0) rebuildViews();
  const length = header[H_U8_LEN];
  if (length === 0) return '';
  const start = header[H_U8_PTR];
  return decoder.decode(bytes.subarray(start, start + length));
}

/**
 * The text result split back into `count` strings, using the byte lengths the
 * op left in the integer buffer. The general "several strings out" encoding,
 * for results where no delimiter would be safe. `stride` is how many integers
 * each entry occupies and `offset` which of them is the length, so the caller
 * can interleave another number per entry.
 */
export function outTextParts(count: number, stride = 1, offset = 0): string[] {
  if (bytes.byteLength === 0) rebuildViews();
  const out: string[] = new Array<string>(count);
  const base = header[H_I32_PTR] >> 2;
  let cursor = header[H_U8_PTR];
  for (let index = 0; index < count; index += 1) {
    const end = cursor + words[base + index * stride + offset];
    out[index] = decoder.decode(bytes.subarray(cursor, end));
    cursor = end;
  }
  return out;
}
