import { describe, it, expect, vi } from 'vitest';

vi.mock('$lib/platform');
vi.mock('./noteFiles', () => ({
  writeNote: vi.fn(),
  deleteNoteFile: vi.fn(),
  deleteAllContent: vi.fn(),
  createNoteFile: vi.fn(),
  moveNoteFile: vi.fn(),
  readNote: vi.fn(),
}));
vi.mock('$features/sync/autoSyncV2', () => ({
  pauseSyncV2: vi.fn(),
  resumeSyncV2: vi.fn(),
  waitForSyncIdleV2: vi.fn(),
}));
vi.mock('$features/sync/syncServiceE2ee', () => ({
  stopLiveSync: vi.fn(),
  disconnectE2ee: vi.fn(),
}));

import { deleteAllNotes } from './notes.svelte';
import { deleteAllContent } from './noteFiles';
import { pauseSyncV2, resumeSyncV2, waitForSyncIdleV2 } from '$features/sync/autoSyncV2';
import { disconnectE2ee } from '$features/sync/syncServiceE2ee';

function callOrder(fn: unknown): number {
  const order = (fn as ReturnType<typeof vi.fn>).mock.invocationCallOrder[0];
  expect(order, 'expected mock to have been called').toBeDefined();
  return order;
}

describe('deleteAllNotes (Full reset) durably kills the sync session', () => {
  it('drops the connection + stored password BEFORE wiping the vault', async () => {
    await deleteAllNotes();

    expect(disconnectE2ee).toHaveBeenCalledTimes(1);
    expect(deleteAllContent).toHaveBeenCalledTimes(1);
    expect(callOrder(disconnectE2ee)).toBeLessThan(callOrder(deleteAllContent));
  });

  it('pauses and drains in-flight sync before disconnecting', async () => {
    await deleteAllNotes();

    expect(callOrder(pauseSyncV2)).toBeLessThan(callOrder(disconnectE2ee));
    expect(callOrder(waitForSyncIdleV2)).toBeLessThan(callOrder(disconnectE2ee));
  });

  it('never re-arms sync while the session is still connected (resume only after disconnect)', async () => {
    await deleteAllNotes();

    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
    expect(callOrder(resumeSyncV2)).toBeGreaterThan(callOrder(disconnectE2ee));
  });

  it('a failed wipe still propagates AND un-pauses sync (reset failure must not leave sync dead)', async () => {
    vi.mocked(deleteAllContent).mockRejectedValueOnce(new Error('disk full'));

    await expect(deleteAllNotes()).rejects.toThrow('disk full');
    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
  });

  it('a failed disconnect aborts the reset without touching the vault', async () => {
    vi.mocked(disconnectE2ee).mockRejectedValueOnce(new Error('state write failed'));

    await expect(deleteAllNotes()).rejects.toThrow('state write failed');
    expect(deleteAllContent).not.toHaveBeenCalled();
    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
  });
});
