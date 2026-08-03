import assert from 'node:assert/strict';
import { beforeAll, describe, it } from 'vitest';
import { JSDOM } from 'jsdom';
import { Editor, type JSONContent } from '@tiptap/core';
import { MarkdownManager } from '@tiptap/markdown';
import { getCasesDir, loadSpecCases } from '../../../../markdown-spec/loader';
import { tiptapMarkdownExtensions } from './extensions';
import { LocalizedMarkdownSession } from './localizedMarkdown';
import { anchorMarkdownDocument } from './sourceAnchors';
import { TiptapMarkdownAdapter } from './tiptapMarkdownAdapter';

// The 268-case corpus guard proves identity round-trip and append-only edits.
// This sweep covers the class where corruption is silent: a REAL ProseMirror
// edit at the first and last text offset of EVERY top-level block of EVERY case
// — escapes, entities, inline #tag, soft/hard breaks and fence interiors
// included, because the corpus already contains them.
//
// Three outcomes are tracked per edit, and only the first two are defects:
//
//   1. neighborBytes — a source byte outside the edited block changed. Keeping
//      untouched blocks byte-identical is the sidecar's whole promise.
//   2. meaning — reparsing the serialized Markdown does not yield the document
//      the editor holds. A dropped escape or a rewritten code fence changes
//      meaning without changing anything a byte check would notice.
//   3. editedBlockChurn — the edited block's own source was rewritten beyond the
//      inserted text (a bare autolink becoming an inline link, a table
//      re-padding). Permitted by design: an edited block is re-serialized. Kept
//      as a visible number because it is what a user notices in a diff.
//
// Failing closed with UnsupportedLocalizedMarkdownEditError is always allowed:
// loud refusal is the designed outcome for syntax TipTap does not own.

const SENTINEL = 'Xq7';

interface SweepFailure {
  caseName: string;
  blockIndex: number;
  edge: 'start' | 'end';
  kind: 'neighborBytes' | 'meaning';
  detail: string;
}

beforeAll(() => {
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
});

function persistentBlocks(document: JSONContent): JSONContent[] {
  return (document.content ?? []).filter(
    (node) => node.type !== 'paragraph' || (node.content?.length ?? 0) > 0,
  );
}

/**
 * Byte offset where each top-level block's source slice ends, derived through
 * the public serializer: serializing the first k blocks of the untouched
 * document emits exactly `leading` plus the first k source slices, so its length
 * is that boundary. Returns null when the derivation does not reconstruct the
 * source — reference definitions are re-emitted as orphans once their owning
 * block is dropped, so those cases get no byte check rather than a wrong one.
 */
function blockBoundaries(
  session: LocalizedMarkdownSession,
  document: JSONContent,
  markdown: string,
): number[] | null {
  const blocks = document.content ?? [];
  const boundaries: number[] = [];
  for (let count = 0; count <= blocks.length; count += 1) {
    boundaries.push(session.serialize({ ...document, content: blocks.slice(0, count) }).length);
  }
  const monotonic = boundaries.every(
    (boundary, index) => index === 0 || boundary >= boundaries[index - 1],
  );
  if (!monotonic || boundaries[0] !== 0 || boundaries[blocks.length] !== markdown.length) {
    return null;
  }
  return boundaries;
}

function persistentChildIndexes(editor: Editor): number[] {
  const indexes: number[] = [];
  editor.state.doc.forEach((node, _position, index) => {
    if (node.type.name === 'paragraph' && node.content.size === 0) return;
    indexes.push(index);
  });
  return indexes;
}

function textEdges(editor: Editor, childIndex: number): { start: number; end: number } | null {
  let blockStart = 0;
  for (let index = 0; index < childIndex; index += 1) {
    blockStart += editor.state.doc.child(index).nodeSize;
  }

  let start = -1;
  let end = -1;
  editor.state.doc.child(childIndex).descendants((node, position) => {
    if (!node.isText) return true;
    const absolute = blockStart + 1 + position;
    if (start < 0) start = absolute;
    end = absolute + (node.text?.length ?? 0);
    return true;
  });
  return start < 0 ? null : { start, end };
}

/**
 * Comparable form of a document. Both sides are rebuilt through the editor's
 * schema so extension attribute defaults apply equally, in-memory-only source
 * anchors are dropped, and mark order, key order, and empty attribute bags are
 * normalized — none of those are content differences.
 */
function comparableDocument(editor: Editor, document: JSONContent): string {
  const isEmptyContainer = (value: unknown): boolean =>
    Array.isArray(value)
      ? value.length === 0
      : Boolean(value) && typeof value === 'object' && Object.keys(value as object).length === 0;

  const sortedMarks = (marks: unknown): unknown =>
    Array.isArray(marks)
      ? marks
          .map((mark) => canonical(mark))
          .sort((left, right) => JSON.stringify(left).localeCompare(JSON.stringify(right)))
      : canonical(marks);

  const canonical = (value: unknown): unknown => {
    if (Array.isArray(value)) return value.map(canonical);
    if (!value || typeof value !== 'object') return value;
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([key, entry]) => key !== 'sourceAnchor' && entry !== undefined && entry !== null)
        .map(([key, entry]) => [key, key === 'marks' ? sortedMarks(entry) : canonical(entry)])
        .filter(([, entry]) => !isEmptyContainer(entry))
        .sort(([left], [right]) => String(left).localeCompare(String(right))),
    );
  };

  const schemaNormalized = editor.schema
    .nodeFromJSON({ ...document, content: persistentBlocks(document) })
    .toJSON() as JSONContent;
  return JSON.stringify(canonical(schemaNormalized));
}

