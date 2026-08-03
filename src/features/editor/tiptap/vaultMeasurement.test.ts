// Decision-grade measurements of the TipTap serializer against a REAL vault,
// kept checked in so the numbers in docs/plan/editor-decision.md §7 stay
// reproducible. Read-only with respect to the vault, and inert unless asked for:
//
//   FUTO_VAULT_MEASURE=1 pnpm exec vitest run \
//     src/features/editor/tiptap/vaultMeasurement.test.ts
//
// Override the vault with FUTO_VAULT_DIR, and the report destination with
// FUTO_VAULT_REPORT (default: a file under the OS temp dir, whose path is echoed
// on stderr — this runner swallows stdout). These are measurements, not
// assertions: they only fail if the vault is unreadable, so they must never join
// the default suite (they take ~40s and depend on one person's notes).
import { appendFileSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { beforeAll, describe, it } from 'vitest';
import { JSDOM } from 'jsdom';
import { Editor, type JSONContent } from '@tiptap/core';
import { tiptapMarkdownExtensions } from './extensions';
import { TiptapMarkdownAdapter } from './tiptapMarkdownAdapter';

const ENABLED = process.env.FUTO_VAULT_MEASURE === '1';
const REPORT = process.env.FUTO_VAULT_REPORT ?? join(tmpdir(), 'futo-vault-measurement.txt');

function report(section: string, lines: string[]): void {
  const text = `## ${section}\n${lines.join('\n')}\n\n`;
  appendFileSync(REPORT, text);
  process.stderr.write(`\n${text}`);
}
const VAULT = process.env.FUTO_VAULT_DIR ?? join(homedir(), 'Documents', 'futo-notes');
const SENTINEL = 'Xq7';
const OVERSIZED_BYTES = 100_000;
const BLOCKS_PER_NOTE = 12;

function listNotes(directory: string): string[] {
  const found: string[] = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue;
    const path = join(directory, entry.name);
    if (entry.isDirectory()) found.push(...listNotes(path));
    else if (entry.name.endsWith('.md')) found.push(path);
  }
  return found.sort();
}

function installDom(): void {
  const dom = new JSDOM('<div id="root"></div>', {
    pretendToBeVisual: true,
    url: 'http://localhost',
  });
  for (const key of [
    'window',
    'document',
    'navigator',
    'Node',
    'HTMLElement',
    'Element',
    'MutationObserver',
    'DOMParser',
    'getComputedStyle',
    'requestAnimationFrame',
    'cancelAnimationFrame',
    'Event',
    'MouseEvent',
  ]) {
    const candidate = dom.window[key as keyof Window];
    Object.defineProperty(globalThis, key, {
      value: typeof candidate === 'function' ? candidate.bind(dom.window) : candidate,
      configurable: true,
    });
  }
  Object.defineProperty(globalThis, 'innerHeight', { value: 800, configurable: true });
}

function newAdapter(): TiptapMarkdownAdapter {
  const editor = new Editor({
    element: document.querySelector('#root') as HTMLElement,
    extensions: tiptapMarkdownExtensions(),
    content: '',
  });
  return new TiptapMarkdownAdapter(editor);
}

function firstTextOffset(editor: Editor, childIndex: number): number | null {
  let blockStart = 0;
  for (let index = 0; index < childIndex; index += 1) {
    blockStart += editor.state.doc.child(index).nodeSize;
  }
  let found: number | null = null;
  editor.state.doc.child(childIndex).descendants((node, position) => {
    if (found !== null || !node.isText) return found === null;
    found = blockStart + 1 + position;
    return false;
  });
  return found;
}

