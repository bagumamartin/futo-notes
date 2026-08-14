import { describe, expect, it } from 'vitest';

import type { DecoratedRange, ElementKind } from '../../../factory/driver/protocol.ts';
import {
  bucketByKind,
  compareDecorations,
  decorationKey,
  describeComparison,
  divergenceSignature,
  withinViewport,
} from './decorationDiff.ts';

function range(kind: ElementKind, from: number, to: number, replaced = false): DecoratedRange {
  const pos = (p: number) => ({ line: 0, ch: p, pos: p });
  return { from: pos(from), to: pos(to), kind, replaced, classes: [], text: '' };
}

describe('decorationKey', () => {
  it('distinguishes replaced widgets from marks over the same range', () => {
    expect(decorationKey(range('list-marker', 0, 2))).toBe('0..2');
    expect(decorationKey(range('list-marker', 0, 2, true))).toBe('0..2!');
  });
});

describe('withinViewport', () => {
  it('keeps only ranges fully inside the bounds', () => {
    const decorations = [
      range('bold-text', 0, 5),
      range('bold-text', 10, 20),
      range('bold-text', 18, 40),
    ];
    expect(withinViewport(decorations, 8, 30).map((d) => d.from.pos)).toEqual([10]);
  });
});

describe('bucketByKind', () => {
  it('drops unknown kinds and counts duplicates', () => {
    const buckets = bucketByKind([
      range('unknown', 0, 1),
      range('bold-text', 2, 4),
      range('bold-text', 2, 4),
    ]);
    expect(buckets.has('unknown')).toBe(false);
    expect(buckets.get('bold-text')?.get('2..4')).toBe(2);
  });
});

describe('compareDecorations', () => {
  it('reports equality regardless of emission order', () => {
    const a = [range('bold-text', 0, 4), range('heading-marker', 6, 8)];
    const b = [range('heading-marker', 6, 8), range('bold-text', 0, 4)];
    expect(compareDecorations(a, b).equal).toBe(true);
  });

  it('ignores unknown-kind decorations on either side', () => {
    const live = [range('bold-text', 0, 4), range('unknown', 9, 12)];
    const fresh = [range('bold-text', 0, 4)];
    expect(compareDecorations(live, fresh).equal).toBe(true);
  });

  it('names a decoration the live view kept but a fresh render does not produce', () => {
    const live = [range('list-marker', 0, 2, true), range('bold-text', 4, 8)];
    const fresh = [range('bold-text', 4, 8)];
    const comparison = compareDecorations(live, fresh);
    expect(comparison.equal).toBe(false);
    expect(comparison.onlyLive).toEqual([{ kind: 'list-marker', key: '0..2!', count: 1 }]);
    expect(comparison.onlyFresh).toEqual([]);
  });

  it('names a decoration a fresh render produces but the live view is missing', () => {
    const comparison = compareDecorations([], [range('quote-marker', 0, 2)]);
    expect(comparison.onlyFresh).toEqual([{ kind: 'quote-marker', key: '0..2', count: 1 }]);
  });

  it('is a multiset comparison, not a set comparison', () => {
    const live = [range('bold-text', 0, 4), range('bold-text', 0, 4)];
    const fresh = [range('bold-text', 0, 4)];
    const comparison = compareDecorations(live, fresh);
    expect(comparison.equal).toBe(false);
    expect(comparison.onlyLive).toEqual([{ kind: 'bold-text', key: '0..4', count: 1 }]);
  });

  it('treats a moved range as one missing and one extra', () => {
    const comparison = compareDecorations([range('bold-text', 0, 4)], [range('bold-text', 1, 5)]);
    expect(comparison.onlyLive).toEqual([{ kind: 'bold-text', key: '0..4', count: 1 }]);
    expect(comparison.onlyFresh).toEqual([{ kind: 'bold-text', key: '1..5', count: 1 }]);
  });
});

describe('divergenceSignature', () => {
  it('collapses positions so the same bug at different offsets clusters', () => {
    const a = compareDecorations([range('list-marker', 0, 2, true)], []);
    const b = compareDecorations([range('list-marker', 90, 92, true)], []);
    expect(divergenceSignature(a)).toBe('+list-marker');
    expect(divergenceSignature(b)).toBe(divergenceSignature(a));
  });

  it('separates direction and is order-independent', () => {
    const comparison = compareDecorations(
      [range('bold-text', 0, 4)],
      [range('quote-marker', 0, 2), range('list-marker', 3, 4)],
    );
    expect(divergenceSignature(comparison)).toBe('+bold-text,-list-marker,-quote-marker');
  });

  it('is "none" for an equal comparison', () => {
    expect(divergenceSignature(compareDecorations([], []))).toBe('none');
  });
});

describe('describeComparison', () => {
  it('caps the detail line and says how much it dropped', () => {
    const live = Array.from({ length: 9 }, (_, i) => range('bold-text', i * 4, i * 4 + 2));
    const detail = describeComparison(compareDecorations(live, []), 2);
    expect(detail).toContain('stale:');
    expect(detail).toContain('…(+7)');
  });
});
