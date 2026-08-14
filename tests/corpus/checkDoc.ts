// The three tier-1 oracles, per document.
//
// All of them need no expected output — that is what makes a 31k-document
// sweep possible at all. There is no golden render to compare against; there
// are only properties that must hold for EVERY document:
//
//   1. round-trip   the editor must never mutate the content it was handed
//   2. exception    no uncaught error / console error / CM6 extension crash
//   3. layout       factory/judge/layoutInvariants.ts, unchanged and reused
//
// Round-trip is the headline. A live-preview editor that silently rewrites a
// user's note is data loss, so any divergence here is CRITICAL-tier.

import type { Page } from 'playwright';

import { runLayoutInvariants } from '../../factory/judge/layoutInvariants.ts';
import {
  capText as cap,
  MAX_DETAIL,
  MAX_EXCERPT,
  normalizeErrorMessage,
  roundTripSignature,
} from './clusters.ts';
import type { Failure } from './clusters.ts';

export interface PageErrorSink {
  /** Errors observed since the last `drain()`, newest last. */
  drain(): string[];
}

/** Console noise that is not attributable to the document under test. */
const IGNORED_CONSOLE: Array<{ pattern: RegExp; why: string }> = [
  { pattern: /^\[vite\]/, why: 'dev-server HMR chatter' },
  { pattern: /favicon/i, why: 'the dev page has no favicon' },
  {
    pattern: /Failed to load resource.*\b(404|net::ERR_)/,
    why: 'asset fetch unrelated to editor content',
  },
];

export function isIgnorableConsoleError(text: string): boolean {
  return IGNORED_CONSOLE.some(({ pattern }) => pattern.test(text));
}

/** Wire a page's error channels into a sink that the per-doc loop drains. */
export function attachErrorSink(page: Page): PageErrorSink {
  let buffered: string[] = [];
  page.on('pageerror', (error) => {
    buffered.push(`pageerror: ${error.message}`);
  });
  page.on('console', (message) => {
    if (message.type() !== 'error') return;
    const text = message.text();
    if (isIgnorableConsoleError(text)) return;
    // CM6 catches exceptions inside view plugins and routes them through
    // `logException` -> console.error, so extension crashes arrive here rather
    // than as a pageerror. Both are failures.
    buffered.push(`console: ${text}`);
  });
  page.on('crash', () => {
    buffered.push('pageerror: renderer crashed');
  });
  return {
    drain() {
      const out = buffered;
      buffered = [];
      return out;
    },
  };
}

interface SetDocOutcome {
  fatal?: string;
  ok?: boolean;
  at?: number;
  expectedLength?: number;
  actualLength?: number;
  expectedExcerpt?: string;
  actualExcerpt?: string;
  expectedAtPoint?: string;
  actualAtPoint?: string;
}

/**
 * Load `body` into the live CM6 view and compare what came back, IN PAGE.
 *
 * The comparison deliberately happens inside the browser: shipping a 500 KB
 * document back over CDP for every one of 31k documents would cost more than
 * the rest of the sweep put together. Only the divergence travels.
 */
