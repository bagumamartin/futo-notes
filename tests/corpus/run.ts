#!/usr/bin/env node
// Tier 1 of corpus-scale QA: paste every document in the offline notes corpus
// through the REAL CM6 live-preview editor and assert the oracles that need no
// expected output. See tests/corpus/checkDoc.ts for what those oracles are.
//
//   just corpus-sweep                      # the whole corpus
//   just corpus-sweep --max 100            # smoke it
//   just corpus-sweep --workers 12
//   just corpus-sweep --offset 20000 --max 1000
//   FUTO_CORPUS=/path/to/notes.jsonl.gz just corpus-sweep
//
// One chromium, N pages. Each page keeps its editor and re-uses it document
// after document (setDoc, never navigate) — a page reload per document would
// cap the whole sweep at a few docs/second and put the run in hours.
//
// Output: corpus-report/{failures.jsonl,summary.json} (gitignored). Bodies are
// never written out: a failure carries the corpus content_hash plus a bounded
// excerpt around the failure point, and the shrunk repros are small enough to
// read inline.

import { spawn, type ChildProcess } from 'node:child_process';
import { createWriteStream, mkdirSync, rmSync, writeFileSync, type WriteStream } from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { chromium, type Browser, type Page } from 'playwright';

// @ts-expect-error - slot.mjs is plain JS shared with the shell tooling.
import { webPort } from '../../scripts/lib/slot.mjs';
import { attachErrorSink, checkDocument, type PageErrorSink } from './checkDoc.ts';
import { clusterFailures, toFailure, type Cluster, type Failure } from './clusters.ts';
import { loadCorpus, normalizeLineEndings, type CorpusDoc } from './loader.ts';
import { shrinkDocument } from './shrink.ts';
import { sweepVerdict } from './verdict.ts';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, '../..');
const REPORT_DIR = path.join(REPO, 'corpus-report');
const DEV_URL = `http://localhost:${webPort()}`;

// The jfedora checkout of the corpus repo. Defaulted rather than required
// because `just remote` does not propagate local env into the remote shell —
// the sweep has to work with no arguments at all on the box that has the data.
const DEFAULT_CORPUS = path.join(
  homedir(),
  'Developer/futo-notes-ml/dataset/notes_corpus.jsonl.gz',
);

interface Options {
  corpus: string;
  max?: number;
  offset: number;
  workers: number;
  recycleEvery: number;
  docTimeoutMs: number;
  shrink: boolean;
  shrinkTop: number;
  expectMin?: number;
}

function parseOptions(argv: string[]): Options {
  const value = (name: string): string | undefined => {
    const index = argv.indexOf(`--${name}`);
    return index === -1 ? undefined : argv[index + 1];
  };
  const number = (name: string, fallback?: number): number | undefined => {
    const raw = value(name);
    if (raw === undefined) return fallback;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) throw new Error(`--${name} expects a number, got '${raw}'`);
    return parsed;
  };

  const unknown = argv.filter(
    (arg, i) =>
      arg.startsWith('--') &&
      ![
        'max',
        'offset',
        'workers',
        'recycle',
        'timeout',
        'expect-min',
        'shrink-top',
        'no-shrink',
      ].includes(arg.slice(2)) &&
      i >= 0,
  );
  if (unknown.length) {
    throw new Error(
      `unknown option(s): ${unknown.join(', ')}. ` +
        'Supported: --max --offset --workers --recycle --timeout --expect-min --shrink-top --no-shrink',
    );
  }

  return {
    corpus: process.env.FUTO_CORPUS || DEFAULT_CORPUS,
    max: number('max'),
    offset: number('offset', 0)!,
    workers: number('workers', 8)!,
    recycleEvery: number('recycle', 500)!,
    docTimeoutMs: number('timeout', 45_000)!,
    shrink: !argv.includes('--no-shrink'),
    shrinkTop: number('shrink-top', 3)!,
    expectMin: number('expect-min'),
  };
}

// ---------------------------------------------------------------------------
// Browser lifecycle (mirrors factory/judge/run.ts's boot, minus Obsidian)
// ---------------------------------------------------------------------------

async function tryFetch(url: string): Promise<void> {
  const response = await fetch(url, { signal: AbortSignal.timeout(2_000) });
  if (!response.ok) throw new Error(`${url} -> ${response.status}`);
}

async function waitForUrl(url: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      await tryFetch(url);
      return;
    } catch {
      if (Date.now() > deadline) throw new Error(`dev server never came up on ${url}`);
      await new Promise((resolve) => setTimeout(resolve, 300));
    }
  }
}

