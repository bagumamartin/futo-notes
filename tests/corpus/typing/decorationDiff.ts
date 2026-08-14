// Comparison of two decoration sets captured from the SAME editor build.
//
// Tier 2's oracle is `incremental == from-scratch`: after N keystrokes the live
// view's decoration set must equal a fresh view's over the identical text and
// selection. Both sides come from one `extractDecorations` walk, so — unlike
// factory/judge/diff.ts, which compares FUTO Notes against Obsidian and has to
// tolerate different decoration strategies — this diff can be exact: bucket by
// semantic kind, then compare the MULTISET of `from..to|replaced` keys.
//
// Pure and browser-safe on purpose: factory/driver/corpusTyping.ts imports it
// so the equality check runs in-page (one boolean per checkpoint instead of two
// decoration arrays over CDP), and the Node harness imports it to format and
// cluster the failures. One implementation, no drift.

import type { DecoratedRange } from '../../../factory/driver/protocol.ts';

export interface DecorationDelta {
  kind: string;
  /** `from..to` (+`!` when the range is a replaced widget). */
  key: string;
  /** How many more of this key the live set had than the fresh set (or vice versa). */
  count: number;
}

export interface DecorationComparison {
  equal: boolean;
  /** Present in the live (incrementally updated) set but not the fresh one. */
  onlyLive: DecorationDelta[];
  /** Present in the fresh (from-scratch) set but not the live one. */
  onlyFresh: DecorationDelta[];
}

/** `unknown` carries no semantic information — the factory diff drops it too. */
function usable(d: DecoratedRange): boolean {
  return d.kind !== 'unknown';
}

export function decorationKey(d: DecoratedRange): string {
  return `${d.from.pos}..${d.to.pos}${d.replaced ? '!' : ''}`;
}

/**
 * Restrict to ranges fully inside `[from, to]`. CM6 only renders its viewport,
 * and the live view (inside the app's scroller) and the scratch view do not
 * necessarily have the same one — so comparing outside their intersection
 * manufactures divergences that say nothing about incremental correctness.
 */
export function withinViewport(
  decorations: DecoratedRange[],
  from: number,
  to: number,
): DecoratedRange[] {
  return decorations.filter((d) => d.from.pos >= from && d.to.pos <= to);
}

/** kind -> (key -> count). */
export function bucketByKind(decorations: DecoratedRange[]): Map<string, Map<string, number>> {
  const buckets = new Map<string, Map<string, number>>();
  for (const d of decorations) {
    if (!usable(d)) continue;
    let bucket = buckets.get(d.kind);
    if (!bucket) {
      bucket = new Map();
      buckets.set(d.kind, bucket);
    }
    const key = decorationKey(d);
    bucket.set(key, (bucket.get(key) ?? 0) + 1);
  }
  return buckets;
}

export function compareDecorations(
  live: DecoratedRange[],
  fresh: DecoratedRange[],
): DecorationComparison {
  const a = bucketByKind(live);
  const b = bucketByKind(fresh);
  const onlyLive: DecorationDelta[] = [];
  const onlyFresh: DecorationDelta[] = [];

  for (const kind of new Set([...a.keys(), ...b.keys()].sort())) {
    const left = a.get(kind) ?? new Map<string, number>();
    const right = b.get(kind) ?? new Map<string, number>();
    for (const key of new Set([...left.keys(), ...right.keys()])) {
      const delta = (left.get(key) ?? 0) - (right.get(key) ?? 0);
      if (delta > 0) onlyLive.push({ kind, key, count: delta });
      else if (delta < 0) onlyFresh.push({ kind, key, count: -delta });
    }
  }
  const byPosition = (x: DecorationDelta, y: DecorationDelta) =>
    x.kind === y.kind ? x.key.localeCompare(y.key) : x.kind.localeCompare(y.kind);
  onlyLive.sort(byPosition);
  onlyFresh.sort(byPosition);

  return { equal: onlyLive.length === 0 && onlyFresh.length === 0, onlyLive, onlyFresh };
}

/**
 * Stable cluster key for a comparison: which kinds diverged and in which
 * direction, with positions deliberately dropped. Two failures with the same
 * signature are almost certainly the same bug at different offsets, which is
 * what makes a 300-doc run readable.
 */
export function divergenceSignature(comparison: DecorationComparison): string {
  const parts = [
    ...new Set(comparison.onlyLive.map((d) => `+${d.kind}`)),
    ...new Set(comparison.onlyFresh.map((d) => `-${d.kind}`)),
  ].sort();
  return parts.length === 0 ? 'none' : parts.join(',');
}

/** One-line human summary, capped so a report line stays readable. */
export function describeComparison(comparison: DecorationComparison, limit = 4): string {
  const fmt = (label: string, deltas: DecorationDelta[]) =>
    deltas
      .slice(0, limit)
      .map((d) => `${label}${d.kind}@${d.key}${d.count > 1 ? `×${d.count}` : ''}`)
      .join(' ') + (deltas.length > limit ? ` …(+${deltas.length - limit})` : '');
  return [
    comparison.onlyLive.length ? `stale: ${fmt('', comparison.onlyLive)}` : '',
    comparison.onlyFresh.length ? `missing: ${fmt('', comparison.onlyFresh)}` : '',
  ]
    .filter(Boolean)
    .join(' | ');
}
