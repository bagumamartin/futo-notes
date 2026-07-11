import { invoke } from '@tauri-apps/api/core';
import { isTauri } from '$lib/platform';

export interface EngineSearchHit {
  noteId: string;
  score: number;
  source: string;
}

export interface EngineSearchStatus {
  keyword: { ready: boolean };
}

export function isEngineAvailable(): boolean {
  return isTauri;
}

export async function engineQuery(
  query: string,
  limit?: number,
): Promise<EngineSearchHit[] | null> {
  if (!isTauri || !query.trim()) return null;
  try {
    return await invoke<EngineSearchHit[]>('search_query', { query, limit });
  } catch (e) {
    console.warn('search_query failed, falling back to MiniSearch:', e);
    return null;
  }
}

export async function engineStatus(): Promise<EngineSearchStatus | null> {
  if (!isTauri) return null;
  try {
    return await invoke<EngineSearchStatus>('search_status');
  } catch {
    return null;
  }
}

export async function engineRebuild(): Promise<void> {
  if (!isTauri) return;
  try {
    await invoke('search_rebuild');
  } catch (e) {
    console.warn('search_rebuild failed:', e);
  }
}

export async function engineNotify(
  kind: 'add' | 'change' | 'unlink' | 'rename',
  relPath: string,
  from?: string,
): Promise<void> {
  if (!isTauri) return;
  try {
    await invoke('search_notify', { kind, relPath, from });
  } catch (e) {
    console.warn('search_notify failed:', e);
  }
}
