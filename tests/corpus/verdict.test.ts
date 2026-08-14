import { describe, expect, it } from 'vitest';

import { EXPECT_MIN_FULL_RUN, resolveExpectedMinimum, sweepVerdict } from './verdict.ts';

describe('resolveExpectedMinimum', () => {
  it('holds a full run to the corpus size', () => {
    expect(resolveExpectedMinimum({})).toBe(EXPECT_MIN_FULL_RUN);
  });

  it('lets a bounded --max run through on one document', () => {
    expect(resolveExpectedMinimum({ max: 100 })).toBe(1);
  });

  it('always prefers an explicit --expect-min', () => {
    expect(resolveExpectedMinimum({ expectMin: 42 })).toBe(42);
    expect(resolveExpectedMinimum({ max: 100, expectMin: 100 })).toBe(100);
  });
});

describe('sweepVerdict', () => {
  it('passes a full clean run', () => {
    expect(sweepVerdict({ processed: 30_995, failureCount: 0 }).code).toBe(0);
  });

  it('fails an empty corpus rather than calling it clean', () => {
    const verdict = sweepVerdict({ processed: 0, failureCount: 0 });
    expect(verdict.code).toBe(1);
    expect(verdict.reason).toMatch(/processed 0 documents/);
  });

  it('fails a short read even with zero failures — the M11 silent green', () => {
    const verdict = sweepVerdict({ processed: 12, failureCount: 0 });
    expect(verdict.code).toBe(1);
    expect(verdict.reason).toMatch(/short read/);
  });

  it('reports the short read ahead of the failures, because a partial corpus proves nothing', () => {
    expect(sweepVerdict({ processed: 12, failureCount: 5 }).reason).toMatch(/short read/);
  });

  it('fails on any failure in an otherwise complete run', () => {
    const verdict = sweepVerdict({ processed: 30_995, failureCount: 1 });
    expect(verdict.code).toBe(1);
    expect(verdict.reason).toMatch(/1 failure/);
  });

  it('does not apply the full-run floor to an explicitly bounded slice', () => {
    expect(sweepVerdict({ processed: 100, failureCount: 0, max: 100 }).code).toBe(0);
  });

  it('honours an explicit floor over the bounded-slice exemption', () => {
    expect(sweepVerdict({ processed: 3, failureCount: 0, max: 100, expectMin: 100 }).code).toBe(1);
  });
});
