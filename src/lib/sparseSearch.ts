// SPLADE sparse-retrieval IPC wrapper.
//
// Speaks to the Rust commands in `apps/tauri/src-tauri/src/core.rs::splade_search`:
//   - sparse_search(query, k)
//   - sparse_index_status()
//   - migrate_sparse_index()
//
// Search at query time runs the WordPiece tokenizer only — no model forward
// pass. The doc encoder runs once per note save (debounced) and during the
// first-launch migration. See plan in .claude/plans/bubbly-weaving-hinton.md.

import { platformName } from './platform';

export interface SparseHit {
  noteId: string;
  score: number;
}

export type FallbackReason =
  | 'uninitialized'
  | 'model_file_missing'
  | 'encoder_load_failed'
  | 'migrating'
  | 'fallback_other';

export interface SparseStatus {
  ready: boolean;
  fallbackReason: FallbackReason | null;
  indexedCount: number;
  totalCount: number;
}

export interface SparseMigrateProgress {
  encoded: number;
  total: number;
}

async function tauriInvoke<T>(command: string, payload?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(command, payload);
}

export function isSparseSearchAvailable(): boolean {
  return platformName === 'tauri';
}

/** Top-K sparse search. Returns an empty array on platforms without Tauri.
 *
 * The Rust side keys notes by their relative path **with** the `.md` suffix
 * (matches the sync-apply convention; see `core::splade_search`). The rest
 * of the TS layer (`notesCache.id`, MiniSearch) uses the **stripped** form.
 * We strip here so callers receive ids in the form they expect.
 */
export async function searchSparse(query: string, k = 10): Promise<SparseHit[]> {
  if (!isSparseSearchAvailable()) return [];
  try {
    const hits = await tauriInvoke<SparseHit[]>('sparse_search', { query, k });
    for (const h of hits) {
      if (h.noteId.endsWith('.md')) h.noteId = h.noteId.slice(0, -3);
    }
    return hits;
  } catch (e) {
    console.warn('[sparseSearch] sparse_search failed:', e);
    return [];
  }
}

/** Current status of the sparse subsystem (encoder + index). */
export async function getSparseStatus(): Promise<SparseStatus> {
  if (!isSparseSearchAvailable()) {
    return {
      ready: false,
      fallbackReason: 'uninitialized',
      indexedCount: 0,
      totalCount: 0,
    };
  }
  try {
    return await tauriInvoke<SparseStatus>('sparse_index_status');
  } catch (e) {
    console.warn('[sparseSearch] sparse_index_status failed:', e);
    return {
      ready: false,
      fallbackReason: 'fallback_other',
      indexedCount: 0,
      totalCount: 0,
    };
  }
}

/** Run the first-launch migration. Emits `splade:migrate-progress` events. */
export async function migrateSparseIndex(): Promise<SparseStatus> {
  if (!isSparseSearchAvailable()) {
    return getSparseStatus();
  }
  return tauriInvoke<SparseStatus>('migrate_sparse_index');
}

/**
 * Subscribe to migration progress events. Returns an unlisten function.
 *
 * The Rust side emits `splade:migrate-progress` with `{ encoded, total }` after
 * each note encodes. Mirror of `onFileChange` in `src/lib/platform/tauri.ts`.
 */
export function onSpladeMigrateProgress(
  callback: (progress: SparseMigrateProgress) => void,
): () => void {
  if (!isSparseSearchAvailable()) return () => {};

  let unlisten: (() => void) | null = null;
  let disposed = false;

  void (async () => {
    const { listen } = await import('@tauri-apps/api/event');
    const fn = await listen<SparseMigrateProgress>('splade:migrate-progress', (event) => {
      callback(event.payload);
    });
    if (disposed) {
      fn();
      return;
    }
    unlisten = fn;
  })();

  return () => {
    if (disposed) return;
    disposed = true;
    unlisten?.();
  };
}
