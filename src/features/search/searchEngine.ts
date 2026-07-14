// Thin TS shim over the Rust `futo-notes-search` engine (Tantivy BM25) exposed
// by the Tauri `search_*` commands. Shipped apps use this as their sole
// full-text search implementation.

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

/**
 * Run a BM25 query against the Rust engine. Returns `null` rather than throwing
 * when the engine is unavailable so callers can use metadata-only warm-up.
 */
export async function engineQuery(
  query: string,
  limit?: number,
): Promise<EngineSearchHit[] | null> {
  if (!isTauri || !query.trim()) return null;
  try {
    return await invoke<EngineSearchHit[]>('search_query', { query, limit });
  } catch (e) {
    console.warn('search_query failed:', e);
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
