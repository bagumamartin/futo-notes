import { test, expect, type Page } from '@playwright/test';

const MARKDOWN = `# A heading

Plain **bold** and _italic_ with \`code\`.

[A link](https://example.com) and [[Another note]].

> A quotation

- A bullet
1. A numbered item
- [ ] A task

---

\`\`\`ts
const answer = 42;
\`\`\`

![A sketch](missing-experiment-image.png)`;

async function openExperiment(page: Page): Promise<void> {
  await page.goto('/#/note/new');
  await page.waitForSelector('.cm-editor', { timeout: 10_000 });
  await page.waitForFunction(() => typeof (window as any).__cmGetView === 'function');
  await page.evaluate((markdown) => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: markdown },
      selection: { anchor: 0 },
    });
    view.focus();
  }, MARKDOWN);
  await page.waitForTimeout(200);
  await expect(page.locator('.brand-text')).toHaveText("what's a markdown?");
}

async function putCaret(page: Page, sourceFragment: string, offset = 0): Promise<void> {
  await page.evaluate(({ sourceFragment, offset }) => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    const start = view.state.doc.toString().indexOf(sourceFragment);
    if (start < 0) throw new Error(`Source fragment not found: ${sourceFragment}`);
    view.dispatch({ selection: { anchor: start + offset } });
  }, { sourceFragment, offset });
  await page.waitForTimeout(50);
}

async function visibleText(page: Page): Promise<string> {
  return page.locator('.cm-content').evaluate((element) => (element as HTMLElement).innerText);
}

test.describe("What's a Markdown? experiment", () => {
  test('never exposes Markdown syntax while the user moves through formatted content', async ({ page }) => {
    await openExperiment(page);

    const positions: Array<[string, number]> = [
      ['# A heading', 3],
      ['**bold**', 3],
      ['_italic_', 3],
      ['`code`', 3],
      ['[A link](https://example.com)', 4],
      ['[[Another note]]', 4],
      ['> A quotation', 0],
      ['- A bullet', 0],
      ['1. A numbered item', 0],
      ['- [ ] A task', 2],
      ['---', 1],
      ['```ts', 2],
      ['![A sketch](missing-experiment-image.png)', 4],
    ];

    for (const [fragment, offset] of positions) {
      await putCaret(page, fragment, offset);
      const rendered = await visibleText(page);
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('# A heading');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('**bold**');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('_italic_');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('`code`');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('[A link](https://example.com)');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('[[Another note]]');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('- A bullet');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('1. A numbered item');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('- [ ] A task');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('```ts');
      expect(rendered, `visible editor text with caret in ${fragment}`).not.toContain('![A sketch]');

      const quoteMarkerIsHidden = await page.locator('.cm-md-quote-marker-hidden').first().evaluate((marker) => {
        const style = getComputedStyle(marker);
        return style.fontSize === '0px' || style.color === 'rgba(0, 0, 0, 0)';
      });
      expect(quoteMarkerIsHidden, `quote marker with caret in ${fragment}`).toBe(true);
    }

    const documentText = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return view?.state.doc.toString();
    });
    expect(documentText).toBe(MARKDOWN);
  });

  test('edits rendered text while preserving its hidden Markdown wrapper', async ({ page }) => {
    await openExperiment(page);
    await putCaret(page, '**bold**', 6);
    await page.keyboard.type('er');

    await expect.poll(async () => page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return view?.state.doc.toString();
    })).toContain('**bolder**');

    const rendered = await visibleText(page);
    expect(rendered).toContain('bolder');
    expect(rendered).not.toContain('**bolder**');
  });
});
