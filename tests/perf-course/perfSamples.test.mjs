import { describe, expect, it } from 'vitest';
import {
  DROPPED_FRAME_THRESHOLD_MS,
  fractionAbove,
  percentChange,
  percentile,
  summarizeDurations,
} from './perfSamples.mjs';

describe('percentile', () => {
  it('returns an observed sample rather than an interpolation', () => {
    expect(percentile([10, 20, 30, 40], 0.5)).toBe(20);
    expect(percentile([10, 20, 30, 40], 0.95)).toBe(40);
  });

  it('returns the smallest sample at fraction 0 and the largest at 1', () => {
    expect(percentile([5, 1, 9], 0)).toBe(1);
    expect(percentile([5, 1, 9], 1)).toBe(9);
  });

  it('does not depend on the input order', () => {
    expect(percentile([40, 10, 30, 20], 0.5)).toBe(percentile([10, 20, 30, 40], 0.5));
  });

  it('rejects an empty sample set so a leg cannot report a silent green', () => {
    expect(() => percentile([], 0.5)).toThrow('at least one sample');
  });

  it('rejects a non-finite sample', () => {
    expect(() => percentile([1, Number.NaN], 0.5)).toThrow('non-finite sample');
  });

  it('rejects a fraction outside 0..1', () => {
    expect(() => percentile([1, 2], 1.5)).toThrow('within 0..1');
  });
});

describe('summarizeDurations', () => {
  it('reports count, extremes, percentiles, and mean', () => {
    expect(summarizeDurations([4, 1, 3, 2])).toEqual({
      count: 4,
      minMs: 1,
      p50Ms: 2,
      p95Ms: 4,
      maxMs: 4,
      meanMs: 2.5,
    });
  });

  it('handles a single sample', () => {
    expect(summarizeDurations([7])).toEqual({
      count: 1,
      minMs: 7,
      p50Ms: 7,
      p95Ms: 7,
      maxMs: 7,
      meanMs: 7,
    });
  });

  it('rejects an empty sample set', () => {
    expect(() => summarizeDurations([])).toThrow('at least one sample');
  });
});

describe('fractionAbove', () => {
  it('counts only samples strictly above the threshold', () => {
    expect(fractionAbove([10, 40, 50, 20], DROPPED_FRAME_THRESHOLD_MS)).toBe(0.5);
  });

  it('returns 0 when nothing exceeds the threshold', () => {
    expect(fractionAbove([16, 17], DROPPED_FRAME_THRESHOLD_MS)).toBe(0);
  });

  it('rejects an empty sample set', () => {
    expect(() => fractionAbove([], 1)).toThrow('at least one sample');
  });
});

describe('percentChange', () => {
  it('reports a regression as a positive percentage', () => {
    expect(percentChange(100, 125)).toBe(25);
  });

  it('reports an improvement as a negative percentage', () => {
    expect(percentChange(200, 150)).toBe(-25);
  });

  it('returns null when there is no usable baseline', () => {
    expect(percentChange(0, 10)).toBeNull();
    expect(percentChange(undefined, 10)).toBeNull();
    expect(percentChange(10, null)).toBeNull();
  });
});
