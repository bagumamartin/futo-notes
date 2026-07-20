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

async function sourceCursor(page: Page): Promise<number> {
  return page.evaluate(() => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    return view.state.selection.main.head;
  });
}

async function sourceSelection(page: Page): Promise<{ anchor: number; head: number }> {
  return page.evaluate(() => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    const selection = view.state.selection.main;
    return { anchor: selection.anchor, head: selection.head };
  });
}

async function visibleBoundaryPoint(
  page: Page,
  text: string,
  offset: number,
): Promise<{ x: number; y: number }> {
  return page.evaluate(({ needle, boundary }) => {
    const root = document.querySelector('.cm-content.cm-whats-a-markdown');
    if (!(root instanceof HTMLElement)) throw new Error('WAM content root not found');
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      const value = node.nodeValue ?? '';
      const start = value.indexOf(needle);
      if (start >= 0) {
        if (boundary < 0 || boundary > needle.length) throw new Error('Invalid visible boundary');
        const range = document.createRange();
        const usePrevious = boundary === needle.length;
        const character = start + boundary - (usePrevious ? 1 : 0);
        range.setStart(node, character);
        range.setEnd(node, character + 1);
        const rect = range.getBoundingClientRect();
        return {
          x: usePrevious ? rect.right - 0.75 : rect.left + 0.75,
          y: rect.top + rect.height / 2,
        };
      }
      node = walker.nextNode();
    }
    throw new Error(`Visible text not found: ${needle}`);
  }, { needle: text, boundary: offset });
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

      const quoteMarkers = page.locator('.cm-md-quote-marker-hidden');
      if (await quoteMarkers.count()) {
        const quoteMarkerIsHidden = await quoteMarkers.first().evaluate((marker) => {
          const style = getComputedStyle(marker);
          return style.fontSize === '0px' || style.color === 'rgba(0, 0, 0, 0)';
        });
        expect(quoteMarkerIsHidden, `quote marker with caret in ${fragment}`).toBe(true);
      }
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

  test('format shortcuts do not insert empty Markdown markers at a caret', async ({ page }) => {
    await openExperiment(page);

    const cases = [
      { shortcut: 'Meta+b', expected: 'Plain **x**tail' },
      { shortcut: 'Meta+i', expected: 'Plain *x*tail' },
      { shortcut: 'Meta+Shift+s', expected: 'Plain ~~x~~tail' },
    ];

    for (const { shortcut, expected } of cases) {
      await page.evaluate(() => {
        const view = (window as any).__cmGetView?.();
        if (!view) throw new Error('CM EditorView not found');
        view.dispatch({
          changes: { from: 0, to: view.state.doc.length, insert: 'Plain tail' },
          selection: { anchor: 6 },
        });
        view.focus();
      });

      await page.keyboard.press(shortcut);
      expect(await page.evaluate(() => (
        (window as any).__cmGetView?.().state.doc.toString()
      )), `${shortcut} must not write an empty delimiter pair`).toBe('Plain tail');
      expect(await sourceCursor(page)).toBe(6);

      await page.keyboard.type('x');
      expect(await page.evaluate(() => (
        (window as any).__cmGetView?.().state.doc.toString()
      ))).toBe(expected);
    }
  });

  test('clicking an editable table cell keeps the table rendered', async ({ page }) => {
    await openExperiment(page);
    const markdown = `| Name | Value |
| --- | --- |
| Alpha | Beta |

After table`;
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: source.length },
      });
      view.focus();
    }, markdown);

    const table = page.locator('.sf-table');
    const cell = table.locator('.sf-table__cell', { hasText: 'Alpha' });
    await expect(table).toBeVisible();
    await cell.click();

    await expect(table).toBeVisible();
    await expect(cell).toBeFocused();
    expect(await visibleText(page)).not.toContain('| Name | Value |');
    expect(await page.evaluate(() => (
      (window as any).__cmGetView?.().state.doc.toString()
    ))).toBe(markdown);
  });

  test('moves one visible character per horizontal arrow at hidden bold boundaries', async ({ page }) => {
    await openExperiment(page);
    const markdown = 'Plain **bold** tail';
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: 0 },
      });
      view.focus();
    }, markdown);

    const boldStart = markdown.indexOf('**bold**');
    await page.evaluate((position) => {
      const view = (window as any).__cmGetView?.();
      view.dispatch({ selection: { anchor: position } });
      view.focus();
    }, boldStart + 6); // Visually immediately after "bold", before the hidden closing **.
    await page.keyboard.press('ArrowRight');
    expect(await sourceCursor(page)).toBe(boldStart + 9); // One visible step: across the following space.

    await page.evaluate((position) => {
      const view = (window as any).__cmGetView?.();
      view.dispatch({ selection: { anchor: position } });
      view.focus();
    }, boldStart + 2); // Visually immediately before "bold", after the hidden opening **.
    await page.keyboard.press('ArrowLeft');
    expect(await sourceCursor(page)).toBe(boldStart - 1); // One visible step: across the preceding space.

    await page.evaluate(({ source, position }) => {
      const view = (window as any).__cmGetView?.();
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: position },
      });
      view.focus();
    }, { source: markdown, position: boldStart + 6 });
    await page.keyboard.press('Shift+ArrowRight');
    expect(await sourceSelection(page)).toEqual({ anchor: boldStart + 8, head: boldStart + 9 });
    await page.keyboard.type('x');

    const documentText = await page.evaluate(() => (window as any).__cmGetView?.().state.doc.toString());
    expect(documentText).toBe('Plain **bold**xtail');
  });

  test('Enter splits plain prose into rich-text paragraphs', async ({ page }) => {
    await openExperiment(page);
    await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: 'Helloworld' },
        selection: { anchor: 5 },
      });
      view.focus();
    });

    await page.keyboard.press('Enter');
    const state = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return {
        doc: view?.state.doc.toString(),
        cursor: view?.state.selection.main.head,
      };
    });
    expect(state).toEqual({ doc: 'Hello\n\nworld', cursor: 7 });

    await page.keyboard.press('Backspace');
    const joined = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return {
        doc: view?.state.doc.toString(),
        cursor: view?.state.selection.main.head,
      };
    });
    expect(joined).toEqual({ doc: 'Helloworld', cursor: 5 });
  });

  test('Enter splits a bullet item without exposing marker whitespace', async ({ page }) => {
    await openExperiment(page);
    await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: '- Helloworld' },
        selection: { anchor: 7 },
      });
      view.focus();
    });

    await page.keyboard.press('Enter');
    const state = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return {
        doc: view?.state.doc.toString(),
        cursor: view?.state.selection.main.head,
        rendered: view?.contentDOM.textContent,
      };
    });
    expect(state).toEqual({
      doc: '- Hello\n- world',
      cursor: 10,
      rendered: '•Hello•world',
    });
  });

  test('replacing a visible selection across bold preserves the hidden closer', async ({ page }) => {
    await openExperiment(page);
    const markdown = 'Plain **bold** tail';
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      const bold = source.indexOf('bold');
      const tail = source.indexOf('tail');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: bold + 2, head: tail + 2 },
      });
      view.focus();
    }, markdown);

    await page.keyboard.type('x');
    const state = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return {
        doc: view?.state.doc.toString(),
        cursor: view?.state.selection.main.head,
        rendered: view?.contentDOM.textContent,
      };
    });
    expect(state).toEqual({
      doc: 'Plain **box**il',
      cursor: 13,
      rendered: 'Plain boxil',
    });
  });

  test('copies blocks as rich structure and pastes them without Markdown syntax', async ({ page }) => {
    await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await openExperiment(page);
    const markdown = '# Title\n\nBody\n\nPLACE';
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      if (!view) throw new Error('CM EditorView not found');
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: {
          anchor: source.indexOf('Title'),
          head: source.indexOf('Body') + 'Body'.length,
        },
      });
      view.focus();
    }, markdown);

    await page.keyboard.press('Meta+c');
    await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      const source = view.state.doc.toString();
      const from = source.indexOf('PLACE');
      view.dispatch({ selection: { anchor: from, head: from + 'PLACE'.length } });
      view.focus();
    });
    await page.keyboard.press('Meta+v');

    const state = await page.evaluate(() => {
      const view = (window as any).__cmGetView?.();
      return { source: view.state.doc.toString(), rendered: view.contentDOM.innerText };
    });
    expect(state.source).toBe('# Title\n\nBody\n\n# Title\n\nBody');
    expect(state.rendered).not.toContain('# Title');
    expect(state.rendered.match(/Title/g)).toHaveLength(2);
  });

  test('uses TipTap-like reading typography only in the experiment', async ({ page }) => {
    await openExperiment(page);

    const geometry = await page.evaluate(() => {
      const content = document.querySelector('.cm-content.cm-whats-a-markdown');
      const heading = document.querySelector('.cm-md-h1-line');
      const quote = document.querySelector('.cm-md-quote');
      const code = document.querySelector('.cm-md-code-block:not(.cm-md-code-block-fence)');
      const language = document.querySelector('.cm-md-code-lang-label');
      if (!(content && heading && quote && code)) throw new Error('Expected rendered blocks');
      return {
        bodySize: getComputedStyle(content).fontSize,
        bodyLineHeight: getComputedStyle(content).lineHeight,
        headingSize: getComputedStyle(heading).fontSize,
        quoteStyle: getComputedStyle(quote).fontStyle,
        quoteInset: getComputedStyle(quote).paddingLeft,
        codePadding: getComputedStyle(code).paddingLeft,
        languageDisplay: language ? getComputedStyle(language).display : 'none',
      };
    });
    expect(geometry).toEqual({
      bodySize: '18px',
      bodyLineHeight: '27.9px',
      headingSize: '36px',
      quoteStyle: 'normal',
      quoteInset: '18px',
      codePadding: '14px',
      languageDisplay: 'none',
    });
  });

  test('real word clicks stay on their rendered row across rich block spacing', async ({ page }) => {
    await openExperiment(page);
    const markdown = '# Heading\n\nFirst paragraph\n\n- first bullet\n- second bullet\n\nAfter list';
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: 0 },
      });
      view.focus();
    }, markdown);

    const first = await visibleBoundaryPoint(page, 'First paragraph', 3);
    await page.mouse.click(first.x, first.y);
    expect(await sourceCursor(page)).toBe(markdown.indexOf('First paragraph') + 3);

    const after = await visibleBoundaryPoint(page, 'After list', 2);
    await page.mouse.click(after.x, after.y);
    expect(await sourceCursor(page)).toBe(markdown.indexOf('After list') + 2);
  });

  test('bullet selections keep exact forward and backward text endpoints', async ({ page }) => {
    await openExperiment(page);
    const markdown = 'Before\n\n- first bullet\n- second bullet\n\nAfter';
    await page.evaluate((source) => {
      const view = (window as any).__cmGetView?.();
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: source },
        selection: { anchor: 0 },
      });
      view.focus();
    }, markdown);
    const start = await visibleBoundaryPoint(page, 'first bullet', 0);
    const end = await visibleBoundaryPoint(page, 'second bullet', 'second bullet'.length);
    const expectedStart = markdown.indexOf('first bullet');
    const expectedEnd = markdown.indexOf('second bullet') + 'second bullet'.length;

    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(end.x, end.y, { steps: 12 });
    await page.mouse.up();
    expect(await sourceSelection(page)).toEqual({ anchor: expectedStart, head: expectedEnd });

    await page.mouse.move(end.x, end.y);
    await page.mouse.down();
    await page.mouse.move(start.x, start.y, { steps: 12 });
    await page.mouse.up();
    expect(await sourceSelection(page)).toEqual({ anchor: expectedEnd, head: expectedStart });
  });
});
