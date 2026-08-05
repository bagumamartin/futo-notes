import { expect, test, type Page } from '@playwright/test';

interface EmbeddedEditorApi {
  setNoteId(noteId: string): void;
  setContent(markdown: string): void;
  getContent(): string;
  focus(): void;
  blur(): void;
  exec(commandId: string): void;
  insertImage(filename: string): void;
  setNativeToolbar(enabled: boolean): void;
}

interface EmbeddedTiptapWindow extends Window {
  FutoEditor: EmbeddedEditorApi;
  __tiptapGetEditor(): {
    state: {
      doc: {
        content: { size: number };
        descendants(
          callback: (node: { isText: boolean; text?: string }, position: number) => boolean,
        ): void;
      };
    };
    commands: {
      focus(): boolean;
      insertContent(content: string): boolean;
      setTextSelection(position: number | { from: number; to: number }): boolean;
    };
  };
  __tiptapWaitForRecovery(): Promise<{ ok: boolean }>;
  futoBridge?: { postMessage(json: string): void };
  __nativeMessages?: Array<Record<string, unknown>>;
}

async function openEmbeddedTiptap(page: Page): Promise<void> {
  await page.goto('/editor.html');
  await page.waitForFunction(
    () =>
      Boolean((window as unknown as EmbeddedTiptapWindow).FutoEditor) &&
      Boolean((window as unknown as EmbeddedTiptapWindow).__tiptapGetEditor),
  );
  await expect(page.getByTestId('tiptap-editor')).toBeVisible();
}