async function startDevServer(): Promise<() => void> {
  const alreadyUp = await tryFetch(DEV_URL).then(
    () => true,
    () => false,
  );
  if (alreadyUp) {
    console.log(`[corpus] reusing dev server on ${DEV_URL}`);
    return () => {};
  }
  console.log(`[corpus] starting pnpm run dev on ${DEV_URL}`);
  const proc: ChildProcess = spawn('pnpm', ['run', 'dev'], {
    cwd: REPO,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  proc.stderr?.on('data', (d) => process.stderr.write(`[dev!] ${d}`));
  await waitForUrl(DEV_URL, 60_000);
  return () => proc.kill('SIGINT');
}

async function loadEditorInto(page: Page): Promise<void> {
  // `page.goto` to a URL that differs only in its FRAGMENT is a same-document
  // navigation: the JS context survives, `window.__driver` stays live, and
  // nothing reloads. Proven directly — a `window.__marker` set before a repeat
  // `goto('/#/note/new')` was still there afterwards, and gone after
  // `page.reload()`. So the periodic recycle and the post-crash recovery were
  // both silent no-ops: state accumulated across all 30,995 documents on a page
  // that never reloaded, which is why the geometry oracle would not reproduce
  // and why one document's crash poisoned every document after it on that page.
  if (page.url().startsWith(DEV_URL)) {
    await page.reload({ waitUntil: 'domcontentloaded' });
  } else {
    await page.goto(`${DEV_URL}/#/note/new`, { waitUntil: 'domcontentloaded' });
  }
  await page.waitForSelector('.cm-editor', { timeout: 30_000 });
  await page.waitForFunction(() => !!(window as unknown as { __driver?: unknown }).__driver, null, {
    timeout: 30_000,
  });
  // tsx/esbuild-transformed in-page callbacks reference __name; the factory
  // driver needs the same polyfill.
  await page.evaluate(() => {
    (window as unknown as { __name: (fn: unknown) => unknown }).__name = (fn) => fn;
  });
  // Glyph metrics decide every x-position the layout invariants compare, and a
  // page that starts measuring before its webfonts land measures a fallback
  // face. Wait once per page rather than per document.
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

/**
 * Load the editor, retrying, and returning a REPLACEMENT page if the old one
 * cannot be revived.
 *
 * 16 pages reloading against one vite dev server occasionally lose a
 * navigation ("interrupted by another navigation to chrome-error://"). A run
 * over 31k documents cannot treat that as fatal — it aborted a full sweep at
 * 5,500 documents, throwing away 18 minutes of remote time for a transient
 * that costs one page to fix.
 */
async function openEditorPage(
  page: Page,
  browser: Browser,
  onIncident: (detail: string) => void,
): Promise<Page> {
  let current = page;
  let lastError: unknown;
  for (let attempt = 0; attempt < 4; attempt += 1) {
    try {
      await loadEditorInto(current);
      return current;
    } catch (error) {
      lastError = error;
      onIncident(
        `page reload attempt ${attempt + 1} failed: ${
          error instanceof Error ? error.message.split('\n')[0] : String(error)
        }`,
      );
      await new Promise((resolve) => setTimeout(resolve, 500 * (attempt + 1)));
      // A page whose renderer died never recovers; the second attempt onward
      // gets a fresh one.
      if (attempt >= 1) {
        try {
          await current.close();
        } catch {
          /* already gone */
        }
        current = await browser.newPage();
      }
    }
  }
  throw lastError instanceof Error ? lastError : new Error(String(lastError));
}

// ---------------------------------------------------------------------------
// Work distribution
// ---------------------------------------------------------------------------

/**
 * Serialise `next()` across workers.
 *
 * An async generator throws if two callers are inside `next()` at once, and N
 * pages pulling concurrently is exactly that. Chaining on a promise keeps the
 * stream single-reader while still handing each worker the next document the
 * moment it asks — which is also the backpressure: at most `workers` documents
 * are ever in memory.
 */
function sharedPuller<T>(iterable: AsyncIterable<T>): () => Promise<IteratorResult<T>> {
  const iterator = iterable[Symbol.asyncIterator]();
  let chain: Promise<unknown> = Promise.resolve();
  return () => {
    const pulled = chain.then(() => iterator.next());
    chain = pulled.then(
      () => undefined,
      () => undefined,
    );
    return pulled;
  };
}

async function withTimeout<T>(work: Promise<T>, ms: number, what: string): Promise<T> {
  let timer: NodeJS.Timeout;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out after ${ms}ms: ${what}`)), ms);
  });
  try {
    return await Promise.race([work, timeout]);
  } finally {
    clearTimeout(timer!);
  }
}

// ---------------------------------------------------------------------------
// The sweep
// ---------------------------------------------------------------------------

interface Progress {
  processed: number;
  failedDocs: number;
  perCheck: Record<string, number>;
  startedAt: number;
  /** Transient harness trouble (page reloads that had to be retried). */
  incidents: string[];
}

/**
 * A page plus the error sink bound to it.
 *
 * `page.goto` keeps a page's listeners, so a plain recycle reuses the sink. A
 * REPLACED page (renderer died) needs a fresh sink, or its errors accumulate
 * in a listener nobody drains — re-attaching unconditionally would instead
 * double-count every error after the first recycle.
 */
class Editor {
  private constructor(
    public page: Page,
    public errors: PageErrorSink,
    private readonly browser: Browser,
    private readonly onIncident: (detail: string) => void,
  ) {}

  static async open(browser: Browser, onIncident: (detail: string) => void): Promise<Editor> {
    const page = await openEditorPage(await browser.newPage(), browser, onIncident);
    return new Editor(page, attachErrorSink(page), browser, onIncident);
  }

  async recycle(): Promise<void> {
    const next = await openEditorPage(this.page, this.browser, this.onIncident);
    if (next !== this.page) {
      this.page = next;
      this.errors = attachErrorSink(next);
    }
  }
}

async function sweep(
  browser: Browser,
  options: Options,
  failuresOut: WriteStream,
): Promise<{ progress: Progress; failures: Failure[] }> {
  const pull = sharedPuller(
    loadCorpus(options.corpus, { max: options.max, offset: options.offset }),
  );
  const progress: Progress = {
    processed: 0,
    failedDocs: 0,
    perCheck: {},
    startedAt: Date.now(),
    incidents: [],
  };
  const onIncident = (detail: string) => {
    // Recorded and printed, never swallowed: a run that silently papered over
    // fifty dead pages is not a run over 31k documents (M11).
    progress.incidents.push(detail);
    console.warn(`[corpus] harness incident: ${detail}`);
  };
  const failures: Failure[] = [];

  const record = (docFailures: Failure[]) => {
    if (docFailures.length) progress.failedDocs += 1;
    for (const failure of docFailures) {
      failures.push(failure);
      progress.perCheck[failure.check] = (progress.perCheck[failure.check] ?? 0) + 1;
      failuresOut.write(JSON.stringify(failure) + '\n');
    }
  };

  const report = () => {
    const seconds = (Date.now() - progress.startedAt) / 1000;
    const rate = (progress.processed / seconds).toFixed(1);
    console.log(
      `[corpus] ${progress.processed} docs | ${rate}/s | ${progress.failedDocs} failing docs | ` +
        `${failures.length} failures`,
    );
  };

  async function worker(index: number): Promise<void> {
    const editor = await Editor.open(browser, onIncident);
    let sinceRecycle = 0;

    for (;;) {
      const next = await pull();
      if (next.done) break;
      const doc: CorpusDoc = next.value;
      const body = normalizeLineEndings(doc.body);

      try {
        const { failures: docFailures } = await withTimeout(
          checkDocument(editor.page, editor.errors, { id: doc.id, body }),
          options.docTimeoutMs,
          `doc ${doc.id}`,
        );
        record(docFailures);
        // An editor that threw for THIS document cannot be trusted to measure
        // the next one — CM6 catches plugin exceptions into console.error, so
        // a poisoned decoration set survives without ever rejecting the
        // evaluate. Every exception buys a real reload.
        if (docFailures.some((failure) => failure.check === 'exception')) {
          sinceRecycle = options.recycleEvery;
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        if (message.startsWith('corpus harness fault')) throw error;
        // A rejected page.evaluate is NOT a timeout. The first full run filed
        // 18 documents under "timeout" whose real detail was `RangeError:
        // Decorations that replace line breaks may not be specified via
        // plugins` — a hard editor crash, and the single most interesting
        // product finding of the run, hidden behind the wrong check name.
        record([toFailure(doc.id, body, message)]);
        // The page is in an unknown state after a failed/hung evaluate; a
        // fresh load is the only way to measure the NEXT document honestly.
        sinceRecycle = options.recycleEvery;
      }

      progress.processed += 1;
      sinceRecycle += 1;
      if (progress.processed % 500 === 0) report();

      // Periodic reload: the in-memory browser note store accumulates state
      // across documents, and a leak in the app would otherwise show up as
      // "the corpus gets slower near the end" rather than as a finding.
      if (sinceRecycle >= options.recycleEvery) {
        await editor.recycle();
        sinceRecycle = 0;
      }
    }

    await editor.page.close();
    void index;
  }

  await Promise.all(Array.from({ length: options.workers }, (_, i) => worker(i)));
  report();
  return { progress, failures };
}

