// Pure sample statistics for the desktop perf obstacle course. No I/O and no
// bridge access: the legs collect raw millisecond samples, these functions
// turn them into the numbers the course reports and compares run to run.

/** A frame slower than this misses the 30fps budget (1000 / 29.94). */
export const DROPPED_FRAME_THRESHOLD_MS = 33.4;

/**
 * Nearest-rank percentile: every reported value is an actually observed
 * sample, never an interpolation between two. `fraction` is 0..1.
 */
export function percentile(samples, fraction) {
  assertSamples(samples, 'percentile');
  if (!(fraction >= 0 && fraction <= 1)) {
    throw new Error(`percentile fraction must be within 0..1, got ${fraction}`);
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const rank = Math.ceil(fraction * sorted.length);
  return sorted[Math.min(Math.max(rank, 1), sorted.length) - 1];
}

export function summarizeDurations(samples) {
  assertSamples(samples, 'summarizeDurations');
  const sorted = [...samples].sort((a, b) => a - b);
  const total = sorted.reduce((sum, value) => sum + value, 0);
  return {
    count: sorted.length,
    minMs: sorted[0],
    p50Ms: percentile(sorted, 0.5),
    p95Ms: percentile(sorted, 0.95),
    maxMs: sorted[sorted.length - 1],
    meanMs: total / sorted.length,
  };
}

/** Share of samples strictly above `threshold`, as a 0..1 fraction. */
export function fractionAbove(samples, threshold) {
  assertSamples(samples, 'fractionAbove');
  return samples.filter((value) => value > threshold).length / samples.length;
}

/**
 * Percent change from `previous` to `current`. Returns null when there is no
 * usable baseline, so a comparison table can print "—" instead of Infinity.
 */
export function percentChange(previous, current) {
  if (typeof previous !== 'number' || typeof current !== 'number') return null;
  if (!Number.isFinite(previous) || !Number.isFinite(current) || previous === 0) return null;
  return ((current - previous) / previous) * 100;
}

function assertSamples(samples, label) {
  if (!Array.isArray(samples) || samples.length === 0) {
    throw new Error(`${label} requires at least one sample`);
  }
  const bad = samples.find((value) => typeof value !== 'number' || !Number.isFinite(value));
  if (bad !== undefined) {
    throw new Error(`${label} received a non-finite sample: ${bad}`);
  }
}
