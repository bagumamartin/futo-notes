// @vitest-environment jsdom

import { describe, expect, it } from 'vitest';
import {
  clearRecoveryDraft,
  clearRecoveryDraftDurably,
  loadRecoveryDraft,
  loadRecoveryDraftDurably,
  moveRecoveryDraft,
  moveRecoveryDraftDurably,
  saveRecoveryDraftDurably,
  saveRecoveryDraft,
  type TiptapRecoveryDraft,
} from './recoveryDraft';

describe('TipTap recovery drafts', () => {
  it('restores an unsafe semantic draft only for its exact Markdown baseline', () => {
    const source = 'Keep <u>source</u>.\n';
    const draft: TiptapRecoveryDraft = {
      noteId: 'note-a',
      source,
      document: {
        type: 'doc',
        content: [{ type: 'paragraph', content: [{ type: 'text', text: 'changed source' }] }],
      },
      plainText: 'changed source',
      updatedAt: 123,
    };

    expect(saveRecoveryDraft(localStorage, draft)).toEqual({ ok: true });

    expect(loadRecoveryDraft(localStorage, 'note-a', source)).toEqual(draft);
    expect(loadRecoveryDraft(localStorage, 'note-b', source)).toBeNull();
    expect(loadRecoveryDraft(localStorage, 'note-a', `${source}\n`)).toBeNull();
    clearRecoveryDraft(localStorage, 'note-a', source);
    expect(loadRecoveryDraft(localStorage, 'note-a', source)).toBeNull();
  });

  it('reports quota failure without throwing out of the editor update', () => {
    const quotaError = new DOMException('The quota has been exceeded', 'QuotaExceededError');
    const storage = {
      setItem() {
        throw quotaError;
      },
    };

    expect(
      saveRecoveryDraft(storage, {
        noteId: 'note-a',
        source: 'Keep <u>source</u>.\n',
        document: { type: 'doc', content: [] },
        plainText: 'changed source',
        updatedAt: 123,
      }),
    ).toEqual({ ok: false, error: quotaError });
  });

  it('moves an unsafe draft to the renamed note identity', () => {
    const source = 'Keep <u>source</u>.\n';
    const draft: TiptapRecoveryDraft = {
      noteId: 'before',
      source,
      document: {
        type: 'doc',
        content: [{ type: 'paragraph', content: [{ type: 'text', text: 'changed source' }] }],
      },
      plainText: 'changed source',
      updatedAt: 123,
    };
    expect(saveRecoveryDraft(localStorage, draft)).toEqual({ ok: true });

    expect(moveRecoveryDraft(localStorage, 'before', 'after', source)).toEqual({ ok: true });

    expect(loadRecoveryDraft(localStorage, 'before', source)).toBeNull();
    expect(loadRecoveryDraft(localStorage, 'after', source)).toEqual({
      ...draft,
      noteId: 'after',
    });
  });

  it('restores from durable app data after WebView storage disappears', async () => {
    const files = new Map<string, string>();
    const appData = {
      async readAppData(path: string) {
        return files.get(path) ?? null;
      },
      async writeAppData(path: string, content: string) {
        files.set(path, content);
      },
      async deleteAppData(path: string) {
        files.delete(path);
      },
    };
    const source = 'Keep <u>source</u>.\n';
    const draft: TiptapRecoveryDraft = {
      noteId: 'process-kill',
      source,
      document: {
        type: 'doc',
        content: [{ type: 'paragraph', content: [{ type: 'text', text: 'changed source' }] }],
      },
      plainText: 'changed source',
      updatedAt: 123,
    };

    expect(await saveRecoveryDraftDurably(localStorage, undefined, draft, appData)).toEqual({
      ok: true,
      location: 'appData',
    });
    localStorage.clear();

    expect(
      await loadRecoveryDraftDurably(localStorage, undefined, draft.noteId, source, appData),
    ).toEqual(draft);

    expect(
      await moveRecoveryDraftDurably(
        localStorage,
        undefined,
        draft.noteId,
        'renamed-after-kill',
        source,
        appData,
      ),
    ).toEqual({ ok: true });
    expect(
      await loadRecoveryDraftDurably(
        localStorage,
        undefined,
        'renamed-after-kill',
        source,
        appData,
      ),
    ).toEqual({ ...draft, noteId: 'renamed-after-kill' });
    await clearRecoveryDraftDurably(localStorage, undefined, 'renamed-after-kill', source, appData);
    expect(files.size).toBe(0);
  });
});
