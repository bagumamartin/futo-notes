// Streaming reader for the real-world markdown corpus that lives OUTSIDE this
// repo (`~/Developer/futo-notes-ml/dataset/`). Corpus text is other people's
// notes: it is read at run time and never committed here, and reports built
// from it store hashes and short windows, never bodies.
//
// Contract (kept deliberately tiny so every corpus tier shares one loader):
//
//   loadCorpus(path, { max }) -> AsyncIterable<CorpusNote>
//
// Handles `.jsonl` and gzipped `.jsonl.gz` transparently, streams line by line
// (the full corpus is ~31k notes / 34 MB gzipped — never read it whole), and
// skips records that are unusable rather than aborting the run.

import { createReadStream } from 'node:fs';
import { createGunzip } from 'node:zlib';
import { createInterface } from 'node:readline';

export interface CorpusNote {
  /** Stable identity. The dataset's `content_hash`, which is what reports cite. */
  id: string;
  title: string;
  body: string;
}

export interface LoadCorpusOptions {
  /** Stop after this many usable records. Omit to read the whole file. */
  max?: number;
}

/** A record is usable when it has an id and a non-empty body to type. */
function toNote(raw: unknown): CorpusNote | null {
  if (typeof raw !== 'object' || raw === null) return null;
  const rec = raw as Record<string, unknown>;
  const id = rec.content_hash ?? rec.id;
  const body = rec.body;
  if (typeof id !== 'string' || id.length === 0) return null;
  if (typeof body !== 'string' || body.length === 0) return null;
  const title = typeof rec.title === 'string' ? rec.title : '';
  return { id, title, body };
}

export async function* loadCorpus(
  path: string,
  options: LoadCorpusOptions = {},
): AsyncIterable<CorpusNote> {
  const max = options.max ?? Infinity;
  if (max <= 0) return;

  const file = createReadStream(path);
  const stream = path.endsWith('.gz') ? file.pipe(createGunzip()) : file;
  const lines = createInterface({ input: stream, crlfDelay: Infinity });

  let emitted = 0;
  try {
    for await (const line of lines) {
      if (line.trim().length === 0) continue;
      let parsed: unknown;
      try {
        parsed = JSON.parse(line);
      } catch {
        continue; // a truncated tail line must not kill a 31k-record run
      }
      const note = toNote(parsed);
      if (!note) continue;
      yield note;
      emitted += 1;
      if (emitted >= max) return;
    }
  } finally {
    lines.close();
    file.destroy();
  }
}