describe.runIf(ENABLED)('vault measurement', () => {
  beforeAll(() => {
    installDom();
    writeFileSync(REPORT, '');
    process.stderr.write(`\nvault measurement report: ${REPORT}\n`);
  });

  // §7.3 and §7.4: how many notes cannot be edited at all, and how long does
  // opening cost across the real size distribution?
  it('reports the preservation-mode census and open-time distribution', () => {
    const notes = listNotes(VAULT);
    const adapter = newAdapter();
    const blockerCounts: Record<string, number> = {};
    const timings: Array<{ note: string; lines: number; ms: number }> = [];
    let exactOnly = 0;
    let identityMismatch = 0;
    let identityFailedClosed = 0;

    for (const path of notes) {
      const markdown = readFileSync(path, 'utf8');
      const relative = path.slice(VAULT.length + 1);
      const startedAt = performance.now();
      adapter.load(markdown);
      timings.push({
        note: relative,
        lines: markdown.split('\n').length,
        ms: performance.now() - startedAt,
      });

      if (adapter.preservationMode !== 'localized') {
        exactOnly += 1;
        const blocker = adapter.preservationBlocker ?? 'unknown';
        blockerCounts[blocker] = (blockerCounts[blocker] ?? 0) + 1;
      }
      const identity = adapter.serialize();
      if (!identity.ok) identityFailedClosed += 1;
      else if (identity.markdown !== markdown) identityMismatch += 1;
    }
    adapter.editor.destroy();

    const sorted = timings.map((entry) => entry.ms).sort((left, right) => left - right);
    const percentile = (fraction: number) =>
      sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * fraction))];

    report('preservation census and open time', [
      `vault: ${VAULT}`,
      `notes: ${notes.length}`,
      `exact-only (every edit throws): ${exactOnly}`,
      `blockers: ${JSON.stringify(blockerCounts)}`,
      `identity round-trip mismatch: ${identityMismatch}`,
      `identity fail-closed: ${identityFailedClosed}`,
      `open ms p50/p95/p99/max: ${percentile(0.5).toFixed(1)} / ${percentile(0.95).toFixed(
        1,
      )} / ${percentile(0.99).toFixed(1)} / ${sorted[sorted.length - 1].toFixed(1)}`,
      `notes over 1000ms: ${sorted.filter((ms) => ms > 1000).length}`,
    ]);
  }, 900_000);

  // §7.2: of real edits in real notes, how many are clean, how many rewrite the
  // edited block, and how many refuse?
  it('reports the real-world edit outcome distribution', () => {
    const notes = listNotes(VAULT);
    const adapter = newAdapter();
    const editor = adapter.editor;
    const notesWithRefusal = new Set<string>();
    let edits = 0;
    let refused = 0;
    let clean = 0;
    let churn = 0;
    let oversized = 0;

    for (const path of notes) {
      const markdown = readFileSync(path, 'utf8');
      const relative = path.slice(VAULT.length + 1);
      if (markdown.length > OVERSIZED_BYTES) {
        oversized += 1;
        continue;
      }
      adapter.load(markdown);
      if (adapter.preservationMode !== 'localized') continue;

      // Reloading per block is O(blocks x parse), so cap the per-note budget:
      // this measures a refusal rate across many notes, not exhaustive coverage
      // of one long note.
      const blockCount = Math.min(editor.state.doc.childCount, BLOCKS_PER_NOTE);
      for (let slot = 0; slot < blockCount; slot += 1) {
        adapter.load(markdown);
        if (slot >= editor.state.doc.childCount) break;
        const offset = firstTextOffset(editor, slot);
        if (offset === null) continue;
        const before = JSON.stringify(editor.state.doc.toJSON() as JSONContent);
        try {
          editor.commands.insertContentAt(offset, SENTINEL);
        } catch {
          continue;
        }
        if (JSON.stringify(editor.state.doc.toJSON()) === before) continue;
        edits += 1;

        const result = adapter.serialize();
        if (!result.ok) {
          refused += 1;
          notesWithRefusal.add(relative);
        } else if (result.markdown.replace(SENTINEL, '') === markdown) clean += 1;
        else churn += 1;
      }
    }
    editor.destroy();

    const share = (count: number) => `${count} (${((count / edits) * 100).toFixed(2)}%)`;
    report('real-world edit outcomes', [
      `notes: ${notes.length} (skipped ${oversized} over ${OVERSIZED_BYTES} bytes)`,
      `edits attempted: ${edits}`,
      `clean (only the inserted text): ${share(clean)}`,
      `edited-block churn: ${share(churn)}`,
      `refused (loud fail-closed): ${share(refused)}`,
      `notes with at least one refusing block: ${notesWithRefusal.size} (${(
        (notesWithRefusal.size / notes.length) *
        100
      ).toFixed(2)}% of the vault)`,
    ]);
  }, 900_000);
});
