// Corpus QA tier 2 — sampled TYPING harness.
//
// Tier 1 pastes a corpus document in and looks at the settled render. That can
// never see the states a user actually passes through, and the bugs that hide
// there are the incremental ones: a decoration that was correct three
// keystrokes ago and is now stale because nothing invalidated it.
//
// So this harness types real notes character by character through the live CM6
// editor and, at checkpoints, asserts the oracle that needs no hand-written
// expectations at all:
//
//     the live view's decoration set  ==  a fresh view's over the same text
//
// Any inequality is an incremental-update bug by construction. Alongside it
// each checkpoint runs the factory's layout invariants and the run captures
// page errors and console errors continuously, attributed to the document and
// keystroke index that produced them.
//
// Usage (see `just corpus-type`):
//   tsx tests/corpus/typing/run.ts [--sample N] [--seed S] [--checkpoint K]
//                                 [--max-keys M] [--workers W] [--corpus PATH]
//                                 [--caret-probes N | --no-caret-probe]
//                                 [--doc <content_hash prefix>]   # re-run one
//
// Corpus text never enters this repo: reports carry the dataset's content_hash,
// a keystroke index, and a ≤200-character window, never a body.

import { spawn, type ChildProcess } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { fileURLToPath } from 'node:url';

import { chromium, type Browser, type Page } from 'playwright';

import { webPort } from '../../../scripts/lib/slot.mjs';
import {
  runLayoutInvariants,
  type LayoutViolation,
} from '../../../factory/judge/layoutInvariants.ts';
import type { CorpusComparison } from '../../../factory/driver/corpusTyping.ts';
import { loadCorpus, type CorpusNote } from '../loader.ts';
import { makeRng, sampleCorpus, partition } from './sample.ts';
import {
  checkpointCounts,
  segmentsBetween,
  findFirstFailingKeystroke,
  textWindow,
} from './checkpoints.ts';
import { divergenceSignature, describeComparison, EXCLUDED_KINDS } from './decorationDiff.ts';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, '../../..');
const REPORT_DIR = path.join(REPO, 'corpus-report');
const FAILURES_PATH = path.join(REPORT_DIR, 'typing-failures.jsonl');
const SUMMARY_PATH = path.join(REPORT_DIR, 'summary.json');
const DEV_URL = `http://localhost:${webPort(REPO)}`;

const DEFAULT_CORPUS = path.join(
  os.homedir(),
  'Developer/futo-notes-ml/dataset/notes_corpus.jsonl.gz',
);

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

interface Options {
  corpus: string;
  /**
   * content_hash prefix. Skips sampling and runs just that document — how a
   * report line ("docId 12ab… @1600") gets turned back into a live repro.
   */
  doc?: string;
  sample: number;
  seed: number;
  checkpoint: number;
  maxKeys: number;
  workers: number;
  /** Caret positions probed per checkpoint. 0 disables reveal probing. */
  caretProbes: number;
  headed: boolean;
}

function numberArg(argv: string[], name: string, fallback: number): number {
  const i = argv.indexOf(`--${name}`);
  if (i === -1) return fallback;
  const value = Number(argv[i + 1]);
  if (!Number.isFinite(value) || value <= 0) {
    throw new Error(`--${name} needs a positive number, got '${argv[i + 1]}'`);
  }
  return Math.floor(value);
}

export function parseOptions(argv: string[], env: NodeJS.ProcessEnv = process.env): Options {
  const corpusFlag = argv.indexOf('--corpus');
  const docFlag = argv.indexOf('--doc');
  return {
    corpus: corpusFlag !== -1 ? argv[corpusFlag + 1] : (env.FUTO_CORPUS ?? DEFAULT_CORPUS),
    doc: docFlag !== -1 ? argv[docFlag + 1] : undefined,
    sample: numberArg(argv, 'sample', 300),
    seed: numberArg(argv, 'seed', 1337),
    checkpoint: numberArg(argv, 'checkpoint', 32),
    maxKeys: numberArg(argv, 'max-keys', 4000),
    workers: numberArg(argv, 'workers', Math.min(8, Math.max(1, os.cpus().length >> 2))),
    caretProbes: argv.includes('--no-caret-probe') ? 0 : numberArg(argv, 'caret-probes', 2),
    headed: argv.includes('--headed'),
  };
}