describe('localized TipTap Markdown edit sweep', () => {
  it('preserves neighbor bytes and document meaning for an edit in every corpus block', () => {
    const codec = new MarkdownManager({ extensions: tiptapMarkdownExtensions() });
    const editor = new Editor({
      element: document.querySelector('#root') as HTMLElement,
      extensions: tiptapMarkdownExtensions(),
      content: '',
    });
    const adapter = new TiptapMarkdownAdapter(editor);
    const cases = loadSpecCases(getCasesDir());
    assert.equal(cases.length, 268);

    const failures: SweepFailure[] = [];
    const failedClosed: string[] = [];
    const churned: string[] = [];
    let edits = 0;
    let skipped = 0;
    let casesWithoutByteCheck = 0;
    let blocksWithoutText = 0;
    let unsupportedPositions = 0;

    for (const specCase of cases) {
      const parsed = anchorMarkdownDocument(codec.parse(specCase.markdown));
      const reference = new LocalizedMarkdownSession(specCase.markdown, codec, parsed);
      if (reference.preservationMode !== 'localized') {
        skipped += 1;
        continue;
      }
      const boundaries = blockBoundaries(
        reference,
        { ...parsed, content: persistentBlocks(parsed) },
        specCase.markdown,
      );
      if (!boundaries) casesWithoutByteCheck += 1;

      for (const edge of ['start', 'end'] as const) {
        adapter.load(specCase.markdown);
        if (adapter.preservationMode !== 'localized') {
          skipped += 1;
          break;
        }
        const children = persistentChildIndexes(editor);
        const canCheckBytes = boundaries !== null && children.length + 1 === boundaries.length;

        for (let slot = 0; slot < children.length; slot += 1) {
          adapter.load(specCase.markdown);
          const edges = textEdges(editor, children[slot]);
          if (!edges) {
            blocksWithoutText += 1;
            continue;
          }

          const before = JSON.stringify(editor.state.doc.toJSON());
          try {
            editor.commands.insertContentAt(edge === 'start' ? edges.start : edges.end, SENTINEL);
          } catch {
            // A few inline atoms expose a text offset ProseMirror will not accept
            // plain text at. Not a serializer concern; counted for honest coverage.
            unsupportedPositions += 1;
            continue;
          }
          if (JSON.stringify(editor.state.doc.toJSON()) === before) continue;
          edits += 1;

          const result = adapter.serialize();
          if (!result.ok) {
            failedClosed.push(`${specCase.name} block ${slot} ${edge}`);
            continue;
          }

          if (canCheckBytes && boundaries) {
            const expectedPrefix = specCase.markdown.slice(0, boundaries[slot]);
            const expectedSuffix = specCase.markdown.slice(boundaries[slot + 1]);
            if (!result.markdown.startsWith(expectedPrefix)) {
              failures.push({
                caseName: specCase.name,
                blockIndex: slot,
                edge,
                kind: 'neighborBytes',
                detail: `bytes before the block changed: expected prefix ${JSON.stringify(
                  expectedPrefix,
                )}, got ${JSON.stringify(result.markdown.slice(0, expectedPrefix.length + 8))}`,
              });
            } else if (!result.markdown.endsWith(expectedSuffix)) {
              failures.push({
                caseName: specCase.name,
                blockIndex: slot,
                edge,
                kind: 'neighborBytes',
                detail: `bytes after the block changed: expected suffix ${JSON.stringify(
                  expectedSuffix,
                )}, got ${JSON.stringify(result.markdown.slice(-(expectedSuffix.length + 8)))}`,
              });
            }
          }

          const reparsed = comparableDocument(editor, codec.parse(result.markdown));
          const held = comparableDocument(editor, editor.state.doc.toJSON() as JSONContent);
          if (reparsed !== held) {
            failures.push({
              caseName: specCase.name,
              blockIndex: slot,
              edge,
              kind: 'meaning',
              detail: `${JSON.stringify(specCase.markdown)} -> ${JSON.stringify(result.markdown)}`,
            });
          } else if (result.markdown.replace(SENTINEL, '') !== specCase.markdown) {
            churned.push(`${specCase.name} block ${slot} ${edge}`);
          }
        }
      }
    }

    editor.destroy();

    const report = [
      `edits applied: ${edits}`,
      `blocks with no text offset: ${blocksWithoutText}`,
      `insert positions ProseMirror rejected: ${unsupportedPositions}`,
      `skipped (not localized): ${skipped}`,
      `cases without a byte check (reference definitions): ${casesWithoutByteCheck}`,
      `failed closed (loud, permitted): ${failedClosed.length}`,
      `edited-block source churn (permitted): ${churned.length}`,
      `DEFECTS: ${failures.length}`,
      ...failures.map(
        (failure) => `  ${failure.kind} — ${failure.caseName} ${failure.edge}: ${failure.detail}`,
      ),
    ].join('\n');

    assert.equal(failures.length, 0, report);
    // Locked so a regression cannot quietly shrink coverage or widen refusal.
    // All 23 refusals are adversarial corpus shapes: HTML in prose, and the
    // escape/delimiter cases TipTap's serializer cannot re-emit faithfully
    // (double-backtick code spans, escaped table pipes, escaped headings,
    // mismatched emphasis, four/five-star runs, nested fences). None is an
    // ordinary edit.
    assert.ok(edits >= 594, report);
    assert.equal(failedClosed.length, 23, report);
  }, 600_000);
});
