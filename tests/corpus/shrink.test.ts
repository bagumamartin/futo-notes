import { describe, expect, it } from 'vitest';

import { ddmin, shrinkDocument } from './shrink.ts';

describe('ddmin', () => {
  it('removes everything that is not needed', async () => {
    const units = [1, 2, 3, 4, 5, 6, 7, 8];
    const minimal = await ddmin(units, async (c) => c.includes(3) && c.includes(7));
    expect(minimal).toEqual([3, 7]);
  });

  it('preserves order', async () => {
    const units = 'abcdefgh'.split('');
    const minimal = await ddmin(units, async (c) => c.includes('g') && c.includes('b'));
    expect(minimal).toEqual(['b', 'g']);
  });

  it('leaves an already-minimal input alone', async () => {
    expect(await ddmin([1], async () => true)).toEqual([1]);
    expect(await ddmin([], async () => true)).toEqual([]);
  });

  it('keeps the whole input when every element is needed', async () => {
    const units = [1, 2, 3, 4];
    expect(await ddmin(units, async (c) => c.length === 4)).toEqual(units);
  });

  it('terminates on a predicate that is true for everything', async () => {
    const minimal = await ddmin([1, 2, 3, 4, 5, 6], async () => true);
    expect(minimal.length).toBe(1);
  });
});

describe('shrinkDocument', () => {
  it('reduces a large document to the offending lines', async () => {
    const noise = Array.from({ length: 200 }, (_, i) => `filler line ${i}`);
    const text = [...noise.slice(0, 100), '| a | b |', ...noise.slice(100)].join('\n');
    const result = await shrinkDocument(text, async (c) => c.includes('| a | b |'), {
      maxCharShrink: 0,
    });
    expect(result.text).toBe('| a | b |');
  });

  it('goes down to characters when the line result is small', async () => {
    const text = ['alpha beta', 'gamma delta', 'epsilon'].join('\n');
    const result = await shrinkDocument(text, async (c) => c.includes('mm'));
    expect(result.text).toBe('mm');
  });

  it('returns the input unchanged when the predicate does not hold for it', async () => {
    const text = 'nothing wrong here';
    const result = await shrinkDocument(text, async () => false);
    expect(result.text).toBe(text);
    expect(result.evaluations).toBe(1);
  });

  it('respects the budget and reports exhaustion instead of running forever', async () => {
    const text = Array.from({ length: 5000 }, (_, i) => `line ${i}`).join('\n');
    let calls = 0;
    const result = await shrinkDocument(
      text,
      async (c) => {
        calls += 1;
        return c.includes('line 4999');
      },
      { budget: 12 },
    );
    expect(calls).toBeLessThanOrEqual(12);
    expect(result.exhausted).toBe(true);
    expect(result.text).toContain('line 4999');
  });

  it('never shrinks past the signature the predicate names', async () => {
    // Two independent "bugs" in one document; the predicate names only one.
    const text = ['<!-- bug A -->', 'ordinary text', '| bug B |'].join('\n');
    const result = await shrinkDocument(text, async (c) => c.includes('bug B'));
    expect(result.text).toContain('bug B');
    expect(result.text).not.toContain('bug A');
  });
});
