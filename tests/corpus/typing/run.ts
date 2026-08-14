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
//
// Corpus text never enters this repo: reports carry the dataset's content_hash,
// a keystroke index, and a ≤200-character window, never a body.

import { spawn, type ChildProcess } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync, appendFileSync, existsSync } from 'node:fs';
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
import { sampleCorpus, partition } from './sample.ts';
import {
  checkpointCounts,
  segmentsBetween,
  findFirstFailingKeystroke,
  textWindow,
} from './checkpoints.ts';
import { divergenceSignature, describeComparison } from './decorationDiff.ts';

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
  sample: number;
  seed: number;
  checkpoint: number;
  maxKeys: number;
  workers: number;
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
  return {
    corpus: corpusFlag !== -1 ? argv[corpusFlag + 1] : (env.FUTO_CORPUS ?? DEFAULT_CORPUS),
    sample: numberArg(argv, 'sample', 300),
    seed: numberArg(argv, 'seed', 1337),
    checkpoint: numberArg(argv, 'checkpoint', 32),
    maxKeys: numberArg(argv, 'max-keys', 4000),
    workers: numberArg(argv, 'workers', Math.min(8, Math.max(1, os.cpus().length >> 2))),
    headed: argv.includes('--headed'),
  };
}

// ---------------------------------------------------------------------------
// Failure records
// ---------------------------------------------------------------------------

type FailureType = 'decoration-divergence' | 'layout-violation' | 'page-error' | 'console-error';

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
}

// ---------------------------------------------------------------------------
// Browser plumbing
// ---------------------------------------------------------------------------

async function tryFetch(url: string): Promise<void> {
  const res = await fetch(url, { signal: AbortSignal.timeout(1500) });
  if (!res.ok) throw new Error(`${url} -> ${res.status}`);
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
}

async function openWorkerPage(browser: Browser): Promise<WorkerPage> {
  const page = await browser.newPage();
  let keystroke = 0;
  const errors: Array<{ type: 'page-error' | 'console-error'; message: string; at: number }> = [];

  page.on('pageerror', (err) => {
    errors.push({ type: 'page-error', message: err.message, at: keystroke });
  });
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return;
    errors.push({ type: 'console-error', message: msg.text().slice(0, 500), at: keystroke });
  });

  await page.goto(`${DEV_URL}/#/note/new`);
  await page.waitForSelector('.cm-editor', { timeout: 30_000 });
  await page.waitForFunction(
    () => Boolean((window as never as { __corpusDriver?: unknown }).__corpusDriver),
    null,
    {
      timeout: 30_000,
    },
  );
  // A real CDP click, not `view.focus()`: reveal decorations key off
  // `hasFocus`, which needs the contentDOM to be the document's activeElement.
  await page.click('.cm-content');

  return {
    page,
    drainErrors: () => errors.splice(0, errors.length),
    setKeystroke: (n) => {
      keystroke = n;
    },
  };
}

// ---------------------------------------------------------------------------
// In-page driver calls
// ---------------------------------------------------------------------------

interface InPageDriver {
  reset(): Promise<void>;
  type(text: string): Promise<void>;
  compare(): Promise<CorpusComparison>;
  doc(): string;
}

function driverOf(page: Page) {
  const call = <K extends keyof InPageDriver>(method: K, arg?: string) =>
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
    compare: () => call('compare') as Promise<CorpusComparison>,
    doc: () => call('doc') as Promise<string>,
  };
}

// ---------------------------------------------------------------------------
// One document
// ---------------------------------------------------------------------------

interface DocResult {
  keystrokes: number;
  failures: Failure[];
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

  for (const segment of segments) {
    await driver.type(segment.text);
    worker.setKeystroke(segment.to);

    const comparison = await driver.compare();
    recordErrors();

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
    previousCount = segment.to;
  }

