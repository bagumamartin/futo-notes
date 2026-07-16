import { expect, test, type Page } from '@playwright/test';

interface ProductTestWindow extends Window {
  __notesShellTest: {
    flushSave(): Promise<void>;
    getState(): { editorContent: string; originalId: string | null };
    handleFileChange(event: { type: 'add' | 'change' | 'unlink'; filename: string }): Promise<void>;
  };
  __testNotes: {
    deleteAllContent(): Promise<void>;
    readNote(id: string): Promise<string>;
    writeNote(id: string, content: string): Promise<unknown>;
  };
  __tiptapGetEditor(): {
    state: {
      doc: {
        descendants(
          callback: (node: { isText: boolean; text?: string }, position: number) => boolean,
        ): void;
      };
    };
    commands: {
      focus(): boolean;
      setTextSelection(position: number | { from: number; to: number }): boolean;
    };
  };
  __tiptapWaitForRecovery(): Promise<{ ok: boolean }>;
}

async function openStoredNote(page: Page, id: string, markdown: string): Promise<void> {
  await page.goto('/');
  await page.waitForFunction(() => Boolean((window as unknown as ProductTestWindow).__testNotes));
  await page.evaluate(
    async ({ id, markdown }) => {
      const testWindow = window as unknown as ProductTestWindow;
      await testWindow.__testNotes.deleteAllContent();
      await testWindow.__testNotes.writeNote(id, markdown);
    },
    { id, markdown },
  );
  await page.goto(`/#/note/${encodeURIComponent(id)}`);
  await page.waitForSelector('[data-testid="tiptap-editor"]');
  await page.waitForFunction(
    (expectedId) =>
      (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId ===
      expectedId,
    id,
  );
}

async function placeCaret(page: Page, text: string, offset: number): Promise<void> {
  await page.evaluate(
    ({ text, offset }) => {
      const editor = (window as unknown as ProductTestWindow).__tiptapGetEditor();
      let result = -1;
      editor.state.doc.descendants((node, position) => {
        if (!node.isText || result >= 0) return result < 0;
        const start = (node.text ?? '').indexOf(text);
        if (start < 0) return true;
        result = position + start + offset;
        return false;
      });
      if (result < 0) throw new Error(`Text not found: ${text}`);
      editor.commands.setTextSelection(result);
      editor.commands.focus();
    },
    { text, offset },
  );
}

async function selectText(page: Page, text: string): Promise<void> {
  await page.evaluate((selectedText) => {
    const editor = (window as unknown as ProductTestWindow).__tiptapGetEditor();
    let result = -1;
    editor.state.doc.descendants((node, position) => {
      if (!node.isText || result >= 0) return result < 0;
      const start = (node.text ?? '').indexOf(selectedText);
      if (start < 0) return true;
      result = position + start;
      return false;
    });
    if (result < 0) throw new Error(`Text not found: ${selectedText}`);
    editor.commands.setTextSelection({ from: result, to: result + selectedText.length });
    editor.commands.focus();
  }, text);
}

async function flushAndRead(page: Page, id: string): Promise<string> {
  return page.evaluate(async (noteId) => {
    const testWindow = window as unknown as ProductTestWindow;
    await testWindow.__notesShellTest.flushSave();
    return testWindow.__testNotes.readNote(noteId);
  }, id);
}

async function reopenAfterBrowserReload(page: Page, id: string, source: string): Promise<void> {
  await page.reload();
  await page.waitForFunction(() => Boolean((window as unknown as ProductTestWindow).__testNotes));
  await page.evaluate(
    async ({ noteId, markdown }) => {
      const testWindow = window as unknown as ProductTestWindow;
      await testWindow.__testNotes.writeNote(noteId, markdown);
      await testWindow.__testNotes.writeNote('recovery restart staging', 'Staging note.\n');
      window.location.hash = '#/note/recovery%20restart%20staging';
    },
    { noteId: id, markdown: source },
  );
  await page.waitForFunction(
    () =>
      (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId ===
      'recovery restart staging',
  );
  await page.evaluate((noteId) => {
    window.location.hash = `#/note/${encodeURIComponent(noteId)}`;
  }, id);
  await page.waitForFunction(
    (noteId) =>
      (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId === noteId,
    id,
  );
  await page.waitForSelector('[data-testid="tiptap-editor"]');
}

test.describe('TipTap desktop Markdown persistence boundary', () => {
  test('opening and flushing a note does not round-trip or rewrite a byte', async ({ page }) => {
    const source = [
      'First __bold__.',
      '',
      '',
      '1) ordered  ',
      '',
      '| Name | Value |',
      '| :--- | ---: |',
      '| A | old |',
      '',
      'Keep [[linked note]] exactly.',
      '',
    ].join('\r\n');
    await openStoredNote(page, 'exact roundtrip', source);

    await expect(page.locator('.tiptap')).not.toContainText('__');
    expect(await flushAndRead(page, 'exact roundtrip')).toBe(source);
  });

  test('Enter inside bold serializes only the edited paragraph region', async ({ page }) => {
    const source = 'Before __untouched__.\n\nPlain **bold** tail\n\n7) after\n';
    await openStoredNote(page, 'bold enter', source);
    await placeCaret(page, 'bold', 2);

    await page.keyboard.press('Enter');

    expect(await flushAndRead(page, 'bold enter')).toBe(
      'Before __untouched__.\n\nPlain **bo**\n\n**ld** tail\n\n7) after\n',
    );
  });

  test('Cmd-B changes semantic text without inserting visible Markdown markers', async ({
    page,
  }) => {
    const source = 'Plain tail\n\nSecond __untouched__.\n';
    await openStoredNote(page, 'bold shortcut', source);
    await placeCaret(page, 'Plain tail', 6);

    await page.keyboard.press('Meta+b');
    expect(await flushAndRead(page, 'bold shortcut')).toBe(source);

    await page.keyboard.type('x');
    await expect(page.locator('.tiptap')).not.toContainText('**');
    expect(await flushAndRead(page, 'bold shortcut')).toBe(
      'Plain **x**tail\n\nSecond __untouched__.\n',
    );
  });

  test('an edit beside a wikilink preserves the wikilink bytes exactly', async ({ page }) => {
    const source = 'Keep [[linked note]] intact.\n\nEditable paragraph.\n';
    await openStoredNote(page, 'wikilink neighbor', source);
    await placeCaret(page, 'Editable', 'Editable'.length);

    await page.keyboard.type(' changed');

    expect(await flushAndRead(page, 'wikilink neighbor')).toBe(
      'Keep [[linked note]] intact.\n\nEditable changed paragraph.\n',
    );
  });

  test('an unsafe edit fails closed and leaves the stored note untouched', async ({ page }) => {
    const source = 'Keep <u>underlined</u> intact.\n\nEditable paragraph.\n';
    await openStoredNote(page, 'unsupported html blocked', source);
    await placeCaret(page, 'Keep', 'Keep'.length);

    await page.keyboard.type(' changed');

    await expect(page.getByRole('alert')).toContainText('cannot safely rewrite');
    expect(await flushAndRead(page, 'unsupported html blocked')).toBe(source);
    expect(
      await page.evaluate(
        () =>
          Object.keys(localStorage).filter((key) => key.startsWith('futo-notes:tiptap-recovery:'))
            .length,
      ),
    ).toBe(1);

    await page.evaluate(async () => {
      const testWindow = window as unknown as ProductTestWindow;
      await testWindow.__testNotes.writeNote('recovery other', 'Other note.\n');
      window.location.hash = '#/note/recovery%20other';
    });
    await page.waitForFunction(
      () =>
        (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId ===
        'recovery other',
    );
    await page.evaluate(() => {
      window.location.hash = '#/note/unsupported%20html%20blocked';
    });
    await page.waitForFunction(
      () =>
        (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId ===
        'unsupported html blocked',
    );
    await expect(page.getByRole('alert')).toContainText('Recovered an unsaved rich-text draft');
    await expect(page.locator('.tiptap')).toContainText('Keep changed');
    expect(await flushAndRead(page, 'unsupported html blocked')).toBe(source);

    await page.getByRole('button', { name: 'Edit Markdown source' }).last().click();
    const sourceEditor = page.getByTestId('tiptap-source-editor');
    await expect(sourceEditor).toHaveValue(source.replace(/\r\n/g, '\n'));
    await sourceEditor.fill('Keep changed <u>underlined</u> intact.\n\nEditable paragraph.\n');
    await page.getByRole('button', { name: 'Use rich editor' }).click();
    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(await flushAndRead(page, 'unsupported html blocked')).toBe(
      'Keep changed <u>underlined</u> intact.\n\nEditable paragraph.\n',
    );
  });

  test('an unsafe draft survives a renderer restart', async ({ page }) => {
    const source = 'Keep <u>underlined</u> intact.\n';
    await openStoredNote(page, 'recovery restart', source);
    await placeCaret(page, 'Keep', 'Keep'.length);
    await page.keyboard.type(' changed');
    expect(
      await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapWaitForRecovery()),
    ).toEqual({ ok: true, location: 'localStorage' });

    await reopenAfterBrowserReload(page, 'recovery restart', source);

    await expect(page.getByRole('alert')).toContainText('Recovered an unsaved rich-text draft');
    await expect(page.locator('.tiptap')).toContainText('Keep changed');
    expect(await flushAndRead(page, 'recovery restart')).toBe(source);
  });

  test('an unsafe draft follows a note rename before restart', async ({ page }) => {
    const source = 'Keep <u>underlined</u> intact.\n';
    await openStoredNote(page, 'recovery before rename', source);
    await placeCaret(page, 'Keep', 'Keep'.length);
    await page.keyboard.type(' changed');
    await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapWaitForRecovery());

    await page.locator('.title-input').fill('recovery after rename');
    await page.waitForFunction(
      () =>
        (window as unknown as ProductTestWindow).__notesShellTest.getState().originalId ===
        'recovery after rename',
    );
    expect(
      await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapWaitForRecovery()),
    ).toMatchObject({ ok: true });

    await reopenAfterBrowserReload(page, 'recovery after rename', source);

    await expect(page.getByRole('alert')).toContainText('Recovered an unsaved rich-text draft');
    await expect(page.locator('.tiptap')).toContainText('Keep changed');
    expect(await flushAndRead(page, 'recovery after rename')).toBe(source);
  });

  test('IndexedDB preserves an unsafe draft when localStorage quota is exhausted', async ({
    page,
  }) => {
    await page.addInitScript(() => {
      const originalSetItem = Storage.prototype.setItem;
      Storage.prototype.setItem = function patchedSetItem(key: string, value: string): void {
        if (key.startsWith('futo-notes:tiptap-recovery:')) {
          throw new DOMException('The quota has been exceeded', 'QuotaExceededError');
        }
        originalSetItem.call(this, key, value);
      };
    });
    const source = 'Keep <u>underlined</u> intact.\n';
    await openStoredNote(page, 'recovery quota', source);
    await placeCaret(page, 'Keep', 'Keep'.length);
    await page.keyboard.type(' changed');

    expect(
      await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapWaitForRecovery()),
    ).toEqual({ ok: true, location: 'indexedDB' });

    await reopenAfterBrowserReload(page, 'recovery quota', source);
    await expect(page.getByRole('alert')).toContainText('Recovered an unsaved rich-text draft');
    await expect(page.locator('.tiptap')).toContainText('Keep changed');
    expect(await flushAndRead(page, 'recovery quota')).toBe(source);
  });

  test('editing text beside a wikilink in the same paragraph preserves its source', async ({
    page,
  }) => {
    const source = 'Keep [[linked note]] intact.\n';
    await openStoredNote(page, 'wikilink same block gap', source);
    await placeCaret(page, 'Keep', 'Keep'.length);

    await page.keyboard.type(' changed');

    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(await flushAndRead(page, 'wikilink same block gap')).toBe(
      'Keep changed [[linked note]] intact.\n',
    );
  });

  test('editing a reference-link note preserves its definitions', async ({ page }) => {
    const source = 'See [example][ref].\n\n[ref]: https://example.com\n';
    await openStoredNote(page, 'reference link gap', source);
    await placeCaret(page, 'See', 'See'.length);

    await page.keyboard.type(' changed');

    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(await flushAndRead(page, 'reference link gap')).toBe(
      'See changed [example][ref].\n\n[ref]: https://example.com\n',
    );
  });

  test('editing a table cell keeps the table rich and localizes its serialization', async ({
    page,
  }) => {
    const source = [
      'Before __keep__.',
      '',
      '| Name | Value |',
      '| :--- | ---: |',
      '| A | old |',
      '',
      'After __keep__.',
      '',
    ].join('\n');
    await openStoredNote(page, 'table edit', source);
    await expect(page.locator('.tiptap table')).toBeVisible();
    await placeCaret(page, 'old', 'old'.length);

    await page.keyboard.type(' changed');

    expect(await flushAndRead(page, 'table edit')).toBe(
      [
        'Before __keep__.',
        '',
        '| Name | Value       |',
        '| :---- | -----------: |',
        '| A    | old changed |',
        '',
        'After __keep__.',
        '',
      ].join('\n'),
    );
    await expect(page.locator('.tiptap table')).toBeVisible();
  });

  test('the desktop tag bar edits Markdown through the shared note session', async ({ page }) => {
    await openStoredNote(page, 'tag bar edit', 'Some note content.\n');

    await page.locator('.tag-add-btn').click();
    await page.locator('.tag-input').fill('project');
    await page.locator('.tag-input').press('Enter');

    expect(await flushAndRead(page, 'tag bar edit')).toBe('#project\n\nSome note content.\n');

    await page.getByRole('button', { name: 'Remove tag #project' }).click();
    expect(await flushAndRead(page, 'tag bar edit')).toBe('Some note content.\n');
  });

  test('source mode is an exact Markdown editor and returns to rich mode', async ({ page }) => {
    const source = 'First __bold__.\r\n\r\n1) item\r\n';
    await openStoredNote(page, 'source mode', source);
    expect(
      await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapGetMarkdown()),
    ).toBe(source);

    await page.getByRole('button', { name: 'Edit Markdown source' }).click();
    const sourceEditor = page.getByTestId('tiptap-source-editor');
    await expect(sourceEditor).toHaveValue(source.replace(/\r\n/g, '\n'));
    const editedSource = `${source}\r\nAdded [link][ref].\r\n\r\n[ref]: https://example.com\r\n`;
    await sourceEditor.fill(editedSource);
    expect(
      await page.evaluate(() => (window as unknown as ProductTestWindow).__tiptapGetMarkdown()),
    ).toBe(editedSource);
    await page.getByRole('button', { name: 'Use rich editor' }).click();

    await expect(page.getByTestId('tiptap-editor')).toBeVisible();
    expect(await flushAndRead(page, 'source mode')).toBe(editedSource);
  });

  test('link, task, table, and image controls edit semantic Markdown', async ({ page }) => {
    await openStoredNote(page, 'rich controls', 'Link me\n\n- [ ] task\n');

    await selectText(page, 'Link me');
    await page.getByRole('button', { name: 'Link' }).click();
    await page.getByRole('textbox', { name: 'Link URL' }).fill('https://example.com');
    await page.getByRole('button', { name: 'Apply' }).click();

    await page.locator('input[type="checkbox"]').check();
    await page.getByRole('button', { name: 'Insert image URL' }).click();
    await page.getByRole('textbox', { name: 'Image URL' }).fill('https://example.com/image.png');
    await page.getByRole('textbox', { name: 'Image alt text' }).fill('Example');
    await page.getByRole('button', { name: 'Insert', exact: true }).click();

    const markdown = await flushAndRead(page, 'rich controls');
    expect(markdown).toContain('[Link me](https://example.com)');
    expect(markdown).toContain('- [x] task');
    expect(markdown).toContain('![Example](https://example.com/image.png)');

    await page.getByRole('button', { name: 'Insert table' }).click();
    await expect(page.locator('.tiptap table')).toBeVisible();
    await expect(page.getByRole('toolbar', { name: 'Table actions' })).toBeVisible();
  });

  test('task checkboxes are full-size and centered on the first text line', async ({ page }) => {
    await openStoredNote(page, 'task checkbox geometry', '- [ ] do a this\n- [ ] not a that\n');

    const geometry = await page
      .locator('.tiptap li[data-checked]')
      .first()
      .evaluate((item) => {
        const checkbox = item.querySelector<HTMLInputElement>('input[type="checkbox"]');
        const paragraph = item.querySelector('p');
        if (!checkbox || !paragraph) throw new Error('Task row is incomplete');
        const box = checkbox.getBoundingClientRect();
        const text = paragraph.getBoundingClientRect();
        const lineHeight = Number.parseFloat(getComputedStyle(paragraph).lineHeight);
        return {
          width: box.width,
          height: box.height,
          checkboxCenter: box.top + box.height / 2,
          firstLineCenter: text.top + lineHeight / 2,
        };
      });

    expect(geometry.width).toBeGreaterThanOrEqual(18);
    expect(geometry.height).toBeGreaterThanOrEqual(18);
    expect(Math.abs(geometry.checkboxCenter - geometry.firstLineCenter)).toBeLessThanOrEqual(1.5);
  });

  test('pasting Markdown creates semantic nodes without exposing its syntax', async ({ page }) => {
    await openStoredNote(page, 'markdown paste', 'Paste here: \n');
    await placeCaret(page, 'Paste here: ', 'Paste here: '.length);

    await page.locator('.tiptap').evaluate((element) => {
      const clipboard = new DataTransfer();
      clipboard.setData('text/plain', '[[Target note|Alias]] and **bold**');
      element.dispatchEvent(
        new ClipboardEvent('paste', {
          bubbles: true,
          cancelable: true,
          clipboardData: clipboard,
        }),
      );
    });

    await expect(page.locator('.tiptap')).toContainText('Alias and bold');
    await expect(page.locator('.tiptap')).not.toContainText('[[');
    expect(await flushAndRead(page, 'markdown paste')).toBe(
      'Paste here: [[Target note|Alias]] and **bold**\n',
    );
  });

  test('typing a wikilink turns it into a semantic node without inventing an alias', async ({
    page,
  }) => {
    await openStoredNote(page, 'typed wikilink', 'Type here: \n');
    await placeCaret(page, 'Type here: ', 'Type here: '.length);

    await page.keyboard.type('[[Target note]]');

    await expect(page.locator('.tiptap')).toContainText('Type here: Target note');
    await expect(page.locator('.tiptap')).not.toContainText('[[');
    expect(await flushAndRead(page, 'typed wikilink')).toBe('Type here: [[Target note]]\n');
  });

  test('watcher defers a pristine focused update and adopts it on blur', async ({ page }) => {
    await openStoredNote(page, 'watcher pristine', 'Original __source__.\n');

    await page.evaluate(async () => {
      const testWindow = window as unknown as ProductTestWindow;
      await testWindow.__testNotes.writeNote('watcher pristine', 'External __source__.\n');
      await testWindow.__notesShellTest.handleFileChange({
        type: 'change',
        filename: 'watcher pristine.md',
      });
    });
    await expect(page.locator('.tiptap')).toContainText('Original source.');

    await page.locator('.title-input').focus();
    await expect(page.locator('.tiptap')).toContainText('External source.');
    expect(await flushAndRead(page, 'watcher pristine')).toBe('External __source__.\n');
  });

  test('watcher never replaces a dirty local rich-text draft', async ({ page }) => {
    await openStoredNote(page, 'watcher dirty', 'Local __source__.\n');
    await placeCaret(page, 'Local', 'Local'.length);
    await page.keyboard.type(' changed');

    await page.evaluate(async () => {
      const testWindow = window as unknown as ProductTestWindow;
      await testWindow.__testNotes.writeNote('watcher dirty', 'External replacement.\n');
      await testWindow.__notesShellTest.handleFileChange({
        type: 'change',
        filename: 'watcher dirty.md',
      });
    });

    await expect(page.locator('.tiptap')).toContainText('Local changed source.');
    expect(await flushAndRead(page, 'watcher dirty')).toBe('Local changed **source**.\n');
  });
});
