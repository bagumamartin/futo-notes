import { describe, expect, it } from 'vitest';

import {
  checkpointCounts,
  findFirstFailingKeystroke,
  segmentsBetween,
  textWindow,
} from './checkpoints.ts';

describe('checkpointCounts', () => {
  it('fires every K keystrokes and at the end of the document', () => {
    expect(checkpointCounts('abcdefg', 3)).toEqual([3, 6, 7]);
  });

  it('adds a checkpoint at every newline boundary', () => {
    // '#' 'a' '\n' 'b' — the newline is where block structure changes.
    expect(checkpointCounts('#a\nb', 10)).toEqual([3, 4]);
  });

  it('does not duplicate a checkpoint that is both a multiple and a newline', () => {
    expect(checkpointCounts('ab\ncd', 3)).toEqual([3, 5]);
  });

  it('is empty for empty text', () => {
    expect(checkpointCounts('', 4)).toEqual([]);
  });

  it('checks every keystroke when K is 1 or below', () => {
    expect(checkpointCounts('abc', 0)).toEqual([1, 2, 3]);
  });
});

describe('segmentsBetween', () => {
  it('slices the text into consecutive, gapless segments', () => {
    const text = 'abcdefg';
    const segments = segmentsBetween(text, checkpointCounts(text, 3));
    expect(segments).toEqual([
      { from: 0, to: 3, text: 'abc' },
      { from: 3, to: 6, text: 'def' },
      { from: 6, to: 7, text: 'g' },
    ]);
    expect(segments.map((s) => s.text).join('')).toBe(text);
  });
});

describe('findFirstFailingKeystroke', () => {
  it('pins the first failing keystroke inside the window', async () => {
    const checked: number[] = [];
    const index = await findFirstFailingKeystroke(10, 20, async (n) => {
      checked.push(n);
      return n < 14;
    });
    expect(index).toBe(14);
    expect(checked).toEqual([11, 12, 13, 14]);
  });

  it('scans forward one keystroke at a time — a healing divergence must not be bisected past', async () => {
    // Fails at 12, heals at 13..19, and the checkpoint at 20 caught it again.
    // A binary search would report an index that never diverged.
    const index = await findFirstFailingKeystroke(10, 20, async (n) => n !== 12);
    expect(index).toBe(12);
  });

  it('falls back to the checkpoint itself when nothing before it fails', async () => {
    expect(await findFirstFailingKeystroke(10, 20, async () => true)).toBe(20);
  });

  it('handles an empty window', async () => {
    expect(await findFirstFailingKeystroke(19, 20, async () => true)).toBe(20);
  });
});

describe('textWindow', () => {
  it('returns at most 2 * radius characters around the keystroke', () => {
    const text = 'x'.repeat(1000);
    const { window, windowFrom } = textWindow(text, 500, 100);
    expect(window).toHaveLength(200);
    expect(windowFrom).toBe(400);
  });

  it('clamps at both ends of the document', () => {
    expect(textWindow('abcdef', 1, 100)).toEqual({ window: 'abcdef', windowFrom: 0 });
    expect(textWindow('abcdef', 99, 100)).toEqual({ window: 'abcdef', windowFrom: 0 });
  });
});
