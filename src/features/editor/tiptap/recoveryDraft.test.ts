// @vitest-environment jsdom

import { describe, expect, it } from 'vitest';
import {
  clearRecoveryDraft,
  loadRecoveryDraft,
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

    saveRecoveryDraft(localStorage, draft);

    expect(loadRecoveryDraft(localStorage, 'note-a', source)).toEqual(draft);
    expect(loadRecoveryDraft(localStorage, 'note-b', source)).toBeNull();
    expect(loadRecoveryDraft(localStorage, 'note-a', `${source}\n`)).toBeNull();
    clearRecoveryDraft(localStorage, 'note-a', source);
    expect(loadRecoveryDraft(localStorage, 'note-a', source)).toBeNull();
  });
});
