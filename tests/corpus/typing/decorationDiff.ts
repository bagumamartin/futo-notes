// Comparison of two decoration sets captured from the SAME editor build.
//
// Tier 2's oracle is `incremental == from-scratch`: after N keystrokes the live
// view's decoration set must equal a fresh view's over the identical text and
// selection. Both sides come from one `extractDecorations` walk, so — unlike
// factory/judge/diff.ts, which compares FUTO Notes against Obsidian and has to
// tolerate different decoration strategies — this diff can be sharp: bucket by
// (semantic kind, replaced-or-not), coalesce each bucket's ranges into maximal
// runs, and compare the multisets of runs. The coalescing step is load-bearing;
// see `coalesce` for why comparing raw spans reports DOM fragmentation as a bug.
//
// Pure and browser-safe on purpose: factory/driver/corpusTyping.ts imports it
// so the equality check runs in-page (one boolean per checkpoint instead of two
// decoration arrays over CDP), and the Node harness imports it to format and
// cluster the failures. One implementation, no drift.

import type { DecoratedRange } from '../../../factory/driver/protocol.ts';

export interface DecorationDelta {
  /** Semantic kind, suffixed `!` when the range is a replaced widget. */
  kind: string;
  /** A coalesced `from..to` run of doc positions carrying that kind. */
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

/**
 * Kinds the scratch-view oracle cannot speak for, and exactly why.
 *
 * `table-widget`: `interactiveTableEditor`'s state field derives its focus flag
 * from focus EVENTS (`EditorView.focusChangeEffect`), not from `view.hasFocus`,
 * and `create()` seeds it `false`. A freshly created state therefore always
 * believes it is unfocused and renders a table the caret is sitting inside as a
 * widget, where the live (focused) view correctly shows source. The harness's
 * `hasFocus` patch covers every reader of `view.hasFocus`; it cannot fabricate a
 * focus event, so every corpus document containing a table would report a
 * divergence that says nothing about incremental correctness.
 *
 * (The same asymmetry is reachable in the app — `view.setState()` builds a fresh
 * field while the editor is focused — but that is a product question, not
 * something this comparison can adjudicate.)
 *
 * `unknown`: carries no semantic information; the factory diff drops it too.
 */
export const EXCLUDED_KINDS: ReadonlySet<string> = new Set(['unknown', 'table-widget']);

function usable(d: DecoratedRange): boolean {
  return !EXCLUDED_KINDS.has(d.kind);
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

/**
 * Merge touching or overlapping ranges into maximal runs.
 *
 * This is what makes the oracle usable. `extractDecorations` reads the DOM, and
 * CM6 does NOT guarantee that an incrementally-updated line splits into the
 * same spans as a freshly-rendered one — typing `#` then ` ` leaves two
 * adjacent `heading-marker` spans (0..1, 1..2) where a fresh render emits one
 * (0..2). That is DOM fragmentation, not a decoration difference: the set of
 * positions carrying the kind is identical. Coalescing collapses it, while a
 * genuinely missing, extra, or misplaced decoration still changes the runs.
 */
export function coalesce(ranges: DecoratedRange[]): string[] {
  const sorted = ranges
    .map((d) => ({ from: d.from.pos, to: d.to.pos }))
    .sort((a, b) => a.from - b.from || a.to - b.to);
  const runs: Array<{ from: number; to: number }> = [];
  for (const range of sorted) {
    const last = runs[runs.length - 1];
    if (last && range.from <= last.to) last.to = Math.max(last.to, range.to);
    else runs.push({ ...range });
  }
  return runs.map((r) => `${r.from}..${r.to}`);
}

/** `kind|replaced` -> (coalesced run -> count). */
export function bucketByKind(decorations: DecoratedRange[]): Map<string, Map<string, number>> {
  const grouped = new Map<string, DecoratedRange[]>();
  for (const d of decorations) {
    if (!usable(d)) continue;
    // Replaced widgets and marks are different phenomena over the same text —
    // never coalesce one into the other.
    const bucket = `${d.kind}${d.replaced ? '!' : ''}`;
    const list = grouped.get(bucket);
    if (list) list.push(d);
    else grouped.set(bucket, [d]);
  }
  const buckets = new Map<string, Map<string, number>>();
  for (const [bucket, ranges] of grouped) {
    const counts = new Map<string, number>();
    for (const run of coalesce(ranges)) counts.set(run, (counts.get(run) ?? 0) + 1);
    buckets.set(bucket, counts);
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
