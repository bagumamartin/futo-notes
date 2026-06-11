// @vitest-environment jsdom
/**
 * Focused editor microbenchmarks. Skipped by default; run with:
 *
 *   PERF_BENCH=1 pnpm exec vitest run src/lib/liveMarkdownTransform.perf.bench.test.ts
 */
import { afterEach, describe, it, vi } from 'vitest';
import { EditorView } from '@codemirror/view';
import { markdown } from '@codemirror/lang-markdown';
import type { NotePreview } from '../types';

vi.mock('$lib/platform');

const RUN = process.env.PERF_BENCH === '1';
const views: EditorView[] = [];

afterEach(() => {
  for (const view of views) view.destroy();
  views.length = 0;
  vi.restoreAllMocks();
});

function bench(label: string, iters: number, fn: () => unknown): void {
  for (let i = 0; i < Math.max(1, Math.floor(iters / 10)); i++) fn();
  const start = performance.now();
  let sink = 0;
  for (let i = 0; i < iters; i++) {
    const r = fn();
    if (typeof r === 'number') sink += r;
  }
  const elapsed = performance.now() - start;
  console.log(
    `${label.padEnd(48)} ${iters} iters in ${elapsed.toFixed(2)}ms ` +
      `(${((elapsed * 1000) / iters).toFixed(2)}µs/op) sink=${sink}`,
  );
}

function makeWikilinkNotes(count: number): NotePreview[] {
  const notes: NotePreview[] = [];
  const base = Date.now();
  for (let i = 0; i < count; i++) {
    notes.push({
      id: `Folder ${i.toString().padStart(4, '0')}/Target ${i.toString().padStart(4, '0')}`,
      title: `Target ${i.toString().padStart(4, '0')}`,
      preview: '',
      modificationTime: base - i,
      tags: [],
    });
  }
  return notes;
}

function makeWikilinkDoc(count: number): string {
  const lines: string[] = ['cursor movement line for repeated rebuilds'];
  for (let i = 0; i < count; i++) {
    lines.push(`Reference ${i}: [[Target ${i.toString().padStart(4, '0')}]] in running text.`);
  }
  return lines.join('\n');
}

function makeTagClipDoc(lines: number): string {
  const docLines = ['cursor movement line for repeated rebuilds'];
  for (let i = 0; i < lines; i++) {
    const suffix = i.toString().padStart(4, '0');
    docLines.push(
      `**Bold ${suffix} *italic ${suffix}* [label ${suffix}](https://example.com/${suffix}) ` +
        `[[Target ${(i % 50).toString().padStart(4, '0')}]] ` +
        `#tag${suffix} #topic${i % 17}** ` +
        '`#skip-tag [[Target 0000]]`',
    );
  }
  return docLines.join('\n');
}

function makeLargeMarkdownDoc(lines: number): string {
  const docLines = ['plain cursor movement line with no markdown source tokens'];
  for (let i = 0; i < lines; i++) {
    const suffix = i.toString().padStart(4, '0');
    switch (i % 10) {
      case 0:
        docLines.push(`## Heading ${suffix} with [[Target ${(i % 50).toString().padStart(4, '0')}]]`);
        break;
      case 1:
        docLines.push(`- task-ish line ${suffix} with *italic* and **bold** and #tag${i % 23}`);
        break;
      case 2:
        docLines.push(`> Quote ${suffix} with [link](https://example.com/${suffix}) and \`#code\``);
        break;
      case 3:
        docLines.push(`[[Target ${(i % 50).toString().padStart(4, '0')}]] #topic${i % 17} plain text`);
        break;
      default:
        docLines.push(`Paragraph ${suffix} has ordinary words and enough text to keep the document large.`);
        break;
    }
  }
  return docLines.join('\n');
}

function makeCrossLineCursorDoc(lines: number): string {
  const docLines = [
    'first plain cursor line with ordinary words',
    'second plain cursor line with ordinary words',
  ];
  for (let i = 0; i < lines; i++) {
    const suffix = i.toString().padStart(4, '0');
    switch (i % 6) {
      case 0:
        docLines.push(`## Heading ${suffix} with [[Target ${(i % 50).toString().padStart(4, '0')}]]`);
        break;
      case 1:
        docLines.push(`Paragraph ${suffix} with **bold** and *italic* and #tag${i % 23}`);
        break;
      case 2:
        docLines.push(`> Quote ${suffix} with [link](https://example.com/${suffix}) and \`#code\``);
        break;
      default:
        docLines.push(`Paragraph ${suffix} has ordinary words and [[Target ${(i % 50).toString().padStart(4, '0')}]].`);
        break;
    }
  }
  return docLines.join('\n');
}

