// Streaming reader for the offline notes corpus (a separate repo — its text is
// NEVER committed here). One JSON object per line, optionally gzipped.
//
// The corpus records many fields (source_url, license, pii_flag, …); tier 1
// only needs a stable id, the title, and the body, so that is all this exposes.

import { createReadStream } from 'node:fs';
import { createGunzip } from 'node:zlib';

export interface CorpusDoc {
  /** `content_hash` from the corpus — a sha256 of the body, stable across runs. */
  id: string;
  title: string;
  body: string;
}

export interface LoadOptions {
  /** Stop after this many docs have been yielded. */
  max?: number;
  /** Skip this many docs before yielding the first one. */
  offset?: number;
}

/**
 * CM6 has exactly one line separator: `EditorState`'s text splitter is
 * `/\r\n?|\n/` and `Text.toString()` re-joins with `\n`, so a CRLF document
 * round-trips as LF *by construction* — that is a documented CodeMirror
 * normalization, not an app bug, and asserting on the raw bytes would bury
 * every real mutation under 102 corpus-wide CRLF "failures".
 *
 * So the sweep pre-normalizes line endings the same way the editor does and
 * then demands byte equality on everything else. U+2028/U+2029 are
 * deliberately NOT touched: JS `split(/\r\n?|\n/)` does not treat them as line
 * breaks, so the editor must preserve them verbatim and a change there is a
 * real finding.
 */
export function normalizeLineEndings(text: string): string {
  return text.replace(/\r\n?/g, '\n');
}

function toDoc(record: unknown, lineNumber: number): CorpusDoc {
  if (typeof record !== 'object' || record === null) {
    throw new Error(`corpus line ${lineNumber}: expected a JSON object`);
  }
  const r = record as Record<string, unknown>;
  const id = r.content_hash;
  const body = r.body;
  if (typeof id !== 'string' || id.length === 0) {
    throw new Error(`corpus line ${lineNumber}: missing string field 'content_hash'`);
  }
  if (typeof body !== 'string') {
    throw new Error(`corpus line ${lineNumber}: missing string field 'body'`);
  }
  return { id, title: typeof r.title === 'string' ? r.title : '', body };
}

/**
 * Split a utf8 stream on `\n` only.
 *
 * Deliberately NOT `node:readline`: its line splitter also breaks on U+2028 and
 * U+2029, which JSON.parse is perfectly happy to carry inside a string. The
 * corpus has one document of each, and readline turned them into a truncated
 * record and a hard "not valid JSON" abort that would have taken the whole
 * sweep down. `setEncoding('utf8')` keeps multi-byte sequences intact across
 * chunk boundaries.
 */
async function* jsonLines(stream: NodeJS.ReadableStream): AsyncIterable<string> {
  stream.setEncoding('utf8');
  let buffer = '';
  for await (const chunk of stream) {
    buffer += chunk as string;
    let newline = buffer.indexOf('\n');
    while (newline !== -1) {
      yield buffer.slice(0, newline);
      buffer = buffer.slice(newline + 1);
      newline = buffer.indexOf('\n');
    }
  }
  if (buffer !== '') yield buffer;
}

/**
 * Yield `{id, title, body}` per corpus line. `.gz` is detected by extension.
 *
 * Streaming (never `readFileSync`): the full corpus is ~97 MB of body text and
 * the sweep only ever holds `workers` docs at once.
 */
export async function* loadCorpus(
  path: string,
  { max, offset = 0 }: LoadOptions = {},
): AsyncIterable<CorpusDoc> {
  if (max !== undefined && max <= 0) return;

  const file = createReadStream(path);
  const stream = path.endsWith('.gz') ? file.pipe(createGunzip()) : file;

  let lineNumber = 0;
  let skipped = 0;
  let yielded = 0;
  try {
    for await (const line of jsonLines(stream)) {
      lineNumber += 1;
      if (line.trim() === '') continue;
      if (skipped < offset) {
        skipped += 1;
        continue;
      }
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch (error) {
        throw new Error(
          `corpus line ${lineNumber}: not valid JSON (${error instanceof Error ? error.message : String(error)})`,
        );
      }
      yield toDoc(parsed, lineNumber);
      yielded += 1;
      if (max !== undefined && yielded >= max) return;
    }
  } finally {
    stream.destroy();
    file.destroy();
  }
}
