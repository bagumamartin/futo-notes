import { expect, test, type Page } from '@playwright/test';

interface ProductTestWindow extends Window {
  __notesShellTest: {
    flushSave(): Promise<void>;
    getState(): { editorContent: string; originalId: string | null };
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
      setTextSelection(position: number): boolean;
    };
  };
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

async function flushAndRead(page: Page, id: string): Promise<string> {
  return page.evaluate(async (noteId) => {
    const testWindow = window as unknown as ProductTestWindow;
    await testWindow.__notesShellTest.flushSave();
    return testWindow.__testNotes.readNote(noteId);
  }, id);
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
    const source = 'Keep [[linked note]] intact.\n\nEditable paragraph.\n';
    await openStoredNote(page, 'wikilink blocked', source);
    await placeCaret(page, 'Keep', 'Keep'.length);

    await page.keyboard.type(' changed');

    await expect(page.getByRole('alert')).toContainText('cannot safely rewrite');
    expect(await flushAndRead(page, 'wikilink blocked')).toBe(source);

    await page.keyboard.press('Meta+z');
    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(await flushAndRead(page, 'wikilink blocked')).toBe(source);
  });

  test('TODO: editing text beside a wikilink in the same paragraph preserves its source', async ({
    page,
  }) => {
    test.fail(true, 'TipTap does not yet own FUTO wikilinks as semantic inline nodes');
    const source = 'Keep [[linked note]] intact.\n';
    await openStoredNote(page, 'wikilink same block gap', source);
    await placeCaret(page, 'Keep', 'Keep'.length);

    await page.keyboard.type(' changed');

    await expect(page.getByRole('alert')).toHaveCount(0);
    expect(await flushAndRead(page, 'wikilink same block gap')).toBe(
      'Keep changed [[linked note]] intact.\n',
    );
  });

  test('TODO: editing a reference-link note preserves its definitions', async ({ page }) => {
    test.fail(true, 'Reference definitions are not yet anchored independently of TipTap blocks');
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
});