function makeWikilinkHeavyCursorDoc(lines: number): string {
  const docLines = [
    'first plain cursor line with ordinary words',
    'second plain cursor line with ordinary words',
  ];
  for (let i = 0; i < lines; i++) {
    docLines.push(
      `Reference ${i.toString().padStart(4, '0')} [[Target ${(i % 50).toString().padStart(4, '0')}]] has ordinary words.`,
    );
  }
  return docLines.join('\n');
}

function makeDecoratedPlainEditDoc(lines: number): string {
  const docLines = ['prefix [[Target 0000]] suffix plain words'];
  for (let i = 0; i < lines; i++) {
    docLines.push(`Paragraph ${i.toString().padStart(4, '0')} has ordinary words and [[Target ${(i % 50).toString().padStart(4, '0')}]].`);
  }
  return docLines.join('\n');
}

function makeLinkBoundaryEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    const suffix = i.toString().padStart(4, '0');
    docLines.push(
      `[label ${suffix}](https://example.com/${suffix}) [[Target ${(i % 50).toString().padStart(4, '0')}]] suffix plain words`,
    );
  }
  return docLines.join('\n');
}

function makeEmphasisBoundaryEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    const suffix = i.toString().padStart(4, '0');
    docLines.push(
      `**bold ${suffix}** [[Target ${(i % 50).toString().padStart(4, '0')}]] suffix plain words`,
    );
  }
  return docLines.join('\n');
}

function makeBlockquotePlainEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    docLines.push(
      `> prefix ${i.toString().padStart(4, '0')} [[Target ${(i % 50).toString().padStart(4, '0')}]] suffix plain words`,
    );
  }
  return docLines.join('\n');
}

function makeListMarkerBoundaryEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    docLines.push(
      `- prefix ${i.toString().padStart(4, '0')} [[Target ${(i % 50).toString().padStart(4, '0')}]] suffix plain words`,
    );
  }
  return docLines.join('\n');
}

function makeHeadingPlainEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    docLines.push(
      `## Heading ${i.toString().padStart(4, '0')} [[Target ${(i % 50).toString().padStart(4, '0')}]] suffix plain words`,
    );
  }
  return docLines.join('\n');
}

function makeTrailingPlainEditDoc(lines: number): string {
  const docLines: string[] = [];
  for (let i = 0; i < lines; i++) {
    docLines.push(`Paragraph ${i.toString().padStart(4, '0')} has ordinary words and [[Target ${(i % 50).toString().padStart(4, '0')}]].`);
  }
  docLines.push('trailing plain line with ordinary words for repeated edits');
  return docLines.join('\n');
}

describe.skipIf(!RUN)('perf bench: live markdown wikilinks', () => {
  it('same-line cursor rebuilds with 50 wikilinks and 2000 note IDs', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(2000));

    const view = new EditorView({
      doc: makeWikilinkDoc(50),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    let anchor = 0;
    bench('liveMarkdown wikilink cursor rebuild', 200, () => {
      anchor = anchor === 0 ? 1 : 0;
      view.dispatch({ selection: { anchor } });
      return view.state.selection.main.head;
    });
  });
});

describe.skipIf(!RUN)('perf bench: live markdown code checks and clipMark', () => {
  it('same-line cursor rebuilds with tags, code false positives, and nested marks', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeTagClipDoc(800),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    let anchor = 0;
    bench('liveMarkdown tags/code/clip rebuild', 100, () => {
      anchor = anchor === 0 ? 1 : 0;
      view.dispatch({ selection: { anchor } });
      return view.state.selection.main.head;
    });
  }, 30_000);
});

describe.skipIf(!RUN)('perf bench: live markdown selection movement', () => {
  it('same-line cursor moves through plain text in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeLargeMarkdownDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    let anchor = 0;
    bench('liveMarkdown plain cursor move 5k', 200, () => {
      anchor = anchor === 3 ? 4 : 3;
      view.dispatch({ selection: { anchor } });
      return view.state.selection.main.head;
    });
  }, 30_000);

  it('cross-line cursor moves between plain lines in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeCrossLineCursorDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const secondLine = view.state.doc.line(2);
    let useSecond = false;
    bench('liveMarkdown cross-line plain cursor 5k', 100, () => {
      useSecond = !useSecond;
      view.dispatch({ selection: { anchor: useSecond ? secondLine.from + 3 : firstLine.from + 3 } });
      return view.state.selection.main.head;
    });
  }, 30_000);

  it('cross-line cursor moves in a 5000-wikilink note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeWikilinkHeavyCursorDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const secondLine = view.state.doc.line(2);
    let useSecond = false;
    bench('liveMarkdown cross-line wikilink scan 5k', 100, () => {
      useSecond = !useSecond;
      view.dispatch({ selection: { anchor: useSecond ? secondLine.from + 3 : firstLine.from + 3 } });
      return view.state.selection.main.head;
    });
  }, 30_000);
});

