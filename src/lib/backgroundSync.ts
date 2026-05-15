import { invoke } from '@tauri-apps/api/core';

import { hasFileSystem } from './platform';

export interface BackgroundSyncStatus {
  lastRunAt: number | null;
  lastDurationMs: number | null;
  lastResult: string | null;
  lastError: string | null;
  enabled: boolean;
}

async function safeInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T | null> {
  if (!hasFileSystem) return null;
  try {
    return (await invoke<T>(`plugin:futo-bg-sync|${cmd}`, args)) ?? null;
  } catch (e) {
    console.warn(`[backgroundSync] ${cmd} failed:`, e);
    return null;
  }
}

export async function enableBackgroundSync(): Promise<void> {
  await safeInvoke<void>('enable_background_sync');
}

export async function disableBackgroundSync(): Promise<void> {
  await safeInvoke<void>('disable_background_sync');
}

export async function getBackgroundSyncStatus(): Promise<BackgroundSyncStatus | null> {
  return await safeInvoke<BackgroundSyncStatus>('get_background_sync_status');
}

/** Test-only: force-run the registered runner without waiting for the OS. */
export async function triggerBackgroundSync(): Promise<void> {
  await safeInvoke<void>('trigger_background_sync');
}
