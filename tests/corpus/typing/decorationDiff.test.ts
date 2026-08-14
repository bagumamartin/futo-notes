import { describe, expect, it } from 'vitest';

import type { DecoratedRange, ElementKind } from '../../../factory/driver/protocol.ts';
import {
  bucketByKind,
  coalesce,
  EXCLUDED_KINDS,
  compareDecorations,
  describeComparison,
  divergenceSignature,
  withinViewport,
} from './decorationDiff.ts';

function range(kind: ElementKind, from: number, to: number, replaced = false): DecoratedRange {
  const pos = (p: number) => ({ line: 0, ch: p, pos: p });
  return { from: pos(from), to: pos(to), kind, replaced, classes: [], text: '' };
}

describe('coalesce', () => {
  it('merges touching and overlapping ranges into maximal runs', () => {
    expect(
      coalesce([range('bold-text', 0, 1), range('bold-text', 1, 2), range('bold-text', 5, 9)]),
    ).toEqual(['0..2', '5..9']);
  });

  it('is order-independent', () => {
    expect(coalesce([range('bold-text', 5, 9), range('bold-text', 0, 2)])).toEqual([
      '0..2',
      '5..9',
    ]);
  });

  it('keeps a gap of even one position', () => {
    expect(coalesce([range('bold-text', 0, 2), range('bold-text', 3, 5)])).toEqual([
      '0..2',
      '3..5',
    ]);
  });

  it('absorbs a range fully contained in another', () => {
    expect(coalesce([range('bold-text', 0, 10), range('bold-text', 3, 5)])).toEqual(['0..10']);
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
  it('drops unknown kinds', () => {
    const buckets = bucketByKind([range('unknown', 0, 1), range('bold-text', 2, 4)]);
    expect(buckets.has('unknown')).toBe(false);
    expect([...(buckets.get('bold-text') ?? []).keys()]).toEqual(['2..4']);
  });

  it('drops the kinds the scratch-view oracle cannot speak for', () => {
    // table-widget: interactiveTableEditor's focus flag comes from focus
    // EVENTS, so a freshly created state always believes it is unfocused.
    expect([...EXCLUDED_KINDS].sort()).toEqual(['table-widget', 'unknown']);
    const buckets = bucketByKind([range('table-widget', 0, 40, true)]);
    expect(buckets.size).toBe(0);
  });

  it('never coalesces a replaced widget into a mark over the same text', () => {
    const buckets = bucketByKind([range('list-marker', 0, 2, true), range('list-marker', 2, 4)]);
    expect([...(buckets.get('list-marker!') ?? []).keys()]).toEqual(['0..2']);
    expect([...(buckets.get('list-marker') ?? []).keys()]).toEqual(['2..4']);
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
    expect(comparison.onlyLive).toEqual([{ kind: 'list-marker!', key: '0..2', count: 1 }]);
    expect(comparison.onlyFresh).toEqual([]);
  });

  it('names a decoration a fresh render produces but the live view is missing', () => {
    const comparison = compareDecorations([], [range('quote-marker', 0, 2)]);
    expect(comparison.onlyFresh).toEqual([{ kind: 'quote-marker', key: '0..2', count: 1 }]);
  });

  it('is blind to DOM fragmentation — the noise that would swamp a corpus run', () => {
    // Typing `#` then ` ` leaves the live view with two adjacent heading-marker
    // spans where a fresh render emits one. Same positions, same kind: equal.
    const live = [range('heading-marker', 0, 1), range('heading-marker', 1, 2)];
    const fresh = [range('heading-marker', 0, 2)];
    expect(compareDecorations(live, fresh).equal).toBe(true);
  });

  it('still catches a decoration that covers one position too few', () => {
    const live = [range('heading-marker', 0, 1)];
    const fresh = [range('heading-marker', 0, 2)];
    const comparison = compareDecorations(live, fresh);
    expect(comparison.equal).toBe(false);
    expect(comparison.onlyLive).toEqual([{ kind: 'heading-marker', key: '0..1', count: 1 }]);
    expect(comparison.onlyFresh).toEqual([{ kind: 'heading-marker', key: '0..2', count: 1 }]);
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
    expect(divergenceSignature(a)).toBe('+list-marker!');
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