async function placeCaret(page: Page, text: string, offset: number): Promise<void> {
  await page.evaluate(
    ({ text, offset }) => {
      const editor = (window as unknown as EmbeddedTiptapWindow).__tiptapGetEditor();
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

test.describe('TipTap native editor bridge', () => {
  test.skip(
    process.env.VITE_TIPTAP_EDITOR !== 'true',
    'The native TipTap bundle is opt-in during the staged rollout',
  );

  test('native text input advertises iOS smart punctuation traits', async ({ page }) => {
    await openEmbeddedTiptap(page);

    const attributes = await page.getByTestId('tiptap-editor').evaluate((element) => ({
      autocorrect: element.getAttribute('autocorrect'),
      autocapitalize: element.getAttribute('autocapitalize'),
      enterkeyhint: element.getAttribute('enterkeyhint'),
    }));

    expect(attributes).toEqual({
      autocorrect: 'on',
      autocapitalize: 'sentences',
      enterkeyhint: 'return',
    });
  });

  test('native cursor context reports active inline formatting', async ({ page }) => {
    await page.addInitScript(() => {
      const testWindow = window as unknown as EmbeddedTiptapWindow;
      testWindow.__nativeMessages = [];
      testWindow.futoBridge = {
        postMessage(json: string) {
          testWindow.__nativeMessages?.push(JSON.parse(json) as Record<string, unknown>);
        },
      };
    });
    await openEmbeddedTiptap(page);
    await page.evaluate(() => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setNoteId('mobile active marks');
      api.setContent('**Bold** *italic* ~~strike~~ plain\n');
      api.setNativeToolbar(true);
    });

    await placeCaret(page, 'Bold', 2);

    await expect
      .poll(() =>
        page.evaluate(() => {
          const messages = (window as unknown as EmbeddedTiptapWindow).__nativeMessages ?? [];
          return messages.findLast((message) => message.type === 'cursorContext') ?? null;
        }),
      )
      .toMatchObject({
        type: 'cursorContext',
        activeFormats: {
          bold: true,
          italic: false,
          strikethrough: false,
        },
      });
  });

  test('native toolbar commands stay semantic and never reveal Markdown syntax', async ({
    page,
  }) => {
    await openEmbeddedTiptap(page);
    await page.evaluate(() => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setNoteId('mobile toolbar');
      api.setContent('Plain tail\n');
      api.setNativeToolbar(true);
    });
    await placeCaret(page, 'Plain tail', 6);

    await page.evaluate(() => {
      const testWindow = window as unknown as EmbeddedTiptapWindow;
      testWindow.FutoEditor.exec('bold');
      testWindow.__tiptapGetEditor().commands.insertContent('x');
    });

    await expect(page.locator('.tiptap-toolbar')).toBeHidden();
    await expect(page.locator('.tiptap')).toContainText('Plain xtail');
    await expect(page.locator('.tiptap')).not.toContainText('**');
    expect(
      await page.evaluate(() =>
        (window as unknown as EmbeddedTiptapWindow).FutoEditor.getContent(),
      ),
    ).toBe('Plain **x**tail\n');
  });

  test('block toolbar commands, image insertion, and keyboard dismissal use the bridge', async ({
    page,
  }) => {
    await openEmbeddedTiptap(page);
    await page.evaluate(() => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setNoteId('mobile blocks');
      api.setContent('First line\n');
      api.focus();
      api.exec('heading');
    });
    expect(
      await page.evaluate(() =>
        (window as unknown as EmbeddedTiptapWindow).FutoEditor.getContent(),
      ),
    ).toBe('# First line\n');

    await page.evaluate(() => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setContent('First line\n');
      api.exec('bullet-list');
      api.insertImage('photo.png');
    });

    const markdown = await page.evaluate(() =>
      (window as unknown as EmbeddedTiptapWindow).FutoEditor.getContent(),
    );
    expect(markdown).toMatch(/^-[\s\S]*First line/);
    expect(markdown).toContain('![](photo.png)');
    await expect(page.locator('.tiptap img[data-markdown-src="photo.png"]')).toHaveCount(1);

    await page.evaluate(() => {
      (window as unknown as EmbeddedTiptapWindow).FutoEditor.blur();
    });
    await expect
      .poll(() => page.evaluate(() => document.activeElement?.getAttribute('contenteditable')))
      .not.toBe('true');
  });

  test('note-scoped unsafe recovery follows an explicit native rename and reload', async ({
    page,
  }) => {
    const source = 'Keep <u>underlined</u> intact.\n';
    await openEmbeddedTiptap(page);
    await page.evaluate((markdown) => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setNoteId('mobile recovery');
      api.setContent(markdown);
    }, source);
    await placeCaret(page, 'Keep', 'Keep'.length);
    await page.evaluate(() => {
      (window as unknown as EmbeddedTiptapWindow)
        .__tiptapGetEditor()
        .commands.insertContent(' changed');
    });
    await page.evaluate(() =>
      (window as unknown as EmbeddedTiptapWindow).__tiptapWaitForRecovery(),
    );
    await page.evaluate(() => {
      (window as unknown as EmbeddedTiptapWindow).FutoEditor.moveRecoveryDraft(
        'mobile recovery',
        'mobile recovery renamed',
      );
    });
    await page.evaluate(() =>
      (window as unknown as EmbeddedTiptapWindow).__tiptapWaitForRecovery(),
    );

    await page.reload();
    await page.waitForFunction(
      () =>
        Boolean((window as unknown as EmbeddedTiptapWindow).FutoEditor) &&
        Boolean((window as unknown as EmbeddedTiptapWindow).__tiptapGetEditor),
    );
    await page.evaluate((markdown) => {
      const api = (window as unknown as EmbeddedTiptapWindow).FutoEditor;
      api.setNoteId('mobile recovery renamed');
      api.setContent(markdown);
    }, source);

    await expect(page.getByRole('alert')).toContainText('Recovered an unsaved rich-text draft');
    await expect(page.locator('.tiptap')).toContainText('Keep changed');
    expect(
      await page.evaluate(() =>
        (window as unknown as EmbeddedTiptapWindow).FutoEditor.getContent(),
      ),
    ).toBe(source);
  });

  test('pasted image bytes go through the native host bridge', async ({ page }) => {
    await openEmbeddedTiptap(page);
    await page.evaluate(() => {
      const testWindow = window as unknown as EmbeddedTiptapWindow;
      testWindow.__nativeMessages = [];
      testWindow.futoBridge = {
        postMessage(json: string) {
          testWindow.__nativeMessages?.push(JSON.parse(json) as Record<string, unknown>);
        },
      };
      testWindow.FutoEditor.setNoteId('mobile image paste');
      testWindow.FutoEditor.setContent('Paste here\n');

      const clipboard = new DataTransfer();
      clipboard.items.add(
        new File([new Uint8Array([137, 80, 78, 71])], 'clip.png', {
          type: 'image/png',
        }),
      );
      document.querySelector('.tiptap')?.dispatchEvent(
        new ClipboardEvent('paste', {
          bubbles: true,
          cancelable: true,
          clipboardData: clipboard,
        }),
      );
    });

    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as EmbeddedTiptapWindow).__nativeMessages?.at(-1)?.type,
        ),
      )
      .toBe('saveImageData');
    expect(
      await page.evaluate(() =>
        (window as unknown as EmbeddedTiptapWindow).__nativeMessages?.at(-1),
      ),
    ).toMatchObject({ type: 'saveImageData', ext: 'png' });
  });
});
