import { expect, test, type Page } from '@playwright/test';

interface PerfWindow extends Window {
  __notesShellTest: {
    flushSave(): Promise<void>;
    getState(): { originalId: string | null };
  };
  __testNotes: {
    deleteAllContent(): Promise<void>;
    readNote(id: string): Promise<string>;
    writeNote(id: string, content: string): Promise<unknown>;
  };
  __tiptapGetEditor(): {
    state: { doc: { content: { size: number }; textContent: string } };
    commands: {
      focus(): boolean;
      insertContent(content: string): boolean;
      setTextSelection(position: number): boolean;
      undo(): boolean;
    };
  };
  __tiptapGetLoadStats(): {
    parseMs: number;
    createDocumentMs: number;
    mountDocumentMs: number;
    createSourceSidecarMs: number;
    totalMs: number;
  };
}

interface LargeNoteMetrics {
  sizeBytes: number;
  blockCount: number;
  openMs: number;
  typeAtBottomMs: number;
  paste64KbMs: number;
  undoPasteMs: number;
  flushSaveMs: number;
  loadBreakdown: ReturnType<PerfWindow['__tiptapGetLoadStats']>;
}

const MIB = 1024 * 1024;
const PASTE_BYTES = 64 * 1024;

function realisticLargeNote(targetBytes: number): { markdown: string; blockCount: number } {
  const blocks: string[] = [];
  let bytes = 0;
  let index = 0;
  while (bytes < targetBytes) {
    const block = [
      `## Project section ${index}`,
      '',
      `Paragraph ${index} keeps __source spelling__, a [[Project/Roadmap|wikilink]], and ` +
        `[a reference][ref-${index % 8}]. ` +
        'This sentence is intentionally ordinary prose with punctuation and Unicode café. '.repeat(
          18,
        ),
      '',
      `- [${index % 3 === 0 ? 'x' : ' '}] task ${index}`,
      `- nested-looking sibling with **strong text** and \`inline code ${index}\``,
      '',
    ].join('\n');
    blocks.push(block);
    bytes += Buffer.byteLength(block);
    index += 1;
  }
  blocks.push(
    ...Array.from({ length: 8 }, (_, definition) => {
      return `[ref-${definition}]: https://example.com/${definition} "Reference ${definition}"\n`;
    }),
  );
  blocks.push(`END-${Math.round(targetBytes / MIB)}MB\n`);
  return { markdown: blocks.join('\n'), blockCount: index };
}

async function openLargeNote(
  page: Page,
  id: string,
  markdown: string,
  endMarker: string,
): Promise<number> {
  await page.goto('/');
  await page.waitForFunction(() => Boolean((window as unknown as PerfWindow).__testNotes));
  await page.evaluate(
    async ({ noteId, source }) => {
      const testWindow = window as unknown as PerfWindow;
      await testWindow.__testNotes.deleteAllContent();
      await testWindow.__testNotes.writeNote(noteId, source);
    },
    { noteId: id, source: markdown },
  );

  const startedAt = await page.evaluate(() => performance.now());
  await page.evaluate((noteId) => {
    window.location.hash = `#/note/${encodeURIComponent(noteId)}`;
  }, id);
  await page.waitForSelector('[data-testid="tiptap-editor"]', { timeout: 60_000 });
  await page.waitForFunction(
    ({ noteId, marker }) => {
      const testWindow = window as unknown as PerfWindow;
      return (
        testWindow.__notesShellTest.getState().originalId === noteId &&
        testWindow.__tiptapGetEditor().state.doc.textContent.includes(marker)
      );
    },
    { noteId: id, marker: endMarker },
    { timeout: 60_000 },
  );
  return page.evaluate((start) => performance.now() - start, startedAt);
}

async function runLargeNoteWorkflow(page: Page, sizeMiB: number): Promise<LargeNoteMetrics> {
  const { markdown, blockCount } = realisticLargeNote(sizeMiB * MIB);
  const id = `TipTap performance ${sizeMiB} MB`;
  const endMarker = `END-${sizeMiB}MB`;
  const openMs = await openLargeNote(page, id, markdown, endMarker);

  const typeAtBottomMs = await page.evaluate(() => {
    const editor = (window as unknown as PerfWindow).__tiptapGetEditor();
    editor.commands.setTextSelection(editor.state.doc.content.size);
    editor.commands.focus();
    const startedAt = performance.now();
    editor.commands.insertContent(' tail-edit');
    return performance.now() - startedAt;
  });
  // ProseMirror intentionally groups adjacent input transactions into one
  // history event. Let the tail keystroke close before timing a distinct paste
  // + undo workflow, matching a person pausing between the actions.
  await page.waitForTimeout(600);

  const pastePayload = `${'Pasted prose with **bold** and [[Target]]. '.repeat(
    Math.ceil(PASTE_BYTES / 43),
  )}\n`;
  const paste64KbMs = await page.evaluate((payload) => {
    const editor = (window as unknown as PerfWindow).__tiptapGetEditor();
    editor.commands.setTextSelection(editor.state.doc.content.size);
    const clipboard = new DataTransfer();
    clipboard.setData('text/plain', payload);
    const startedAt = performance.now();
    document.querySelector('.tiptap')?.dispatchEvent(
      new ClipboardEvent('paste', {
        bubbles: true,
        cancelable: true,
        clipboardData: clipboard,
      }),
    );
    return performance.now() - startedAt;
  }, pastePayload);

  const undoPasteMs = await page.evaluate(() => {
    const editor = (window as unknown as PerfWindow).__tiptapGetEditor();
    const startedAt = performance.now();
    editor.commands.undo();
    return performance.now() - startedAt;
  });

  const flushSaveMs = await page.evaluate(async () => {
    const startedAt = performance.now();
    await (window as unknown as PerfWindow).__notesShellTest.flushSave();
    return performance.now() - startedAt;
  });
  const stored = await page.evaluate(
    (noteId) => (window as unknown as PerfWindow).__testNotes.readNote(noteId),
    id,
  );

  const unchangedPrefix = markdown.slice(0, markdown.indexOf(endMarker));
  expect(stored.startsWith(unchangedPrefix)).toBe(true);
  expect(stored).toContain(endMarker);
  expect(stored).toContain('tail-edit');
  expect(stored).not.toContain(pastePayload.slice(0, 80));

  return {
    sizeBytes: Buffer.byteLength(markdown),
    blockCount,
    openMs,
    typeAtBottomMs,
    paste64KbMs,
    undoPasteMs,
    flushSaveMs,
    loadBreakdown: await page.evaluate(() =>
      (window as unknown as PerfWindow).__tiptapGetLoadStats(),
    ),
  };
}

test.describe('TipTap large-note performance', () => {
  test.skip(
    process.env.TIPTAP_PERF !== '1',
    'Manual release benchmark: TIPTAP_PERF=1 VITE_TIPTAP_EDITOR=true',
  );
  test.describe.configure({ mode: 'serial', timeout: 180_000 });

  for (const sizeMiB of [1, 5, 10]) {
    test(`${sizeMiB} MB open, tail edit, paste, undo, and save`, async ({ page }) => {
      const metrics = await runLargeNoteWorkflow(page, sizeMiB);
      console.log(`TIPTAP_PERF ${JSON.stringify(metrics)}`);

      expect(metrics.openMs).toBeLessThan(60_000);
      expect(metrics.typeAtBottomMs).toBeLessThan(5_000);
      expect(metrics.paste64KbMs).toBeLessThan(10_000);
      expect(metrics.undoPasteMs).toBeLessThan(10_000);
      expect(metrics.flushSaveMs).toBeLessThan(15_000);
    });
  }
});