// ---------------------------------------------------------------------------
// Shrinking the top clusters
// ---------------------------------------------------------------------------

interface Repro {
  check: string;
  signature: string;
  clusterCount: number;
  docId: string;
  originalChars: number;
  shrunkChars: number;
  evaluations: number;
  exhausted: boolean;
  /** Did the shrunk text still fail on a page that had seen nothing else? */
  verified: boolean;
  repro: string;
}

/** Re-read the corpus once to fetch the bodies of the chosen representatives. */
async function fetchBodies(corpus: string, ids: Set<string>): Promise<Map<string, string>> {
  const found = new Map<string, string>();
  for await (const doc of loadCorpus(corpus)) {
    if (ids.has(doc.id)) {
      found.set(doc.id, normalizeLineEndings(doc.body));
      if (found.size === ids.size) break;
    }
  }
  return found;
}

async function shrinkTopClusters(
  browser: Browser,
  options: Options,
  clusters: Cluster[],
  topN: number,
  onIncident: (detail: string) => void,
): Promise<Repro[]> {
  const chosen = clusters.slice(0, topN);
  if (!chosen.length) return [];

  const ids = new Set(chosen.map((cluster) => cluster.ids[0]));
  console.log(`[corpus] re-reading the corpus for ${ids.size} cluster representative(s)`);
  const bodies = await fetchBodies(options.corpus, ids);

  const editor = await Editor.open(browser, onIncident);

  const repros: Repro[] = [];
  for (const cluster of chosen) {
    const docId = cluster.ids[0];
    const body = bodies.get(docId);
    if (!body) {
      console.warn(`[corpus] representative ${docId} not found in the corpus — skipping shrink`);
      continue;
    }
    console.log(
      `[corpus] shrinking ${cluster.check}/${cluster.signature} (${cluster.count} docs, ` +
        `${body.length} chars)`,
    );

    // The predicate is signature-specific on purpose: "does anything fail?"
    // would happily shrink one bug into a different one and report a repro
    // that never reproduced what it claims to.
    const matchesCluster = (failure: Failure) =>
      failure.check === cluster.check && failure.signature === cluster.signature;

    const stillFails = async (candidate: string): Promise<boolean> => {
      if (candidate === '') return false;
      try {
        const { failures } = await withTimeout(
          checkDocument(editor.page, editor.errors, { id: docId, body: candidate }),
          options.docTimeoutMs,
          `shrink ${docId}`,
        );
        // Same rule as the sweep worker: an editor that threw for THIS
        // candidate cannot judge the next one. Skipping it here let a poisoned
        // page answer "still fails" for candidates that do not reproduce at
        // all, and ddmin duly over-shrank the crash cluster to `[](\n)` — which
        // round-trips cleanly on a fresh page. The leading space is required.
        if (failures.some((failure) => failure.check === 'exception')) {
          const matched = failures.some(matchesCluster);
          await editor.recycle();
          return matched;
        }
        return failures.some(matchesCluster);
      } catch (error) {
        // An in-page crash IS the failure for the exception clusters — the
        // whole reason we want to shrink them. Treating a rejected evaluate as
        // "no failure" made the predicate false even for the unmodified
        // document, so `shrinkDocument`'s self-check bailed and both crash
        // clusters were reported at their original size (1448 and 812 chars).
        const message = error instanceof Error ? error.message : String(error);
        const matched = matchesCluster(toFailure(docId, candidate, message));
        // A crashed page cannot measure the next candidate honestly.
        await editor.recycle();
        return matched;
      }
    };

    const result = await shrinkDocument(body, stillFails);

    // Re-check the answer on a page that has seen nothing else. A repro that
    // does not reproduce is worse than no repro: it sends whoever picks it up
    // chasing a shape the editor never had a problem with. This caught a real
    // over-shrink, so it stays in as a standing guard rather than a one-off.
    await editor.recycle();
    const verified = await stillFails(result.text);
    if (!verified) {
      console.warn(
        `[corpus]   !! shrunk repro does NOT reproduce on a fresh page — reporting it unverified`,
      );
    }

    repros.push({
      check: cluster.check,
      signature: cluster.signature,
      clusterCount: cluster.count,
      docId,
      originalChars: body.length,
      shrunkChars: result.text.length,
      evaluations: result.evaluations,
      exhausted: result.exhausted,
      verified,
      repro: result.text,
    });
    console.log(
      `[corpus]   -> ${result.text.length} chars in ${result.evaluations} evaluations` +
        (result.exhausted ? ' (budget exhausted)' : '') +
        (verified ? ' [verified on a fresh page]' : ' [UNVERIFIED]'),
    );
    await editor.recycle();
  }

  await editor.page.close();
  return repros;
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

function printSummary(
  options: Options,
  progress: Progress,
  clusters: Cluster[],
  repros: Repro[],
  wallSeconds: number,
): void {
  console.log('\n============================ corpus sweep ============================');
  console.log(`corpus     ${options.corpus}`);
  console.log(
    `docs       ${progress.processed} processed, ` +
      `${progress.processed - progress.failedDocs} clean, ${progress.failedDocs} failing`,
  );
  console.log(
    `wall       ${wallSeconds.toFixed(1)}s (${(progress.processed / wallSeconds).toFixed(1)} docs/s, ` +
      `${options.workers} workers)`,
  );
  console.log('per check  ' + (JSON.stringify(progress.perCheck) || '{}'));
  if (progress.incidents.length) {
    console.log(
      `incidents  ${progress.incidents.length} transient harness retries (see summary.json)`,
    );
  }
  console.log('\ntop clusters');
  for (const cluster of clusters.slice(0, 15)) {
    console.log(
      `  ${String(cluster.count).padStart(6)}  ${cluster.check.padEnd(16)} ${cluster.signature}`,
    );
    console.log(`          e.g. ${cluster.ids[0]}: ${cluster.sample.detail.slice(0, 160)}`);
  }
  if (repros.length) {
    console.log('\nshrunk repros');
    for (const repro of repros) {
      console.log(
        `\n--- ${repro.check} / ${repro.signature} (${repro.clusterCount} docs) ` +
          `${repro.originalChars} -> ${repro.shrunkChars} chars, doc ${repro.docId}`,
      );
      console.log(JSON.stringify(repro.repro));
    }
  }
  console.log('\nreport     ' + REPORT_DIR);
  console.log('=====================================================================\n');
}

async function main(): Promise<number> {
  const options = parseOptions(process.argv.slice(2));
  console.log(`[corpus] corpus=${options.corpus} workers=${options.workers}`);

  rmSync(REPORT_DIR, { recursive: true, force: true });
  mkdirSync(REPORT_DIR, { recursive: true });
  const failuresOut = createWriteStream(path.join(REPORT_DIR, 'failures.jsonl'), { flags: 'a' });

  const stopDev = await startDevServer();
  const browser = await chromium.launch({ headless: true });
  const startedAt = Date.now();

  let progress: Progress;
  let failures: Failure[];
  let clusters: Cluster[] = [];
  let repros: Repro[] = [];
  try {
    ({ progress, failures } = await sweep(browser, options, failuresOut));
    clusters = clusterFailures(failures);
    if (options.shrink) {
      repros = await shrinkTopClusters(browser, options, clusters, options.shrinkTop, (detail) => {
        progress.incidents.push(detail);
        console.warn(`[corpus] harness incident: ${detail}`);
      });
    }
  } finally {
    await browser.close();
    stopDev();
    await new Promise<void>((resolve) => failuresOut.end(resolve));
  }

  const wallSeconds = (Date.now() - startedAt) / 1000;
  writeFileSync(
    path.join(REPORT_DIR, 'summary.json'),
    JSON.stringify(
      {
        corpus: options.corpus,
        options: { ...options },
        wallSeconds,
        docs: {
          processed: progress.processed,
          clean: progress.processed - progress.failedDocs,
          failing: progress.failedDocs,
        },
        failuresPerCheck: progress.perCheck,
        harnessIncidents: progress.incidents,
        clusters,
        repros,
      },
      null,
      2,
    ) + '\n',
  );

  printSummary(options, progress, clusters, repros, wallSeconds);

  // M11: a sweep that read nothing, or a fraction of what it should have, must
  // fail red rather than report a clean corpus. The decision lives in
  // verdict.ts so it can be unit-tested rather than merely believed.
  const verdict = sweepVerdict({
    processed: progress.processed,
    failureCount: failures.length,
    max: options.max,
    expectMin: options.expectMin,
  });
  if (verdict.code === 0) {
    console.log(`PASS: ${verdict.reason}.`);
  } else {
    console.error(
      `FAIL: ${verdict.reason}` +
        (failures.length
          ? ` across ${progress.failedDocs} document(s) in ${clusters.length} cluster(s).`
          : ` (corpus ${options.corpus}).`),
    );
  }
  return verdict.code;
}

main().then(
  (code) => process.exit(code),
  (error) => {
    console.error(error);
    process.exit(1);
  },
);
