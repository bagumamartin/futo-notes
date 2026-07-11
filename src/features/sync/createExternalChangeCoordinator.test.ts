// @vitest-environment jsdom

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { createWriteSuppressor } from './writeSuppression';

const noteMocks = vi.hoisted(() => ({
  handleExternalFileChange: vi.fn(async () => {}),
  readNote: vi.fn(async () => ''),
  refreshNotesFromStorage: vi.fn(async () => {}),
}));

vi.mock('$features/notes/notes.svelte', () => noteMocks);
vi.mock('$lib/platform', () => ({ hasFileSystem: true }));

import { createExternalChangeCoordinator } from './createExternalChangeCoordinator';

describe('createExternalChangeCoordinator', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('reconciles an active note after its direct read fails', async () => {
    noteMocks.readNote.mockRejectedValueOnce(new Error('transient read failure'));
    noteMocks.handleExternalFileChange.mockResolvedValueOnce(undefined);
    const notifySaved = vi.fn();
    const coordinator = createExternalChangeCoordinator({
      applyExternalContent: vi.fn(),
      cancelAndClear: vi.fn(),
      getEditorContent: () => 'local content',
      getOriginalId: () => 'active',
      hasOpenDraftChanges: () => false,
      isEditorFocused: () => false,
      isSavePending: () => false,
      notifySaved,
      showToast: vi.fn(),
      writeSuppressor: createWriteSuppressor(),
    });

    await coordinator.handleFileChange({ type: 'change', filename: 'active.md' });

    expect(noteMocks.readNote).toHaveBeenCalledWith('active');
    expect(noteMocks.handleExternalFileChange).toHaveBeenCalledWith('active.md');
    expect(notifySaved).toHaveBeenCalledOnce();
    coordinator.stop();
  });
});
