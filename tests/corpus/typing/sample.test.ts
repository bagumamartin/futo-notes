import { describe, expect, it } from 'vitest';

import type { CorpusNote } from '../loader.ts';
import { makeRng, partition, sampleCorpus } from './sample.ts';

async function* stream(notes: CorpusNote[]): AsyncIterable<CorpusNote> {
  for (const note of notes) yield note;
}

function corpus(count: number, bodyLength = 40): CorpusNote[] {
  return Array.from({ length: count }, (_, i) => ({
    id: `id-${i}`,
    title: `t${i}`,
    body: 'x'.repeat(bodyLength),
  }));
}

describe('makeRng', () => {
  it('is deterministic per seed and differs across seeds', () => {
    const a = makeRng(7);
    const b = makeRng(7);
    const c = makeRng(8);
    const drawA = [a(), a(), a()];
    expect([b(), b(), b()]).toEqual(drawA);
    expect([c(), c(), c()]).not.toEqual(drawA);
  });

  it('stays in [0, 1)', () => {
    const rng = makeRng(99);
    for (let i = 0; i < 1000; i += 1) {
      const value = rng();
      expect(value).toBeGreaterThanOrEqual(0);
      expect(value).toBeLessThan(1);
    }
  });
});

describe('sampleCorpus', () => {
  it('is reproducible for a seed', async () => {
    const first = await sampleCorpus(stream(corpus(200)), { size: 10, seed: 1337 });
    const second = await sampleCorpus(stream(corpus(200)), { size: 10, seed: 1337 });
    expect(second.map((n) => n.id)).toEqual(first.map((n) => n.id));
  });

  it('draws a different sample for a different seed', async () => {
    const a = await sampleCorpus(stream(corpus(200)), { size: 10, seed: 1 });
    const b = await sampleCorpus(stream(corpus(200)), { size: 10, seed: 2 });
    expect(b.map((n) => n.id)).not.toEqual(a.map((n) => n.id));
  });

  it('returns distinct notes and never more than the population', async () => {
    const sample = await sampleCorpus(stream(corpus(6)), { size: 10, seed: 5 });
    expect(sample).toHaveLength(6);
    expect(new Set(sample.map((n) => n.id)).size).toBe(6);
  });

  it('samples beyond the head of the stream', async () => {
    // A sampler that just took the first N would be reproducible AND useless.
    const sample = await sampleCorpus(stream(corpus(500)), { size: 20, seed: 42 });
    const indices = sample.map((n) => Number(n.id.slice(3)));
    expect(Math.max(...indices)).toBeGreaterThan(100);
  });

  it('skips notes shorter than minBodyLength', async () => {
    const mixed = [
      { id: 'short', title: '', body: 'ab' },
      ...corpus(3).map((n, i) => ({ ...n, id: `long-${i}` })),
    ];
    const sample = await sampleCorpus(stream(mixed), { size: 10, seed: 3, minBodyLength: 16 });
    expect(sample.map((n) => n.id)).not.toContain('short');
    expect(sample).toHaveLength(3);
  });

  it('returns nothing for a non-positive size', async () => {
    expect(await sampleCorpus(stream(corpus(10)), { size: 0, seed: 1 })).toEqual([]);
  });
});

describe('partition', () => {
  it('spreads items round-robin across lanes', () => {
    expect(partition([1, 2, 3, 4, 5], 2)).toEqual([
      [1, 3, 5],
      [2, 4],
    ]);
  });

  it('never creates more lanes than items', () => {
    expect(partition([1, 2], 8)).toEqual([[1], [2]]);
  });

  it('always creates at least one lane', () => {
    expect(partition([], 4)).toEqual([[]]);
  });
});
