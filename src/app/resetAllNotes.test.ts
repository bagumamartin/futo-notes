import { describe, it, expect, vi } from 'vitest';

vi.mock('$lib/platform');
vi.mock('$features/notes/notes.svelte', () => ({
  deleteAllNotesFromVault: vi.fn(),
}));
vi.mock('$features/search/searchEngine', () => ({
  engineRebuild: vi.fn(),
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

import { resetAllNotes } from './resetAllNotes';
import { deleteAllNotesFromVault } from '$features/notes/notes.svelte';
import { engineRebuild } from '$features/search/searchEngine';
import { pauseSyncV2, resumeSyncV2, waitForSyncIdleV2 } from '$features/sync/autoSyncV2';
import { disconnectE2ee, stopLiveSync } from '$features/sync/syncServiceE2ee';

function callOrder(fn: unknown): number {
  const order = (fn as ReturnType<typeof vi.fn>).mock.invocationCallOrder[0];
  expect(order, 'expected mock to have been called').toBeDefined();
  return order;
}

describe('resetAllNotes durably kills the sync session', () => {
  it('drops the connection + stored password BEFORE wiping the vault', async () => {
    await resetAllNotes();

    expect(disconnectE2ee).toHaveBeenCalledTimes(1);
    expect(deleteAllNotesFromVault).toHaveBeenCalledTimes(1);
    expect(callOrder(disconnectE2ee)).toBeLessThan(callOrder(deleteAllNotesFromVault));
  });

  it('pauses and drains in-flight sync before disconnecting', async () => {
    await resetAllNotes();

    expect(callOrder(pauseSyncV2)).toBeLessThan(callOrder(stopLiveSync));
    expect(callOrder(stopLiveSync)).toBeLessThan(callOrder(waitForSyncIdleV2));
    expect(callOrder(pauseSyncV2)).toBeLessThan(callOrder(disconnectE2ee));
    expect(callOrder(waitForSyncIdleV2)).toBeLessThan(callOrder(disconnectE2ee));
  });

  it('rebuilds search only after the vault wipe completes', async () => {
    await resetAllNotes();

    expect(engineRebuild).toHaveBeenCalledOnce();
    expect(callOrder(deleteAllNotesFromVault)).toBeLessThan(callOrder(engineRebuild));
  });

  it('never re-arms sync while the session is still connected (resume only after disconnect)', async () => {
    await resetAllNotes();

    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
    expect(callOrder(resumeSyncV2)).toBeGreaterThan(callOrder(disconnectE2ee));
  });

  it('a failed wipe still propagates AND un-pauses sync (reset failure must not leave sync dead)', async () => {
    vi.mocked(deleteAllNotesFromVault).mockRejectedValueOnce(new Error('disk full'));

    await expect(resetAllNotes()).rejects.toThrow('disk full');
    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
  });

  it('a failed disconnect aborts the reset without touching the vault', async () => {
    vi.mocked(disconnectE2ee).mockRejectedValueOnce(new Error('state write failed'));

    await expect(resetAllNotes()).rejects.toThrow('state write failed');
    expect(deleteAllNotesFromVault).not.toHaveBeenCalled();
    expect(resumeSyncV2).toHaveBeenCalledTimes(1);
  });
});
