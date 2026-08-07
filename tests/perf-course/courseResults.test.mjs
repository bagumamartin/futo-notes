import { describe, expect, it } from 'vitest';
import {
  buildRunSummary,
  findComparableHistoryEntry,
  formatComparisonTable,
} from './courseResults.mjs';

function repetition(legs) {
  return { legs };
}

describe('buildRunSummary', () => {
  it('takes the median headline across repetitions', () => {
    const summary = buildRunSummary([
      repetition([{ name: 'open-monster', headline: { label: 'p50', value: 100, unit: 'ms' } }]),
      repetition([{ name: 'open-monster', headline: { label: 'p50', value: 300, unit: 'ms' } }]),
      repetition([{ name: 'open-monster', headline: { label: 'p50', value: 200, unit: 'ms' } }]),
    ]);

    expect(summary['open-monster']).toEqual({ label: 'p50', unit: 'ms', value: 200 });
  });

  it('records a skipped leg with its reason instead of a value', () => {
    const summary = buildRunSummary([
      repetition([{ name: 'search-ui', skipped: { reason: 'popup not drivable' } }]),
    ]);

    expect(summary['search-ui']).toEqual({
      label: null,
      unit: null,
      value: null,
      skipped: 'popup not drivable',
    });
  });
});

describe('findComparableHistoryEntry', () => {
  const current = { hostname: 'mac', courseVersion: 1, seed: 1, noteCount: 5000 };

  it('returns the newest entry from the same machine, course, and vault', () => {
    const entries = [
      { ...current, startedAtIso: 'older' },
      { ...current, startedAtIso: 'newer' },
    ];

    expect(findComparableHistoryEntry(entries, current)?.startedAtIso).toBe('newer');
  });

  it('ignores entries from another machine, course version, or vault', () => {
    const entries = [
      { ...current, hostname: 'other' },
      { ...current, courseVersion: 2 },
      { ...current, noteCount: 500 },
    ];

    expect(findComparableHistoryEntry(entries, current)).toBeNull();
  });

  it('returns null when there is no history', () => {
    expect(findComparableHistoryEntry([], current)).toBeNull();
  });
});

describe('formatComparisonTable', () => {
  const previous = {
    startedAtIso: '2026-08-07T00:00:00.000Z',
    gitCommit: 'abc1234',
    gitDirty: false,
    legs: { 'cold-start': { label: 'notes loaded', unit: 'ms', value: 1000 } },
  };

  it('reports the percentage change per leg', () => {
    const table = formatComparisonTable(previous, {
      legs: { 'cold-start': { label: 'notes loaded', unit: 'ms', value: 1250 } },
    });

    expect(table).toContain('1000.0 ms');
    expect(table).toContain('1250.0 ms');
    expect(table).toContain('+25.0%');
  });

  it('prints an em dash when a leg has no baseline', () => {
    const table = formatComparisonTable(previous, {
      legs: { 'list-scroll': { label: 'frame p95', unit: 'ms', value: 20 } },
    });

    expect(table).toMatch(/list-scroll.*—/);
  });

  it('shows a skipped leg as skipped rather than as a number', () => {
    const table = formatComparisonTable(previous, {
      legs: { 'search-ui': { label: null, unit: null, value: null, skipped: 'not drivable' } },
    });

    expect(table).toContain('skipped: not drivable');
  });
});
