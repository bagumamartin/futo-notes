// The M11 guard: deciding whether a sweep is allowed to exit green.
//
// Extracted from run.ts and unit-tested on purpose. The whole value of a
// corpus sweep is that "no failures" means something, and the way that claim
// goes wrong is not a wrong assertion — it is a run that quietly processed 12
// documents because the corpus path was stale, found nothing, and exited 0.

/** The corpus is 30,995 documents; a full run that saw far fewer is a short read. */
export const EXPECT_MIN_FULL_RUN = 25_000;

export interface VerdictInput {
  processed: number;
  failureCount: number;
  /** `--max N`, when the caller deliberately asked for a bounded slice. */
  max?: number;
  /** `--expect-min N`, an explicit override. */
  expectMin?: number;
}

export interface Verdict {
  code: 0 | 1;
  reason: string;
}

/**
 * How many documents this run had to see.
 *
 * A full run is held to the corpus size. A `--max N` run is a deliberately
 * bounded slice, so its floor is 1 — but `--expect-min` always wins, which is
 * how a scripted smoke run pins its own count instead of trusting the default.
 */
export function resolveExpectedMinimum({
  max,
  expectMin,
}: Pick<VerdictInput, 'max' | 'expectMin'>) {
  if (expectMin !== undefined) return expectMin;
  return max === undefined ? EXPECT_MIN_FULL_RUN : 1;
}

/** Order matters: a short read outranks failures — a partial corpus proves nothing. */
export function sweepVerdict(input: VerdictInput): Verdict {
  const expected = resolveExpectedMinimum(input);
  if (input.processed === 0) {
    return { code: 1, reason: 'processed 0 documents — is the corpus present and readable?' };
  }
  if (input.processed < expected) {
    return {
      code: 1,
      reason:
        `processed ${input.processed} documents but expected at least ${expected} ` +
        '(short read — do not treat this as a clean corpus)',
    };
  }
  if (input.failureCount > 0) {
    return { code: 1, reason: `${input.failureCount} failure(s)` };
  }
  return { code: 0, reason: `${input.processed} documents, no failures` };
}
