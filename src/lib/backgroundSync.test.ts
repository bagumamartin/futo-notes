// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

describe('backgroundSync', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    vi.resetModules();
  });

  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it('skips invoke when filesystem is not available (web/dev)', async () => {
    vi.doMock('./platform', () => ({ hasFileSystem: false }));
    const { enableBackgroundSync } = await import('./backgroundSync');
    await enableBackgroundSync();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('invokes the plugin command on Tauri-capable platforms', async () => {
    vi.doMock('./platform', () => ({ hasFileSystem: true }));
    invokeMock.mockResolvedValue(undefined);
    const { enableBackgroundSync } = await import('./backgroundSync');
    await enableBackgroundSync();
    expect(invokeMock).toHaveBeenCalledWith(
      'plugin:futo-bg-sync|enable_background_sync',
      undefined,
    );
  });

  it('swallows invoke errors so they do not break sync setup', async () => {
    vi.doMock('./platform', () => ({ hasFileSystem: true }));
    invokeMock.mockRejectedValue(new Error('not installed'));
    const { enableBackgroundSync, getBackgroundSyncStatus } = await import('./backgroundSync');
    await expect(enableBackgroundSync()).resolves.toBeUndefined();
    await expect(getBackgroundSyncStatus()).resolves.toBeNull();
  });
});