async function setDocAndCompare(page: Page, body: string): Promise<SetDocOutcome> {
  return (await page.evaluate(async (input: string) => {
    const w = window as unknown as {
      __cmGetView?: () => {
        state: { doc: { toString(): string } };
        scrollDOM: { scrollTop: number; scrollLeft: number };
        requestMeasure(): void;
      } | null;
      __driver?: { setDoc(markdown: string): Promise<void> };
    };
    const view = w.__cmGetView?.();
    if (!view) return { fatal: 'window.__cmGetView returned no view' };
    if (!w.__driver) return { fatal: 'window.__driver is missing' };

    // Park the scroller at the top BEFORE the new document goes in. A reused
    // page inherits the previous document's scroll offset, and CM6 only builds
    // decorations for the rendered viewport — so which lines get measured (and
    // therefore whether a geometry invariant fires) depended on how long the
    // PREVIOUS document happened to be. Two full 31k runs disagreed by ~600
    // documents on the top layout cluster because of it; round-trip and
    // exception counts, which do not read geometry, matched exactly.
    view.scrollDOM.scrollTop = 0;
    view.scrollDOM.scrollLeft = 0;

    await w.__driver.setDoc(input);
    view.scrollDOM.scrollTop = 0;
    view.scrollDOM.scrollLeft = 0;
    // Ask CM6 for a measure pass and give it a frame to land. Without this the
    // layout invariants can read `getBoundingClientRect` before CM has
    // re-measured the new document, and under 12 concurrent pages that race
    // resolves differently run to run.
    view.requestMeasure();
    // Two frames: the driver awaits one to flush CM's own update cycle; the
    // second lets any decoration/measure pass that reschedules itself settle
    // before we read the document back.
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const actual = view.state.doc.toString();
    if (actual === input) return { ok: true };

    const shared = Math.min(actual.length, input.length);
    let at = 0;
    while (at < shared && actual.charCodeAt(at) === input.charCodeAt(at)) at += 1;
    // 45 either side, not 100: the report promises a <=200-char excerpt per
    // failure, and a round-trip excerpt has to carry BOTH the input and the
    // output window plus their labels.
    const window45 = (text: string) => text.slice(Math.max(0, at - 45), at + 45);
    return {
      ok: false,
      at,
      expectedLength: input.length,
      actualLength: actual.length,
      expectedExcerpt: window45(input),
      actualExcerpt: window45(actual),
      // The single code unit at the divergence, kept separate so the cluster
      // signature never depends on how much context we happened to slice.
      expectedAtPoint: input.slice(at, at + 2),
      actualAtPoint: actual.slice(at, at + 2),
    };
  }, body)) as SetDocOutcome;
}

export interface CheckResult {
  failures: Failure[];
}

export interface CheckOptions {
  /** Skip the layout-invariant oracle (used by the shrinker's fast path). */
  skipLayout?: boolean;
}

/** Run all three oracles against one document and return its failures. */
export async function checkDocument(
  page: Page,
  errors: PageErrorSink,
  doc: { id: string; body: string },
  { skipLayout = false }: CheckOptions = {},
): Promise<CheckResult> {
  const failures: Failure[] = [];
  errors.drain();

  const outcome = await setDocAndCompare(page, doc.body);
  if (outcome.fatal) {
    // A missing driver is an infrastructure fault, not a document failure —
    // reporting it per-doc would silently turn a broken harness into 31k
    // product bugs (M11).
    throw new Error(`corpus harness fault on doc ${doc.id}: ${outcome.fatal}`);
  }

  if (outcome.ok !== true) {
    const at = outcome.at ?? 0;
    failures.push({
      id: doc.id,
      check: 'round-trip',
      signature: roundTripSignature({
        at: 0,
        expected: outcome.expectedAtPoint ?? '',
        actual: outcome.actualAtPoint ?? '',
        expectedLength: outcome.expectedLength ?? 0,
        actualLength: outcome.actualLength ?? 0,
      }),
      detail:
        `document text changed at index ${at}: ` +
        `length ${outcome.expectedLength} -> ${outcome.actualLength}`,
      // The only place a corpus body reaches the report, and bounded twice
      // over: a +/-45 window each side in-page, then the hard cap here.
      excerpt: cap(
        `in: ${outcome.expectedExcerpt ?? ''} || out: ${outcome.actualExcerpt ?? ''}`,
        MAX_EXCERPT,
      ),
    });
  }

  if (!skipLayout) {
    for (const violation of await runLayoutInvariants(page)) {
      failures.push({
        id: doc.id,
        check: 'layout-invariant',
        signature: violation.invariant,
        // The blockquote invariant reports every line's x-position, which ran
        // to 1,111 chars on real documents.
        detail: cap(violation.detail, MAX_DETAIL),
        excerpt: cap(doc.body, MAX_EXCERPT),
      });
    }
  }

  // One more round trip AFTER the invariants, purely as a flush barrier: CDP
  // delivers console events in order on the session, so anything the document
  // provoked has arrived by the time this resolves.
  await page.evaluate(() => 0);
  for (const message of errors.drain()) {
    failures.push({
      id: doc.id,
      check: 'exception',
      signature: normalizeErrorMessage(message),
      detail: cap(message, MAX_DETAIL),
      excerpt: cap(doc.body, MAX_EXCERPT),
    });
  }

  return { failures };
}
