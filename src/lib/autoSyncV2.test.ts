// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('./platform', () => ({ hasFileSystem: true }));

const e2eeMocks = vi.hoisted(() => ({
  isE2eeConfigured: vi.fn(() => true),
  syncE2eeAuto: vi.fn(),
}));

vi.mock('./syncServiceE2ee', () => ({
  isE2eeConfigured: e2eeMocks.isE2eeConfigured,
  syncE2eeAuto: e2eeMocks.syncE2eeAuto,
  SyncSummary: {},
}));

const emptySummary = {
  uploaded: 0,
  downloaded: 0,
  deleted: 0,
  conflicts: 0,
  updatedIds: [],
  deletedIds: [],
  renamed: [],
  peerUpdatedIds: [],
  peerDeletedIds: [],
};

async function loadModule() {
  vi.resetModules();
  return await import('./autoSyncV2');
}

function makeCallbacks() {
  return {
    onSyncComplete: vi.fn(),
    onSyncError: vi.fn(),
    flushPendingSave: vi.fn().mockResolvedValue(undefined),
  };
}

describe('autoSyncV2 initial sync', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    e2eeMocks.isE2eeConfigured.mockReturnValue(true);
    e2eeMocks.syncE2eeAuto.mockReset();
  });

  afterEach(async () => {
    const mod = await import('./autoSyncV2');
    mod.stopAutoSyncV2();
    vi.useRealTimers();
  });

  it('fires the initial sync on the next tick, not after an 8s wait', async () => {
    e2eeMocks.syncE2eeAuto.mockResolvedValue(emptySummary);
    const { startAutoSyncV2 } = await loadModule();
    const cbs = makeCallbacks();

    startAutoSyncV2(cbs);
    expect(e2eeMocks.syncE2eeAuto).not.toHaveBeenCalled();

    // One tick is enough — no 8-second wait.
    await vi.advanceTimersByTimeAsync(0);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(1);
  });

  it('retries with an exponential backoff when the initial sync fails', async () => {
    e2eeMocks.syncE2eeAuto.mockRejectedValue(new Error('network down'));
    const { startAutoSyncV2 } = await loadModule();
    const cbs = makeCallbacks();

    startAutoSyncV2(cbs);

    // First attempt
    await vi.advanceTimersByTimeAsync(0);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(1);

    // First retry at +1s
    await vi.advanceTimersByTimeAsync(1_000);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(2);

    // Second retry at +2s
    await vi.advanceTimersByTimeAsync(2_000);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(3);

    // Third retry at +4s
    await vi.advanceTimersByTimeAsync(4_000);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(4);
  });

  it('stops retrying once a sync succeeds', async () => {
    e2eeMocks.syncE2eeAuto
      .mockRejectedValueOnce(new Error('network down'))
      .mockResolvedValue(emptySummary);
    const { startAutoSyncV2 } = await loadModule();
    const cbs = makeCallbacks();

    startAutoSyncV2(cbs);

    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(2);
    expect(cbs.onSyncComplete).toHaveBeenCalledTimes(1);

    // No further retry should fire.
    await vi.advanceTimersByTimeAsync(10_000);
    expect(e2eeMocks.syncE2eeAuto).toHaveBeenCalledTimes(2);
  });
});
