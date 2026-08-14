// Delta debugging (Zeller's ddmin) over a failing corpus document.
//
// A cluster representative is typically a 3,000-word real note; the bug in it
// is usually two lines. Shrinking is what turns "doc a286770e... fails" into a
// repro small enough to paste into a markdown-spec case — and, because the
// result is a handful of characters, small enough to publish from a corpus we
// must not redistribute.
//
// Lines first, then characters: line-level ddmin is cheap and gets within a few
// lines of the cause; char-level ddmin is quadratic-ish and only worth running
// on what survives.

export interface ShrinkOptions {
  /** Stop calling the predicate after this many evaluations. */
  budget?: number;
  /** Skip the (much slower) char pass on anything longer than this. */
  maxCharShrink?: number;
}

export interface ShrinkResult {
  text: string;
  /** Predicate evaluations spent. */
  evaluations: number;
  /** True when the budget ran out before ddmin converged. */
  exhausted: boolean;
}

/** Cheap deterministic guard so a flaky predicate cannot spend the whole budget. */
class Budget {
  used = 0;
  constructor(readonly limit: number) {}
  get exhausted() {
    return this.used >= this.limit;
  }
  spend() {
    this.used += 1;
  }
}

/**
 * Classic ddmin: find a 1-minimal subsequence of `units` that still satisfies
 * `test`. Granularity starts at 2 and doubles; each round tries removing every
 * complement before splitting finer.
 */
export async function ddmin<T>(
  units: T[],
  test: (candidate: T[]) => Promise<boolean>,
  budget = new Budget(Number.MAX_SAFE_INTEGER),
): Promise<T[]> {
  let current = units;
  let granularity = 2;

  while (current.length >= 2 && !budget.exhausted) {
    const chunkSize = Math.ceil(current.length / granularity);
    let reduced = false;

    for (let start = 0; start < current.length; start += chunkSize) {
      if (budget.exhausted) break;
      // Complement-first (ddmin's "reduce to complement"): dropping a chunk
      // converges far faster on real inputs than testing each chunk alone.
      const complement = [...current.slice(0, start), ...current.slice(start + chunkSize)];
      if (complement.length === current.length || complement.length === 0) continue;
      budget.spend();
      if (await test(complement)) {
        current = complement;
        granularity = Math.max(granularity - 1, 2);
        reduced = true;
        break;
      }
    }

    if (reduced) continue;
    if (granularity >= current.length) break;
    granularity = Math.min(granularity * 2, current.length);
  }

  return current;
}

/**
 * Shrink `text` to a minimal document that still satisfies `stillFails`.
 *
 * `stillFails` must be specific to ONE failure signature — a predicate that
 * merely asks "does anything fail?" will happily shrink into a different bug.
 */
export async function shrinkDocument(
  text: string,
  stillFails: (candidate: string) => Promise<boolean>,
  { budget = 400, maxCharShrink = 4000 }: ShrinkOptions = {},
): Promise<ShrinkResult> {
  const spend = new Budget(budget);

  // Guard against a predicate that does not actually hold for its own input:
  // ddmin would then "shrink" to the empty document and report a lie.
  spend.spend();
  if (!(await stillFails(text))) {
    return { text, evaluations: spend.used, exhausted: false };
  }

  const lines = text.split('\n');
  const byLine = await ddmin(lines, (candidate) => stillFails(candidate.join('\n')), spend);
  let result = byLine.join('\n');

  if (result.length <= maxCharShrink && !spend.exhausted) {
    const chars = [...result];
    const byChar = await ddmin(chars, (candidate) => stillFails(candidate.join('')), spend);
    result = byChar.join('');
  }

  return { text: result, evaluations: spend.used, exhausted: spend.exhausted };
}
