// Turning 31k documents' worth of failures into a handful of things a human
// can act on. A corpus sweep's raw failure list is useless: one broken rule
// fires on thousands of documents, and reading them one by one buries the two
// findings that are actually distinct.
//
// A cluster is (check, signature). The signature is deliberately coarse and
// content-free: it must be identical for two failures with the same root cause
// and different for two that do not, WITHOUT embedding corpus text (this repo
// never stores corpus bodies).

export type CheckName = 'round-trip' | 'exception' | 'layout-invariant' | 'timeout';

export interface Failure {
  /** Corpus `content_hash` — enough to re-fetch the doc from the corpus repo. */
  id: string;
  check: CheckName;
  signature: string;
  detail: string;
  /** <= 200 chars around the failure point. Never the whole body. */
  excerpt: string;
}

export interface Cluster {
  check: CheckName;
  signature: string;
  count: number;
  /** First few doc ids, for re-fetching a representative to shrink. */
  ids: string[];
  /** One full failure record, so the report shows what the cluster looks like. */
  sample: Failure;
}

const MAX_SIGNATURE = 160;

// The report's standing promise: a failure carries the corpus content_hash and
// a bounded excerpt, never a whole body.
export const MAX_EXCERPT = 200;
export const MAX_DETAIL = 400;

export const capText = (text: string, limit: number) =>
  text.length <= limit ? text : text.slice(0, limit - 3) + '...';

/** `U+0000` / `U+2028` / `'a'` — how a codepoint appears in a signature. */
export function describeCodePoint(text: string, index: number): string {
  if (index >= text.length) return 'EOF';
  const code = text.codePointAt(index)!;
  const hex = code.toString(16).toUpperCase().padStart(4, '0');
  return `U+${hex}`;
}

/**
 * Strip the parts of an error message that vary per document so two instances
 * of one bug land in one cluster: numbers, hex blobs, quoted strings, urls and
 * absolute paths.
 */
export function normalizeErrorMessage(message: string): string {
  const firstLine = message.split('\n')[0];
  return firstLine
    .replace(/https?:\/\/\S+/g, '<url>')
    .replace(/(?:\/[\w.@-]+){2,}/g, '<path>')
    .replace(/"[^"]*"|'[^']*'/g, '<str>')
    .replace(/\b0x[0-9a-fA-F]+\b/g, '<hex>')
    .replace(/\b\d+(?:\.\d+)?\b/g, '<n>')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, MAX_SIGNATURE);
}

export interface RoundTripDivergence {
  /** Index of the first differing UTF-16 unit. */
  at: number;
  expected: string;
  actual: string;
  expectedLength: number;
  actualLength: number;
}

/**
 * A round-trip signature names the SUBSTITUTION, not the position: "the editor
 * turned U+0000 into U+FFFD" is one bug however many documents contain a NUL.
 * Length-only differences (a pure truncation or append) get their own shape.
 */
export function roundTripSignature(d: RoundTripDivergence): string {
  const from = describeCodePoint(d.expected, d.at);
  const to = describeCodePoint(d.actual, d.at);
  const lengthShape =
    d.actualLength === d.expectedLength
      ? 'same-length'
      : d.actualLength < d.expectedLength
        ? 'shorter'
        : 'longer';
  return `${from}->${to} (${lengthShape})`;
}

/** Group failures by (check, signature), most common first. */
export function clusterFailures(failures: Failure[], { idsPerCluster = 5 } = {}): Cluster[] {
  const byKey = new Map<string, Cluster>();
  for (const failure of failures) {
    // NUL as the separator: a check name or a signature can contain a space
    // or a dash, so a printable joiner could merge two distinct clusters.
    const key = `${failure.check}\u0000${failure.signature}`;
    const existing = byKey.get(key);
    if (existing) {
      existing.count += 1;
      if (existing.ids.length < idsPerCluster) existing.ids.push(failure.id);
    } else {
      byKey.set(key, {
        check: failure.check,
        signature: failure.signature,
        count: 1,
        ids: [failure.id],
        sample: failure,
      });
    }
  }
  // Ties broken by check then signature so two runs over the same failures
  // produce byte-identical reports (a report that reshuffles is undiffable).
  return [...byKey.values()].sort(
    (a, b) =>
      b.count - a.count || a.check.localeCompare(b.check) || a.signature.localeCompare(b.signature),
  );
}

const TIMEOUT_PREFIX = 'timed out after';

/**
 * Classify a per-document error thrown by the runner.
 *
 * The distinction is load-bearing, not cosmetic: a timeout says "this document
 * is slow", a rejected `page.evaluate` says "the editor threw". The first full
 * sweep collapsed both into `timeout` and filed 18 documents whose real detail
 * was `RangeError: Decorations that replace line breaks may not be specified
 * via plugins` — a hard editor crash, and the most interesting product finding
 * of the run, hidden behind a performance-sounding label.
 */
export function toFailure(id: string, body: string, message: string): Failure {
  const timedOut = message.startsWith(TIMEOUT_PREFIX);
  return {
    id,
    check: timedOut ? 'timeout' : 'exception',
    signature: timedOut
      ? 'doc exceeded the per-document budget'
      : normalizeErrorMessage(message.replace(/^page\.evaluate:\s*/, '')),
    detail: capText(message, MAX_DETAIL),
    excerpt: capText(body, MAX_EXCERPT),
  };
}

/** <= `radius * 2` chars of context around `at`, with the cut ends marked. */
export function excerptAround(text: string, at: number, radius = 100): string {
  const start = Math.max(0, at - radius);
  const end = Math.min(text.length, at + radius);
  return (start > 0 ? '...' : '') + text.slice(start, end) + (end < text.length ? '...' : '');
}
