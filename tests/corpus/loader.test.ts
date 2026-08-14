import { describe, expect, it, beforeAll, afterAll } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import os from 'node:os';
import path from 'node:path';

import { loadCorpus, type CorpusNote } from './loader.ts';

let dir: string;

const RECORDS = [
  { content_hash: 'aaa', title: 'first', body: '# one' },
  { content_hash: 'bbb', title: 'second', body: 'two\nlines' },
  // Unusable: no body. Must be skipped, not fatal.
  { content_hash: 'ccc', title: 'empty', body: '' },
  { content_hash: 'ddd', title: 'fourth', body: 'four' },
];

async function collect(iterable: AsyncIterable<CorpusNote>): Promise<CorpusNote[]> {
  const out: CorpusNote[] = [];
  for await (const item of iterable) out.push(item);
  return out;
}

beforeAll(() => {
  dir = mkdtempSync(path.join(os.tmpdir(), 'corpus-loader-'));
  const jsonl = `${RECORDS.map((r) => JSON.stringify(r)).join('\n')}\n`;
  writeFileSync(path.join(dir, 'notes.jsonl'), jsonl);
  writeFileSync(path.join(dir, 'notes.jsonl.gz'), gzipSync(Buffer.from(jsonl)));
  writeFileSync(path.join(dir, 'ragged.jsonl'), `${JSON.stringify(RECORDS[0])}\n\n{"broken":\n`);
});

afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe('loadCorpus', () => {
  it('maps content_hash/title/body and skips records with no body', async () => {
    const notes = await collect(loadCorpus(path.join(dir, 'notes.jsonl')));
    expect(notes.map((n) => n.id)).toEqual(['aaa', 'bbb', 'ddd']);
    expect(notes[1]).toEqual({ id: 'bbb', title: 'second', body: 'two\nlines' });
  });

  it('reads gzipped corpora identically', async () => {
    const plain = await collect(loadCorpus(path.join(dir, 'notes.jsonl')));
    const gzipped = await collect(loadCorpus(path.join(dir, 'notes.jsonl.gz')));
    expect(gzipped).toEqual(plain);
  });

  it('honours max and stops reading early', async () => {
    const notes = await collect(loadCorpus(path.join(dir, 'notes.jsonl'), { max: 2 }));
    expect(notes.map((n) => n.id)).toEqual(['aaa', 'bbb']);
  });

  it('yields nothing for max <= 0', async () => {
    expect(await collect(loadCorpus(path.join(dir, 'notes.jsonl'), { max: 0 }))).toEqual([]);
  });

  it('survives blank and truncated lines', async () => {
    const notes = await collect(loadCorpus(path.join(dir, 'ragged.jsonl')));
    expect(notes.map((n) => n.id)).toEqual(['aaa']);
  });
});