  recordErrors();
  return { keystrokes: diverged ? previousCount : text.length, failures };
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

async function main(): Promise<number> {
  const options = parseOptions(process.argv.slice(2));

  if (!existsSync(options.corpus)) {
    console.error(`corpus not found: ${options.corpus}`);
    console.error('Set $FUTO_CORPUS or pass --corpus <path to notes_corpus.jsonl[.gz]>.');
    return 2;
  }

  console.log(
    `[corpus-type] corpus=${options.corpus} sample=${options.sample} seed=${options.seed} ` +
      `checkpoint=${options.checkpoint} max-keys=${options.maxKeys} workers=${options.workers}`,
  );

  const sampled = await sampleCorpus(loadCorpus(options.corpus), {
    size: options.sample,
    seed: options.seed,
    minBodyLength: 16,
  });
  // M11: an empty sample must fail red, not report a clean run.
  if (sampled.length === 0) {
    console.error('[corpus-type] sampled 0 documents — nothing was tested.');
    return 1;
  }
  console.log(`[corpus-type] sampled ${sampled.length} documents`);

  rmSync(REPORT_DIR, { recursive: true, force: true });
  mkdirSync(REPORT_DIR, { recursive: true });
  writeFileSync(FAILURES_PATH, '');

  const cleanups: Array<() => void | Promise<void>> = [];
  let devProc: ChildProcess | null = null;
  const devUp = await tryFetch(DEV_URL).then(
    () => true,
    () => false,
  );
  if (!devUp) {
    console.log('[corpus-type] starting pnpm run dev');
    devProc = spawn('pnpm', ['run', 'dev'], { cwd: REPO, stdio: ['ignore', 'pipe', 'pipe'] });
    devProc.stderr?.on('data', (d) => process.stderr.write(`[dev!] ${d}`));
    cleanups.push(() => devProc?.kill('SIGINT'));
    await waitForUrl(DEV_URL, 60_000);
  } else {
    console.log(`[corpus-type] reusing dev server on ${DEV_URL}`);
  }

  const browser: Browser = await chromium.launch({ headless: !options.headed });
  cleanups.push(() => browser.close());

  const started = Date.now();
  const lanes = partition(sampled, options.workers);
  let completed = 0;
  let keystrokes = 0;
  const failures: Failure[] = [];
  const infraErrors: string[] = [];

  await Promise.all(
    lanes.map(async (lane) => {
      const worker = await openWorkerPage(browser);
      for (const note of lane) {
        try {
          const result = await runDocument(worker, note, options);
          keystrokes += result.keystrokes;
          for (const failure of result.failures) {
            failures.push(failure);
            appendFileSync(FAILURES_PATH, `${JSON.stringify(failure)}\n`);
          }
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
        }
      }
      await worker.page.close();
    }),
  );

  for (const fn of cleanups.reverse()) {
    try {
      await fn();
    } catch {
      /* teardown must not mask the verdict */
    }
  }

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

  const byType = (type: FailureType) => failures.filter((f) => f.type === type).length;
  const summary = {
    corpus: options.corpus,
    seed: options.seed,
    sample: sampled.length,
    checkpoint: options.checkpoint,
    maxKeys: options.maxKeys,
    workers: options.workers,
    documents: completed,
    keystrokes,
    wallSeconds: Math.round((Date.now() - started) / 1000),
    failures: failures.length,
    byType: {
      'decoration-divergence': byType('decoration-divergence'),
      'layout-violation': byType('layout-violation'),
      'page-error': byType('page-error'),
      'console-error': byType('console-error'),
    },
    infraErrors,
    clusters,
  };
  writeFileSync(SUMMARY_PATH, `${JSON.stringify(summary, null, 2)}\n`);

  console.log(
    `\n[corpus-type] ${completed} docs, ${keystrokes} keystrokes, ${summary.wallSeconds}s, ` +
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

  // M11: no silent green. Zero keystrokes means the harness never typed, which
  // is a harness failure wearing a passing run's clothes.
  if (keystrokes === 0) {
    console.error('[corpus-type] typed 0 keystrokes — the harness did not run.');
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
