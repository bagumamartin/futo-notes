// A bounded memo for the per-keystroke note rules.
//
// Every rule memoized here is a pure function of one string, and an editor asks
// the same question about the same string over and over: each keystroke
// re-scans the lines that did not change, and every render re-validates a title
// nobody touched. The rules themselves are untouched — this only skips
// recomputing an answer already in hand, so the conformance fixtures still
// describe exactly what each rule returns.

/**
 * Memoize `compute` on its single string argument, keeping at most `limit`
 * answers. `compute` must never return `undefined` (a cached `undefined` is
 * indistinguishable from a miss).
 *
 * Eviction is oldest-first: `Map` iterates in insertion order, so the oldest
 * key is `keys().next()` and dropping it is O(1). A hit deliberately does NOT
 * refresh insertion order — a delete plus an insert on the hot path buys a
 * better eviction order than a cache this small needs.
 */
export function memoizeByString<T>(
  limit: number,
  compute: (input: string) => T,
): (input: string) => T {
  const entries = new Map<string, T>();
  return (input: string): T => {
    const hit = entries.get(input);
    if (hit !== undefined) return hit;
    const value = compute(input);
    if (entries.size >= limit) entries.delete(entries.keys().next().value as string);
    entries.set(input, value);
    return value;
  };
}
