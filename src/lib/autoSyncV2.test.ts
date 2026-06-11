// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
  syncE2eeAuto: vi.fn(),
  isE2eeConfigured: vi.fn(),
  ensureLiveSync: vi.fn(),
  stopLiveSync: vi.fn(),
  notifyNoteChanged: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
  liveListener: null as null | ((event: { payload: { live: boolean; status: string } }) => void),
}));

vi.mock('./platform', () => ({
  hasFileSystem: true,
  isTauri: true,
}));

vi.mock('./syncServiceE2ee', () => ({
  syncE2eeAuto: mocks.syncE2eeAuto,
  isE2eeConfigured: mocks.isE2eeConfigured,
  ensureLiveSync: mocks.ensureLiveSync,
  stopLiveSync: mocks.stopLiveSync,
  notifyNoteChanged: mocks.notifyNoteChanged,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: mocks.listen,
}));

import { startAutoSyncV2, stopAutoSyncV2, type AutoSyncCallbacks } from './autoSyncV2';

function summary() {
  return {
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
}

function callbacks(): AutoSyncCallbacks {
  return {
    onSyncComplete: vi.fn(),
    onSyncError: vi.fn(),
    flushPendingSave: vi.fn(async () => {}),
  };
}

describe('autoSyncV2 polling cadence', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    if (!('navigator' in globalThis)) {
      vi.stubGlobal('navigator', { onLine: true });
    } else {
      Object.defineProperty(navigator, 'onLine', { value: true, configurable: true });
    }
    mocks.syncE2eeAuto.mockResolvedValue(summary());
    mocks.isE2eeConfigured.mockReturnValue(true);
    mocks.ensureLiveSync.mockResolvedValue(undefined);
    mocks.stopLiveSync.mockResolvedValue(undefined);
    mocks.notifyNoteChanged.mockResolvedValue(undefined);
    mocks.unlisten = vi.fn();
    mocks.liveListener = null;
    mocks.listen.mockImplementation(async (event: string, cb: typeof mocks.liveListener) => {
      if (event === 'sync:live-state') mocks.liveListener = cb;
      return mocks.unlisten;
    });
  });

  afterEach(() => {
    stopAutoSyncV2();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  it('keeps the 15s poll cadence while live sync is disconnected', async () => {
    startAutoSyncV2(callbacks());
    await vi.advanceTimersByTimeAsync(8_000);
    mocks.syncE2eeAuto.mockClear();

    await vi.advanceTimersByTimeAsync(45_000);

    expect(mocks.syncE2eeAuto).toHaveBeenCalledTimes(3);
  });

  it('backs off polling while live sync is connected', async () => {
    startAutoSyncV2(callbacks());
    await vi.advanceTimersByTimeAsync(8_000);
    mocks.syncE2eeAuto.mockClear();

    expect(mocks.liveListener).toBeTruthy();
    mocks.liveListener?.({ payload: { live: true, status: 'connected' } });

    await vi.advanceTimersByTimeAsync(5 * 60_000);

    expect(mocks.syncE2eeAuto).toHaveBeenCalledTimes(2);
  });

  it('still polls while live state flaps faster than the poll interval', async () => {
    startAutoSyncV2(callbacks());
    await vi.advanceTimersByTimeAsync(8_000);
    mocks.syncE2eeAuto.mockClear();
    expect(mocks.liveListener).toBeTruthy();

    // Flap connected/reconnecting every 5s for >2x POLL_INTERVAL_MS. Before
    // the elapsed-time carry-over, every transition reset the countdown and
    // the catch-all poll never fired.
    let live = false;
    const flap = async (iterations: number) => {
      for (let i = 0; i < iterations; i++) {
        live = !live;
        mocks.liveListener?.({
          payload: { live, status: live ? 'connected' : 'reconnecting' },
        });
        await vi.advanceTimersByTimeAsync(5_000);
      }
    };

    await flap(3); // 15s of flapping — one full poll interval
    expect(mocks.syncE2eeAuto.mock.calls.length).toBeGreaterThanOrEqual(1);

    await flap(4); // 35s total — well past 2x the interval
    expect(mocks.syncE2eeAuto.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it('restores the 15s cadence after live sync disconnects', async () => {
    startAutoSyncV2(callbacks());
    await vi.advanceTimersByTimeAsync(8_000);

    mocks.liveListener?.({ payload: { live: true, status: 'connected' } });
    await vi.advanceTimersByTimeAsync(120_000); // one backed-off poll
    mocks.syncE2eeAuto.mockClear();

    mocks.liveListener?.({ payload: { live: false, status: 'reconnecting' } });

    // 8s of the backed-off window had already elapsed, so the first
    // post-disconnect poll fires after the REMAINING 7s — not a fresh 15s.
    await vi.advanceTimersByTimeAsync(7_000);
    expect(mocks.syncE2eeAuto).toHaveBeenCalledTimes(1);

    // ...and the steady 15s cadence resumes from there.
    await vi.advanceTimersByTimeAsync(30_000);
    expect(mocks.syncE2eeAuto).toHaveBeenCalledTimes(3);
  });
});