describe.skipIf(!RUN)('perf bench: live markdown plain edits', () => {
  it('single-character plain-text edits in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownRefresh, liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const makeView = () => {
      const view = new EditorView({
        doc: makeLargeMarkdownDoc(5000),
        extensions: [markdown(), liveMarkdownTransform],
        parent: document.body,
      });
      views.push(view);
      return view;
    };

    const fullRebuildView = makeView();
    let fullInserted = false;
    bench('liveMarkdown plain edit full rebuild 5k', 100, () => {
      fullRebuildView.dispatch({
        changes: fullInserted
          ? { from: 5, to: 6, insert: '' }
          : { from: 5, insert: 'x' },
        effects: liveMarkdownRefresh.of(null),
      });
      fullInserted = !fullInserted;
      return fullRebuildView.state.doc.length;
    });

    const mappedView = makeView();
    let mappedInserted = false;
    bench('liveMarkdown plain edit mapped 5k', 100, () => {
      mappedView.dispatch({
        changes: mappedInserted
          ? { from: 5, to: 6, insert: '' }
          : { from: 5, insert: 'x' },
      });
      mappedInserted = !mappedInserted;
      return mappedView.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits on a decorated line in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownRefresh, liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const makeView = () => {
      const view = new EditorView({
        doc: makeDecoratedPlainEditDoc(5000),
        extensions: [markdown(), liveMarkdownTransform],
        parent: document.body,
      });
      views.push(view);
      return view;
    };

    const fullRebuildView = makeView();
    let fullInserted = false;
    bench('liveMarkdown decorated edit full rebuild 5k', 100, () => {
      fullRebuildView.dispatch({
        changes: fullInserted
          ? { from: 7, to: 8, insert: '' }
          : { from: 7, insert: 'x' },
      });
      fullInserted = !fullInserted;
      return fullRebuildView.state.doc.length;
    });

    const mappedView = makeView();
    let mappedInserted = false;
    bench('liveMarkdown decorated edit mapped 5k', 100, () => {
      mappedView.dispatch({
        changes: mappedInserted
          ? { from: 3, to: 4, insert: '' }
          : { from: 3, insert: 'x' },
      });
      mappedInserted = !mappedInserted;
      return mappedView.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits immediately after a wikilink in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeDecoratedPlainEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + firstLine.text.indexOf(']]') + 2;
    let inserted = false;
    bench('liveMarkdown wikilink-end edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits immediately after a markdown link in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeLinkBoundaryEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + firstLine.text.indexOf(')') + 1;
    let inserted = false;
    bench('liveMarkdown link-end edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 60_000);

  it('single-character plain edits immediately after emphasis in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeEmphasisBoundaryEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + firstLine.text.indexOf('** ') + 2;
    let inserted = false;
    bench('liveMarkdown emphasis-end edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 60_000);

  it('single-character plain edits after all decorations in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeTrailingPlainEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const trailingLine = view.state.doc.line(view.state.doc.lines);
    const editFrom = trailingLine.from + 9;
    let inserted = false;
    bench('liveMarkdown trailing plain edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits in blockquote body text in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeBlockquotePlainEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + '> prefix'.length;
    let inserted = false;
    bench('liveMarkdown blockquote body edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits immediately after a list marker in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeListMarkerBoundaryEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + '- '.length;
    let inserted = false;
    bench('liveMarkdown list marker-end edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 30_000);

  it('same-length plain replacements in blockquote body text in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeBlockquotePlainEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + '> pre'.length;
    let useReplacement = false;
    bench('liveMarkdown blockquote same-length replace 5k', 100, () => {
      view.dispatch({
        changes: {
          from: editFrom,
          to: editFrom + 1,
          insert: useReplacement ? 'f' : 'x',
        },
      });
      useReplacement = !useReplacement;
      return view.state.doc.length;
    });
  }, 30_000);

  it('single-character plain edits in heading body text in a 5000-line note', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const { liveMarkdownTransform } = await import('./liveMarkdownTransform');
    notesModule._replaceTestNotesForBench(makeWikilinkNotes(50));

    const view = new EditorView({
      doc: makeHeadingPlainEditDoc(5000),
      extensions: [markdown(), liveMarkdownTransform],
      parent: document.body,
    });
    views.push(view);

    const firstLine = view.state.doc.line(1);
    const editFrom = firstLine.from + '## Heading'.length;
    let inserted = false;
    bench('liveMarkdown heading body edit 5k', 100, () => {
      view.dispatch({
        changes: inserted
          ? { from: editFrom, to: editFrom + 1, insert: '' }
          : { from: editFrom, insert: 'x' },
      });
      inserted = !inserted;
      return view.state.doc.length;
    });
  }, 30_000);
});