/** FNV-1a. Only needs to spread document ids across seeds, not resist anything. */
function hashString(value: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < value.length; i += 1) {
    hash ^= value.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

// ---------------------------------------------------------------------------
// Failure records
// ---------------------------------------------------------------------------

type FailureType =
  | 'decoration-divergence'
  /** Same oracle, but with the caret parked away from the typing position. */
  | 'reveal-divergence'
  | 'layout-violation'
  | 'page-error'
  | 'console-error';

interface Failure {
  type: FailureType;
  /** The dataset's content_hash — never the body. */
  docId: string;
  keystrokeIndex: number;
  docLength: number;
  /** kinds that diverged, positions dropped — the cluster key. */
  signature: string;
  detail: string;
  window?: string;
  windowFrom?: number;
  onlyLive?: CorpusComparison['onlyLive'];
  onlyFresh?: CorpusComparison['onlyFresh'];
  viewport?: { from: number; to: number };
  bisected?: boolean;
  /** For reveal-divergence: where the caret was parked. */
  caretAt?: number;
}

// ---------------------------------------------------------------------------
// Browser plumbing
// ---------------------------------------------------------------------------

async function tryFetch(url: string): Promise<void> {
  const res = await fetch(url, { signal: AbortSignal.timeout(1500) });
  if (!res.ok) throw new Error(`${url} -> ${res.status}`);
}

/**
 * Backstop for a wedged page. Every wait in this harness is on a condition
 * except one: `page.evaluate` has no timeout, so a renderer that stops
 * answering stalls a 300-document run forever with no output. There is no
 * condition left to wait on at that point — the page IS the condition — so a
 * deadline is the honest instrument. Generous enough that a slow document
 * never trips it, and the timeout is REPORTED, never swallowed.
 */
const DOCUMENT_DEADLINE_MS = 300_000;

function withDeadline<T>(work: Promise<T>, ms: number, what: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  return Promise.race([
    work.finally(() => clearTimeout(timer)),
    new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${what} exceeded ${ms / 1000}s`)), ms);
    }),
  ]);
}

async function waitForUrl(url: string, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      await tryFetch(url);
      return;
    } catch (err) {
      if (Date.now() > deadline) throw new Error(`${url} never came up: ${String(err)}`);
      await new Promise((r) => setTimeout(r, 250));
    }
  }
}

interface WorkerPage {
  page: Page;
  /** Errors seen since the last drain, with the keystroke index at the time. */
  drainErrors(): Array<{ type: 'page-error' | 'console-error'; message: string; at: number }>;
  setKeystroke(n: number): void;
  /** Reload if the DEV driver has gone. Returns true if a recovery happened. */
  ensureReady(): Promise<boolean>;
}

async function openWorkerPage(browser: Browser): Promise<WorkerPage> {
  // Tall on purpose: CM6 renders only its viewport and the oracle can only
  // speak for the range BOTH views rendered, so a short window quietly shrinks
  // what a 4,000-character document actually gets checked (58.9% -> higher).
  const page = await browser.newPage({ viewport: { width: 1280, height: 2400 } });
  let keystroke = 0;
  const errors: Array<{ type: 'page-error' | 'console-error'; message: string; at: number }> = [];

  page.on('pageerror', (err) => {
    errors.push({ type: 'page-error', message: err.message, at: keystroke });
  });
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return;
    errors.push({ type: 'console-error', message: msg.text().slice(0, 500), at: keystroke });
  });

  await loadEditor(page, errors);

  return {
    page,
    drainErrors: () => errors.splice(0, errors.length),
    setKeystroke: (n) => {
      keystroke = n;
    },
    async ensureReady() {
      const alive = await page
        .evaluate(() => Boolean((window as never as { __corpusDriver?: unknown }).__corpusDriver))
        .catch(() => false);
      if (alive) return false;
      // The driver is installed by the editor component, so anything that
      // remounts or reloads the page takes it with it. Re-establish the
      // condition instead of failing every remaining document in this lane.
      await page.reload({ waitUntil: 'domcontentloaded' });
      await loadEditor(page, errors);
      return true;
    },
  };
}

async function loadEditor(
  page: Page,
  errors: Array<{ type: 'page-error' | 'console-error'; message: string; at: number }>,
): Promise<void> {
  if (!page.url().includes('#/note/new')) {
    await page.goto(`${DEV_URL}/#/note/new`, { waitUntil: 'domcontentloaded' });
  }
  await page.waitForSelector('.cm-editor', { timeout: 60_000 });
  try {
    await page.waitForFunction(
      () => Boolean((window as never as { __corpusDriver?: unknown }).__corpusDriver),
      null,
      { timeout: 60_000 },
    );
  } catch {
    // A bare "waitForFunction timed out" says nothing about WHY the DEV driver
    // never installed, and this failed once on a cold remote box for reasons
    // the timeout hid. Report the page's own account of itself instead.
    const state = await page.evaluate(() => {
      const w = window as never as { __driver?: unknown; __corpusDriver?: unknown };
      return {
        factoryDriver: Boolean(w.__driver),
        corpusDriver: Boolean(w.__corpusDriver),
        editors: document.querySelectorAll('.cm-editor').length,
        url: location.href,
      };
    });
    throw new Error(
      `the DEV corpus driver never installed: ${JSON.stringify(state)}; ` +
        `page errors: ${JSON.stringify(errors.slice(0, 5))}`,
    );
  }
  // A real CDP click, not `view.focus()`: reveal decorations key off
  // `hasFocus`, which needs the contentDOM to be the document's activeElement.
  await page.click('.cm-content');
}

// ---------------------------------------------------------------------------
// In-page driver calls
// ---------------------------------------------------------------------------

type DriverMethod = 'reset' | 'type' | 'compare' | 'doc' | 'select';

function driverOf(page: Page) {
  const call = (method: DriverMethod, arg?: string) =>
    page.evaluate(
      ([m, a]) => {
        const d = (window as never as { __corpusDriver: Record<string, (x?: string) => unknown> })
          .__corpusDriver;
        return d[m as string](a as string) as unknown;
      },
      [method as string, arg ?? ''] as const,
    );

  return {
    reset: () => call('reset') as Promise<void>,
    type: (text: string) => call('type', text) as Promise<void>,
    compare: (options?: { selectionOverride: number }) =>
      call('compare', options ? JSON.stringify(options) : '') as Promise<CorpusComparison>,
    doc: () => call('doc') as Promise<string>,
    select: (position: number) => call('select', String(position)) as Promise<void>,
  };
}

/**
 * Red-proof for the oracle itself, run once before any corpus document.
 *
 * A harness whose comparison silently reports "equal" for everything looks
 * exactly like a clean run (M11). So: type a document with reveal-sensitive
 * structure, confirm live == fresh, then rebuild the fresh view with the cursor
 * parked inside the heading marker instead of at the end. That MUST change the
 * decoration set. If it does not, the capture or the diff is broken and no
 * result from this run means anything — abort rather than report a green.
 */
const SELF_TEST_DOC = '# Heading\n\n- item one\n- item two\n\n> quoted line\n';

async function proveOracleSees(page: Page): Promise<void> {
  const driver = driverOf(page);
  await driver.reset();
  await driver.type(SELF_TEST_DOC);

  const baseline = await driver.compare();
  if (!baseline.liveFocused) {
    throw new Error('self-test: the live editor is not focused — every reveal check would be void');
  }
  if (!baseline.equal) {
    throw new Error(
      `self-test: live and fresh already differ on a trivial document (${describeComparison(baseline)}) — ` +
        'fix that before trusting any corpus result',
    );
  }
  // Position 2 is inside `# H`: the heading's markers reveal when the caret is
  // on them, so a fresh view built at that selection must decorate differently.
  const perturbed = await driver.compare({ selectionOverride: 2 });
  if (perturbed.equal) {
    throw new Error(
      "self-test: moving the fresh view's cursor onto a heading marker did NOT change its " +
        'decoration set — the oracle is blind and a clean run would prove nothing',
    );
  }
  console.log(`[corpus-type] oracle self-test ok (sees ${divergenceSignature(perturbed)})`);
  await driver.reset();
}

// ---------------------------------------------------------------------------
// One document
// ---------------------------------------------------------------------------

interface DocResult {
  keystrokes: number;
  failures: Failure[];
  comparisons: number;
  /** Positions actually compared, summed over checkpoints. */
  comparedPositions: number;
  /** Positions that existed at those checkpoints, summed. The denominator. */
  documentPositions: number;
}

async function runDocument(
  worker: WorkerPage,
  note: CorpusNote,
  options: Options,
): Promise<DocResult> {
  const driver = driverOf(worker.page);
  const text = note.body.slice(0, options.maxKeys);
  const failures: Failure[] = [];
  const seenInvariants = new Set<string>();
  // Seeded per document so a caret probe that finds a bug is reproducible from
  // (seed, docId) alone, and so lanes do not share a draw sequence.
  const probeRng = makeRng(options.seed ^ hashString(note.id));

  const recordErrors = () => {
    for (const err of worker.drainErrors()) {
      failures.push({
        type: err.type,
        docId: note.id,
        keystrokeIndex: err.at,
        docLength: text.length,
        signature: `${err.type}:${err.message.split('\n')[0].slice(0, 120)}`,
        detail: err.message.slice(0, 500),
      });
    }
  };

  await driver.reset();
  worker.setKeystroke(0);
  recordErrors();

  const counts = checkpointCounts(text, options.checkpoint);
  const segments = segmentsBetween(text, counts);

  let previousCount = 0;
  let diverged = false;
  let comparisons = 0;
  let comparedPositions = 0;
  let documentPositions = 0;

  for (const segment of segments) {
    await driver.type(segment.text);
    worker.setKeystroke(segment.to);

    const comparison = await driver.compare();
    recordErrors();
    comparisons += 1;
    comparedPositions += Math.max(0, comparison.viewport.to - comparison.viewport.from);
    documentPositions += comparison.docLength;

    if (!comparison.liveFocused) {
      // Not a product failure and not something to swallow either: every
      // reveal-sensitive decoration depends on focus, so the rest of this
      // document would be compared against the wrong fresh state.
      throw new Error(
        `live editor lost focus at keystroke ${segment.to} of ${note.id} — comparison is void`,
      );
    }

    for (const violation of await runLayoutInvariants(worker.page)) {
      if (seenInvariants.has(violation.invariant)) continue;
      seenInvariants.add(violation.invariant);
      failures.push(layoutFailure(note, text, segment.to, violation));
    }

    if (!comparison.equal) {
      failures.push(
        await bisect(driver, worker, note, text, previousCount, segment.to, comparison),
      );
      diverged = true;
      break; // one pinned failure per document; the rest is downstream noise
    }

    if (options.caretProbes > 0) {
      const probe = await probeCaret(
        worker,
        driver,
        note,
        text,
        segment.to,
        options,
        probeRng,
        seenInvariants,
      );
      comparisons += probe.comparisons;
      comparedPositions += probe.comparedPositions;
      documentPositions += probe.documentPositions;
      failures.push(...probe.violations);
      recordErrors();
      if (probe.failure) {
        failures.push(probe.failure);
        diverged = true;
        break;
      }
    }

    previousCount = segment.to;
  }

  recordErrors();
  return {
    keystrokes: diverged ? previousCount : text.length,
    failures,
    comparisons,
    comparedPositions,
    documentPositions,
  };
}

/**
 * Park the caret somewhere behind the typing position and re-run the oracle.
 *
 * Forward-only typing never asks the editor to invalidate a decoration because
 * the CARET moved — which is exactly the invalidation that reveal decorations
 * (heading markers, list markers, link brackets) depend on, and exactly the bug
 * class open on `fix/indented-list-marker-decoration`. A selection-only
 * transaction is what an arrow key produces, so this stays inside "what typing
 * a document does" while reaching the paths typing alone cannot.
 *
 * The caret is returned to the end of the document afterwards, so the next
 * segment continues appending where it left off.
 */
async function probeCaret(
  worker: WorkerPage,
  driver: ReturnType<typeof driverOf>,
  note: CorpusNote,
  text: string,
  typedSoFar: number,
  options: Options,
  rng: () => number,
  seenInvariants: Set<string>,
): Promise<{
  failure?: Failure;
  violations: Failure[];
  comparisons: number;
  comparedPositions: number;
  documentPositions: number;
}> {
  let comparisons = 0;
  let comparedPositions = 0;
  let documentPositions = 0;
  let failure: Failure | undefined;
  const violations: Failure[] = [];

  for (let i = 0; i < options.caretProbes && !failure; i += 1) {
    const at = Math.floor(rng() * (typedSoFar + 1));
    await driver.select(at);
    const comparison = await driver.compare();
    comparisons += 1;
    comparedPositions += Math.max(0, comparison.viewport.to - comparison.viewport.from);
    documentPositions += comparison.docLength;

    // The caret-and-marker invariants only mean anything when the caret is on
    // a marker line, which is precisely what a probe arranges.
    for (const violation of await runLayoutInvariants(worker.page)) {
      if (seenInvariants.has(violation.invariant)) continue;
      seenInvariants.add(violation.invariant);
      violations.push(layoutFailure(note, text, at, violation));
    }

    if (!comparison.equal) {
      const { window, windowFrom } = textWindow(text, at);
      failure = {
        type: 'reveal-divergence',
        docId: note.id,
        keystrokeIndex: typedSoFar,
        docLength: text.length,
        signature: divergenceSignature(comparison),
        detail: `caret at ${at}: ${describeComparison(comparison)}`,
        window,
        windowFrom,
        onlyLive: comparison.onlyLive,
        onlyFresh: comparison.onlyFresh,
        viewport: comparison.viewport,
        caretAt: at,
      };
    }
  }

  await driver.select(typedSoFar);
  return { failure, violations, comparisons, comparedPositions, documentPositions };
}

function layoutFailure(
  note: CorpusNote,
  text: string,
  at: number,
  violation: LayoutViolation,
): Failure {
  const { window, windowFrom } = textWindow(text, at);
  return {
    type: 'layout-violation',
    docId: note.id,
    keystrokeIndex: at,
    docLength: text.length,
    signature: `layout:${violation.invariant}`,
    detail: violation.detail.slice(0, 500),
    window,
    windowFrom,
  };
}

/**
 * A checkpoint failure says only "somewhere in the last K keystrokes". Re-type
 * the prefix and step one character at a time to name the exact keystroke.
 */
async function bisect(
  driver: ReturnType<typeof driverOf>,
  worker: WorkerPage,
  note: CorpusNote,
  text: string,
  low: number,
  high: number,
  fallback: CorpusComparison,
): Promise<Failure> {
  let pinned: CorpusComparison = fallback;
  let cursor = low;

  await driver.reset();
  await driver.type(text.slice(0, low));
  worker.setKeystroke(low);

  const index = await findFirstFailingKeystroke(low, high, async (n) => {
    await driver.type(text.slice(cursor, n));
    cursor = n;
    worker.setKeystroke(n);
    const comparison = await driver.compare();
    if (!comparison.equal) pinned = comparison;
    return comparison.equal;
  });

  const { window, windowFrom } = textWindow(text, index);
  return {
    type: 'decoration-divergence',
    docId: note.id,
    keystrokeIndex: index,
    docLength: text.length,
    signature: divergenceSignature(pinned),
    detail: describeComparison(pinned),
    window,
    windowFrom,
    onlyLive: pinned.onlyLive,
    onlyFresh: pinned.onlyFresh,
    viewport: pinned.viewport,
    bisected: index < high,
  };
}

// ---------------------------------------------------------------------------
// Run
// ---------------------------------------------------------------------------

/** Every corpus note whose content_hash starts with `prefix`. */
async function findDocuments(corpus: string, prefix: string): Promise<CorpusNote[]> {
  const found: CorpusNote[] = [];
  for await (const note of loadCorpus(corpus)) {
    if (note.id.startsWith(prefix)) found.push(note);
  }
  return found;
}

async function main(): Promise<number> {
  const options = parseOptions(process.argv.slice(2));

  if (!existsSync(options.corpus)) {
    console.error(`corpus not found: ${options.corpus}`);
    console.error('Set $FUTO_CORPUS or pass --corpus <path to notes_corpus.jsonl[.gz]>.');
    return 2;
  }

  console.log(
    `[corpus-type] corpus=${options.corpus} sample=${options.sample} seed=${options.seed} ` +
      `checkpoint=${options.checkpoint} max-keys=${options.maxKeys} workers=${options.workers} ` +
      `caret-probes=${options.caretProbes}`,
  );

  const sampled = options.doc
    ? await findDocuments(options.corpus, options.doc)
    : await sampleCorpus(loadCorpus(options.corpus), {
        size: options.sample,
        seed: options.seed,
        minBodyLength: 16,
      });
  // M11: an empty sample must fail red, not report a clean run.
  if (sampled.length === 0) {
    console.error(
      options.doc
        ? `[corpus-type] no document in the corpus has id prefix '${options.doc}'.`
        : '[corpus-type] sampled 0 documents — nothing was tested.',
    );
    return 1;
  }
  console.log(
    options.doc
      ? `[corpus-type] ${sampled.length} document(s) matching '${options.doc}'`
      : `[corpus-type] sampled ${sampled.length} documents`,
  );

  // Emptied now, written once at the end. Appending a failure line mid-run was
  // the cause of 130 "infra errors" in the first 300-document jfedora run:
  // corpus-report/ lives inside the project, Vite's dev-server watcher sees the
  // write, forces an HMR reload, and the reload takes the DEV driver with it —
  // so every remaining document in that lane died on `__corpusDriver` being
  // undefined. The harness must not perturb the app it is measuring.
  rmSync(REPORT_DIR, { recursive: true, force: true });
  mkdirSync(REPORT_DIR, { recursive: true });

  const cleanups: Array<() => void | Promise<void>> = [];
  let devProc: ChildProcess | null = null;
  // If the dev server dies, every remaining document fails with
  // ERR_CONNECTION_REFUSED and the run reports hundreds of "infra errors" that
  // all describe the same single event — which is what a 300-document jfedora
  // run did, burying its cause. Keep the server's own last words and stop.
  let devDied: string | null = null;
  const devTail: string[] = [];
  const devUp = await tryFetch(DEV_URL).then(
    () => true,
    () => false,
  );
  if (!devUp) {
    console.log('[corpus-type] starting pnpm run dev');
    devProc = spawn('pnpm', ['run', 'dev'], { cwd: REPO, stdio: ['ignore', 'pipe', 'pipe'] });
    const keepTail = (chunk: Buffer) => {
      devTail.push(String(chunk).trimEnd());
      if (devTail.length > 40) devTail.shift();
    };
    devProc.stdout?.on('data', keepTail);
    devProc.stderr?.on('data', (d: Buffer) => {
      keepTail(d);
      process.stderr.write(`[dev!] ${d}`);
    });
    devProc.on('exit', (code, signal) => {
      devDied = `pnpm run dev exited (code=${code}, signal=${signal})`;
    });
    cleanups.push(() => devProc?.kill('SIGINT'));
    await waitForUrl(DEV_URL, 60_000);
  } else {
    console.log(`[corpus-type] reusing dev server on ${DEV_URL}`);
  }

  const browser: Browser = await chromium.launch({ headless: !options.headed });
  cleanups.push(() => browser.close());

  const probe = await openWorkerPage(browser);
  try {
    await proveOracleSees(probe.page);
  } catch (err) {
    for (const fn of cleanups.reverse()) {
      try {
        await fn();
      } catch {
        /* teardown must not mask the verdict */
      }
    }
    console.error(`[corpus-type] ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }
  await probe.page.close();

  const started = Date.now();
  const lanes = partition(sampled, options.workers);
  let completed = 0;
  let keystrokes = 0;
  let comparisons = 0;
  let comparedPositions = 0;
  let documentPositions = 0;
  let recoveries = 0;
  const failures: Failure[] = [];
  const infraErrors: string[] = [];

  await Promise.all(
    lanes.map(async (lane) => {
      let worker = await openWorkerPage(browser);
      for (const note of lane) {
        if (devDied) break;
        try {
          if (await worker.ensureReady()) recoveries += 1;
          const result = await withDeadline(
            runDocument(worker, note, options),
            DOCUMENT_DEADLINE_MS,
            `document ${note.id.slice(0, 12)}`,
          );
          keystrokes += result.keystrokes;
          comparisons += result.comparisons;
          comparedPositions += result.comparedPositions;
          documentPositions += result.documentPositions;
          failures.push(...result.failures);
          completed += 1;
          const worst = result.failures[0];
          console.log(
            `[${String(completed).padStart(4)}/${sampled.length}] ${note.id.slice(0, 12)} ` +
              `${String(result.keystrokes).padStart(5)} keys ` +
              (worst ? `FAIL ${worst.signature} @${worst.keystrokeIndex}` : 'ok'),
          );
        } catch (err) {
          completed += 1;
          const message = err instanceof Error ? err.message : String(err);
          infraErrors.push(`${note.id}: ${message}`);
          console.log(
            `[${String(completed).padStart(4)}/${sampled.length}] ${note.id.slice(0, 12)} ERROR ${message}`,
          );
          // The condition that matters is "can a page still load the app",
          // not "has the pnpm wrapper exited" — pnpm outlives a dead vite by
          // long enough to turn one event into a hundred identical failures.
          if (!devDied) {
            const reachable = await tryFetch(DEV_URL).then(
              () => true,
              () => false,
            );
            if (!reachable) devDied = `${DEV_URL} stopped answering`;
          }
          if (devDied) break;
          if (message.includes('exceeded')) {
            // The abandoned work is still running inside that page. Replace it
            // rather than hand the next document a renderer we know is stuck.
            await worker.page.close().catch(() => {});
            worker = await openWorkerPage(browser);
          }
        }
      }
      await worker.page.close().catch(() => {});
    }),
  );

  if (devDied) {
    console.error(`\n[corpus-type] ${devDied} MID-RUN. Its last output:`);
    for (const line of devTail) console.error(`  [dev] ${line}`);
    console.error('[corpus-type] every document after that point is void, not a product failure.');
  }

  // Teardown comes AFTER the report is written and printed. `browser.close()`
  // can hang, and a 23-minute run whose results die in housekeeping is worse
  // than a leaked chromium.
  writeFileSync(FAILURES_PATH, failures.map((f) => `${JSON.stringify(f)}\n`).join(''));

  const clusters: Record<string, { count: number; documents: number; example: Failure }> = {};
  for (const failure of failures) {
    const cluster = (clusters[failure.signature] ??= {
      count: 0,
      documents: 0,
      example: failure,
    });
    cluster.count += 1;
  }
  for (const signature of Object.keys(clusters)) {
    clusters[signature].documents = new Set(
      failures.filter((f) => f.signature === signature).map((f) => f.docId),
    ).size;
  }

  // What fraction of the typed text the oracle actually got to look at. CM6
  // renders only its viewport, and the comparison is restricted to the range
  // BOTH views had rendered — so this is the number that turns "no divergences"
  // into a claim about the document rather than about an empty intersection.
  const viewportCoverage =
    documentPositions > 0 ? Number((comparedPositions / documentPositions).toFixed(4)) : 0;

  const byType = (type: FailureType) => failures.filter((f) => f.type === type).length;
  const summary = {
    corpus: options.corpus,
    seed: options.seed,
    sample: sampled.length,
    checkpoint: options.checkpoint,
    maxKeys: options.maxKeys,
    workers: options.workers,
    caretProbes: options.caretProbes,
    documents: completed,
    keystrokes,
    driverRecoveries: recoveries,
    comparisons,
    viewportCoverage,
    wallSeconds: Math.round((Date.now() - started) / 1000),
    failures: failures.length,
    byType: {
      'decoration-divergence': byType('decoration-divergence'),
      'reveal-divergence': byType('reveal-divergence'),
      'layout-violation': byType('layout-violation'),
      'page-error': byType('page-error'),
      'console-error': byType('console-error'),
    },
    devServerDied: devDied,
    excludedKinds: [...EXCLUDED_KINDS].sort(),
    infraErrors,
    clusters,
  };
  writeFileSync(SUMMARY_PATH, `${JSON.stringify(summary, null, 2)}\n`);

  console.log(
    `\n[corpus-type] ${completed} docs, ${keystrokes} keystrokes, ${comparisons} comparisons ` +
      `covering ${(viewportCoverage * 100).toFixed(1)}% of typed text, ${summary.wallSeconds}s, ` +
      `${failures.length} failures, ${infraErrors.length} infra errors`,
  );
  for (const [signature, cluster] of Object.entries(clusters).sort(
    (a, b) => b[1].count - a[1].count,
  )) {
    console.log(
      `  ${String(cluster.count).padStart(4)}× ${signature} (${cluster.documents} docs) — ` +
        `e.g. ${cluster.example.docId.slice(0, 12)}@${cluster.example.keystrokeIndex}: ${cluster.example.detail}`,
    );
  }
  console.log(`[corpus-type] report: ${path.relative(REPO, SUMMARY_PATH)}`);

  for (const fn of cleanups.reverse()) {
    // A hung browser.close() must not outlive the report it is cleaning up
    // after; the process exits explicitly below either way.
    await Promise.race([
      Promise.resolve(fn()).catch(() => {}),
      new Promise((r) => setTimeout(r, 15_000)),
    ]);
  }

  // M11: no silent green. Each of these is a way for a broken harness to look
  // exactly like a clean run.
  if (devDied) return 2;
  if (keystrokes === 0) {
    console.error('[corpus-type] typed 0 keystrokes — the harness did not run.');
    return 1;
  }
  if (comparisons === 0) {
    console.error('[corpus-type] ran 0 comparisons — nothing was checked.');
    return 1;
  }
  if (viewportCoverage < 0.2) {
    console.error(
      `[corpus-type] the oracle only saw ${(viewportCoverage * 100).toFixed(1)}% of the typed ` +
        'text (viewport intersection). A verdict from that is not worth reporting — shrink ' +
        '--max-keys or give the editor a taller window.',
    );
    return 1;
  }
  return failures.length > 0 || infraErrors.length > 0 ? 1 : 0;
}

if (process.argv[1] && import.meta.url === `file://${process.argv[1]}`) {
  main().then(
    (code) => process.exit(code),
    (err) => {
      console.error(err);
      process.exit(2);
    },
  );
}
