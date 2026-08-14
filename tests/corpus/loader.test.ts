import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';

import { afterAll, describe, expect, it } from 'vitest';

import { loadCorpus, normalizeLineEndings, type CorpusDoc } from './loader.ts';

const DIR = mkdtempSync(join(tmpdir(), 'corpus-loader-'));
afterAll(() => rmSync(DIR, { recursive: true, force: true }));

function record(id: string, body: string, title = `title ${id}`) {
  return JSON.stringify({ content_hash: id, title, body, license: 'MIT' });
}

function writeJsonl(name: string, lines: string[], { gzip = false } = {}) {
  const path = join(DIR, name);
  const text = lines.join('\n') + '\n';
  writeFileSync(path, gzip ? gzipSync(Buffer.from(text, 'utf8')) : text);
  return path;
}

async function collect(iterable: AsyncIterable<CorpusDoc>) {
  const out: CorpusDoc[] = [];
  for await (const doc of iterable) out.push(doc);
  return out;
}

describe('loadCorpus', () => {
  it('reads plain .jsonl into {id, title, body}', async () => {
    const path = writeJsonl('plain.jsonl', [record('a', 'alpha'), record('b', 'beta')]);
    expect(await collect(loadCorpus(path))).toEqual([
      { id: 'a', title: 'title a', body: 'alpha' },
      { id: 'b', title: 'title b', body: 'beta' },
    ]);
  });

  it('reads gzipped .jsonl.gz identically', async () => {
    const path = writeJsonl('zipped.jsonl.gz', [record('a', 'alpha'), record('b', 'beta')], {
      gzip: true,
    });
    expect((await collect(loadCorpus(path))).map((d) => d.id)).toEqual(['a', 'b']);
  });

  it('applies offset then max', async () => {
    const path = writeJsonl(
      'window.jsonl',
      ['a', 'b', 'c', 'd', 'e'].map((id) => record(id, id)),
    );
    expect((await collect(loadCorpus(path, { offset: 1, max: 2 }))).map((d) => d.id)).toEqual([
      'b',
      'c',
    ]);
  });

  it('yields nothing for max: 0 without opening a stream', async () => {
    expect(await collect(loadCorpus(join(DIR, 'does-not-exist.jsonl'), { max: 0 }))).toEqual([]);
  });

  it('stops early rather than draining the file when max is reached', async () => {
    const path = writeJsonl(
      'early.jsonl',
      Array.from({ length: 1000 }, (_, i) => record(String(i), 'x')),
    );
    expect((await collect(loadCorpus(path, { max: 3 }))).length).toBe(3);
  });

  it('skips blank lines', async () => {
    const path = writeJsonl('blank.jsonl', [record('a', 'alpha'), '', '   ', record('b', 'beta')]);
    expect((await collect(loadCorpus(path))).map((d) => d.id)).toEqual(['a', 'b']);
  });

  it('preserves the body byte-for-byte, including CRLF, NUL and U+2028', async () => {
    const body = 'line1\r\nline2\u0000tail\u2028x';
    const path = writeJsonl('exotic.jsonl', [record('a', body)]);
    expect((await collect(loadCorpus(path)))[0].body).toBe(body);
  });

  it('throws (never silently drops) on a malformed line', async () => {
    const path = writeJsonl('broken.jsonl', [record('a', 'alpha'), '{not json']);
    await expect(collect(loadCorpus(path))).rejects.toThrow(/line 2: not valid JSON/);
  });

  it('throws when a record has no content_hash', async () => {
    const path = writeJsonl('nohash.jsonl', [JSON.stringify({ title: 't', body: 'b' })]);
    await expect(collect(loadCorpus(path))).rejects.toThrow(/'content_hash'/);
  });

  it('throws when a record has no body', async () => {
    const path = writeJsonl('nobody.jsonl', [JSON.stringify({ content_hash: 'a', title: 't' })]);
    await expect(collect(loadCorpus(path))).rejects.toThrow(/'body'/);
  });

  it('defaults a missing title to the empty string', async () => {
    const path = writeJsonl('notitle.jsonl', [JSON.stringify({ content_hash: 'a', body: 'b' })]);
    expect((await collect(loadCorpus(path)))[0].title).toBe('');
  });
});

describe('normalizeLineEndings', () => {
  it('folds CRLF and lone CR to LF', () => {
    expect(normalizeLineEndings('a\r\nb\rc\nd')).toBe('a\nb\nc\nd');
  });

  it('leaves U+2028 / U+2029 alone - CM6 does not treat them as line breaks', () => {
    expect(normalizeLineEndings('a\u2028b\u2029c')).toBe('a\u2028b\u2029c');
  });

  it('is idempotent', () => {
    const once = normalizeLineEndings('a\r\n\r\nb');
    expect(normalizeLineEndings(once)).toBe(once);
  });
});
