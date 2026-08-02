// A bounded cache for the pure string-keyed rules.
//
// This is the LEAST principled of the three things that make the rule calls
// fast (flat marshaling and the Rust-published guards are the other two), so
// it is applied last and only where those two left a rule short of the
// hand-written TypeScript it replaced. What justifies it at all is that the
// rules are pure functions of one string, and an editor asks the same question
// about the same string over and over: every keystroke in a note re-scans
// lines that did not change, and every render of the title bar re-validates a
// title nobody touched.
//
// It is deliberately NOT a general memoizer:
//   * bounded — oldest entry evicted first, so a long editing session cannot
//     grow it without limit;
//   * copy-on-read — a cached ARRAY is never handed out, because the rules'
//     contract is a plain mutable array and a caller is entitled to push to
//     it, sort it, or truncate it. Each use site copies (`scanTags` returns
//     `.slice()` of frozen matches; `validateTitle` rebuilds its issue
//     objects from cached kind indices);
//   * clearable — `clearRuleCaches()` exists so tests, and the benchmark's
//     cold pass, can measure the uncached path.

/** Every cache created here, so one call can empty them all. */
const registry: Array<Map<string, unknown>> = [];

/**
 * A most-recently-inserted-wins cache of at most `limit` entries.
 *
 * `Map` iterates in insertion order, so the first key is always the oldest and
 * eviction is O(1). Re-reading an entry does not refresh its position: that
 * would cost a delete plus an insert on the hot path to buy a better eviction
 * order for a cache this small.
 */
export class BoundedCache<T> {
  private readonly entries = new Map<string, T>();

  constructor(private readonly limit: number) {
    registry.push(this.entries as Map<string, unknown>);
  }

  get(key: string): T | undefined {
    return this.entries.get(key);
  }

  set(key: string, value: T): T {
    if (this.entries.size >= this.limit) {
      const oldest = this.entries.keys().next();
      if (!oldest.done) this.entries.delete(oldest.value);
    }
    this.entries.set(key, value);
    return value;
  }
}

/**
 * Empty every rule cache. The rules are pure, so this changes no answer — it
 * only makes the next call pay full price. Used by the tests that compare a
 * cached answer with a freshly computed one, and to measure the cold path.
 */
export function clearRuleCaches(): void {
  for (const entries of registry) entries.clear();
}
