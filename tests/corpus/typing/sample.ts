// Reproducible sampling over a streamed corpus.
//
// The corpus is far bigger than a run, and a run has to be repeatable from its
// seed alone ("re-run doc 7 of seed 1337") — so sampling is seeded reservoir
// sampling: one pass, bounded memory, no need to know the population size up
// front, and identical output for identical (seed, file) pairs.

import type { CorpusNote } from '../loader.ts';

/**
 * mulberry32 — small, fast, well-distributed 32-bit PRNG. Chosen over
 * Math.random because a corpus run's whole value is being able to reproduce
 * a failure from the seed printed in the report.
 */
export function makeRng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export interface SampleOptions {
  size: number;
  seed: number;
  /** Skip notes shorter than this — a 3-character note proves nothing. */
  minBodyLength?: number;
}

/**
 * Reservoir-sample `size` notes from an async stream. Deterministic in
 * (seed, stream order); the result is returned in reservoir order, which is
 * itself a seeded shuffle, so a truncated run still covers the corpus evenly.
 */
export async function sampleCorpus(
  notes: AsyncIterable<CorpusNote>,
  { size, seed, minBodyLength = 1 }: SampleOptions,
): Promise<CorpusNote[]> {
  if (size <= 0) return [];
  const rng = makeRng(seed);
  const reservoir: CorpusNote[] = [];
  let seen = 0;

  for await (const note of notes) {
    if (note.body.length < minBodyLength) continue;
    seen += 1;
    if (reservoir.length < size) {
      reservoir.push(note);
      continue;
    }
    // Draw for every candidate, in order, so the sequence of draws (and hence
    // the result) depends only on the seed and the stream.
    const j = Math.floor(rng() * seen);
    if (j < size) reservoir[j] = note;
  }
  return reservoir;
}

/** Split a sample into `workers` interleaved partitions (round-robin). */
export function partition<T>(items: T[], workers: number): T[][] {
  const n = Math.max(1, Math.min(workers, items.length || 1));
  const out: T[][] = Array.from({ length: n }, () => []);
  items.forEach((item, i) => out[i % n].push(item));
  return out;
}
