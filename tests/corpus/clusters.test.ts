import { describe, expect, it } from 'vitest';

import {
  clusterFailures,
  describeCodePoint,
  excerptAround,
  normalizeErrorMessage,
  roundTripSignature,
  type Failure,
} from './clusters.ts';

function failure(over: Partial<Failure> = {}): Failure {
  return {
    id: 'hash',
    check: 'layout-invariant',
    signature: 'sig',
    detail: 'detail',
    excerpt: 'excerpt',
    ...over,
  };
}

describe('describeCodePoint', () => {
  it('names a codepoint by its hex value', () => {
    expect(describeCodePoint('a', 0)).toBe('U+0061');
    expect(describeCodePoint('\u0000', 0)).toBe('U+0000');
    expect(describeCodePoint('\u2028', 0)).toBe('U+2028');
  });

  it('reports EOF past the end, so a truncation is describable', () => {
    expect(describeCodePoint('ab', 5)).toBe('EOF');
    expect(describeCodePoint('', 0)).toBe('EOF');
  });
});

describe('normalizeErrorMessage', () => {
  it('collapses per-document numbers so one bug is one cluster', () => {
    expect(normalizeErrorMessage('Invalid position 4213 in document of length 9001')).toBe(
      normalizeErrorMessage('Invalid position 7 in document of length 12'),
    );
  });

  it('collapses quoted text, urls and paths', () => {
    expect(normalizeErrorMessage('Cannot read "someNote" at http://localhost:5251/x')).toBe(
      normalizeErrorMessage("Cannot read 'other' at http://localhost:9999/y"),
    );
    expect(normalizeErrorMessage('failed in /home/a/b/c.ts')).toContain('<path>');
  });

  it('keeps only the first line and trims', () => {
    expect(normalizeErrorMessage('  boom \n    at foo (bar.js)\n    at baz')).toBe('boom');
  });

  it('keeps genuinely different errors apart', () => {
    expect(normalizeErrorMessage('RangeError: bad')).not.toBe(
      normalizeErrorMessage('TypeError: bad'),
    );
  });
});

describe('roundTripSignature', () => {
  it('names the substitution, not the position', () => {
    const early = roundTripSignature({
      at: 2,
      expected: 'ab\u0000d',
      actual: 'ab\uFFFDd',
      expectedLength: 4,
      actualLength: 4,
    });
    const late = roundTripSignature({
      at: 900,
      expected: 'x'.repeat(900) + '\u0000',
      actual: 'x'.repeat(900) + '\uFFFD',
      expectedLength: 901,
      actualLength: 901,
    });
    // Different positions, same underlying bug.
    expect(early.startsWith('U+0000->U+FFFD')).toBe(true);
    expect(late.startsWith('U+0000->U+FFFD')).toBe(true);
  });

  it('distinguishes a truncation from a substitution', () => {
    const truncated = roundTripSignature({
      at: 2,
      expected: 'ab\u0000',
      actual: 'ab',
      expectedLength: 3,
      actualLength: 2,
    });
    expect(truncated).toBe('U+0000->EOF (shorter)');
  });

  it('distinguishes an insertion', () => {
    expect(
      roundTripSignature({
        at: 1,
        expected: 'ab',
        actual: 'axb',
        expectedLength: 2,
        actualLength: 3,
      }),
    ).toBe('U+0062->U+0078 (longer)');
  });
});

describe('clusterFailures', () => {
  it('groups by (check, signature) and sorts by count', () => {
    const clusters = clusterFailures([
      failure({ id: '1', signature: 'a' }),
      failure({ id: '2', signature: 'b' }),
      failure({ id: '3', signature: 'a' }),
      failure({ id: '4', signature: 'a' }),
    ]);
    expect(clusters.map((c) => [c.signature, c.count])).toEqual([
      ['a', 3],
      ['b', 1],
    ]);
  });

  it('keeps the same signature under different checks apart', () => {
    const clusters = clusterFailures([
      failure({ check: 'exception', signature: 'boom' }),
      failure({ check: 'timeout', signature: 'boom' }),
    ]);
    expect(clusters).toHaveLength(2);
  });

  it('caps the ids it keeps per cluster', () => {
    const clusters = clusterFailures(
      Array.from({ length: 50 }, (_, i) => failure({ id: String(i) })),
      { idsPerCluster: 3 },
    );
    expect(clusters[0].ids).toEqual(['0', '1', '2']);
    expect(clusters[0].count).toBe(50);
  });

  it('is deterministic for equal counts', () => {
    const input = [
      failure({ signature: 'z' }),
      failure({ signature: 'a' }),
      failure({ signature: 'm' }),
    ];
    expect(clusterFailures(input).map((c) => c.signature)).toEqual(['a', 'm', 'z']);
  });

  it('returns nothing for no failures', () => {
    expect(clusterFailures([])).toEqual([]);
  });
});

describe('excerptAround', () => {
  it('bounds the excerpt and marks the cuts', () => {
    const text = 'x'.repeat(500);
    const excerpt = excerptAround(text, 250, 10);
    expect(excerpt).toBe('...' + 'x'.repeat(20) + '...');
  });

  it('does not mark cuts it did not make', () => {
    expect(excerptAround('abc', 1, 10)).toBe('abc');
  });
});
