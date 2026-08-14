// Where to check, and how to pin the exact keystroke once a check fails.
//
// Pure logic, separated from the Playwright orchestration so both halves can be
// unit-tested without a browser.

/**
 * Keystroke counts at which the oracle runs: every `every` keystrokes, plus
 * every newline boundary (a newline is where block structure changes, and
 * block decorations are where stale incremental state hides), plus the end of
 * the document so nothing types unchecked.
 *
 * Values are 1-based counts of characters typed, so `3` means "after typing
 * text[2]".
 */
export function checkpointCounts(text: string, every: number): number[] {
  if (text.length === 0) return [];
  const step = Math.max(1, Math.floor(every));
  const counts = new Set<number>();
  for (let i = 0; i < text.length; i += 1) {
    const n = i + 1;
    if (n % step === 0 || text[i] === '\n') counts.add(n);
  }
  counts.add(text.length);
  return [...counts].sort((a, b) => a - b);
}

/** Consecutive [start, end) slices of `text` between checkpoints. */
export function segmentsBetween(
  text: string,
  counts: number[],
): Array<{ from: number; to: number; text: string }> {
  const out: Array<{ from: number; to: number; text: string }> = [];
  let prev = 0;
  for (const count of counts) {
    if (count <= prev) continue;
    out.push({ from: prev, to: count, text: text.slice(prev, count) });
    prev = count;
  }
  return out;
}

/**
 * First keystroke count in `(low, high]` for which `check` reports a failure.
 *
 * Deliberately a linear scan, not a binary search: a decoration divergence can
 * heal on a later keystroke (an incremental update recomputes the affected
 * range), so the predicate is NOT monotone and bisection would report an index
 * that never diverged. `high - low` is bounded by the checkpoint interval, so
 * linear is cheap. Returns `high` if nothing before it fails — the failure is
 * real, we just could not attribute it earlier.
 */
export async function findFirstFailingKeystroke(
  low: number,
  high: number,
  check: (count: number) => Promise<boolean>,
): Promise<number> {
  for (let n = low + 1; n < high; n += 1) {
    if (!(await check(n))) return n;
  }
  return high;
}

/** ≤ `radius * 2` characters of context around a keystroke, for the report. */
export function textWindow(
  text: string,
  count: number,
  radius = 100,
): { window: string; windowFrom: number } {
  const centre = Math.max(0, Math.min(count, text.length));
  const from = Math.max(0, centre - radius);
  const to = Math.min(text.length, centre + radius);
  return { window: text.slice(from, to), windowFrom: from };
}
