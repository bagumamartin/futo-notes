import type { NotePreview, SearchResultItem } from '../types';
import {
  writeNote,
  deleteNoteFile,
  deleteAllContent,
  renameNote as renameNoteFile,
  moveNoteFile,
  getUniqueNoteId,
  readNote as readNoteFile,
} from './fileSystem';
import { ensureNotesFolder, getFS, getPlatformFS } from './platform';
import { idLeaf } from './platform/pathSafety';
import { pauseSyncV2, resumeSyncV2, waitForSyncIdleV2 } from './autoSyncV2';
import { extractTags } from '@futo-notes/shared';
import { scanNotePreviewsWithBodies, makePreview } from './notesIndex';
import {
  searchQuery,
  extractSnippetFromBody,
  startSearchStatusListener,
  searchSubsystem,
  isSearchAvailable,
} from './search.svelte';
import { runPool } from './util/pool';
import { rewriteWikilinks } from './wikilinks';
import { refreshEmptyFolders } from './folders.svelte';
import { writeSuppressor } from './writeSuppression';

// Matches notesIndex.ts READ_POOL_CONCURRENCY.
const RECONCILE_CONCURRENCY = 8;

// Reactive in-memory cache of notes metadata. Mutations propagate through
// `$derived(sortedNotes)` and every `$effect` that reads `getAllNotes()`.
let notesCache = $state<NotePreview[]>([]);
let initialized = false;
// Resolves once `initNotes()` has populated `notesCache`. Consumers that
// need an accurate snapshot (e.g. tab-restore predicate) await this so
// they don't run against an empty-but-not-yet-loaded cache.
let notesReadyResolve: (() => void) | null = null;
const notesReadyPromise: Promise<void> = new Promise((resolve) => {
  notesReadyResolve = resolve;
});

/** Resolves once `initNotes()` finishes populating notesCache from disk.
 *  Always-defined so callers can `await` regardless of init state. */
export function whenNotesReady(): Promise<void> {
  return notesReadyPromise;
}

// Re-export the search subsystem so existing call sites
// (`import { searchSubsystem } from './notes.svelte'`) keep working.
export { searchSubsystem };

const sortedNotes = $derived.by(() =>
  [...notesCache].sort(
    (a, b) => b.modificationTime - a.modificationTime || a.id.localeCompare(b.id),
  ),
);

/** Test-only: inject a note into the cache without filesystem access. */
export function _injectTestNote(id: string, title: string): void {
  notesCache.push({ id, title, preview: '', modificationTime: Date.now(), tags: [] });
}

/** A note's display title is the leaf component of its path-ID — the
 *  filename without `.md` and without parent folders. */
export function noteTitleFromId(id: string): string {
  return idLeaf(id);
}

export async function initNotes(onStep?: (label: string) => void): Promise<void> {
  if (initialized) return;

  onStep?.('initNotes: getPlatformFS');
  await getPlatformFS(); // Initialize platform FS before any file operations
  onStep?.('initNotes: ensureNotesFolder');
  await ensureNotesFolder();

  onStep?.('initNotes: scanNotePreviewsWithBodies');
  // freshBodies is unused now (Rust owns the index) but the preview cache
  // it produces is still used to populate notesCache.
  const { previews } = await scanNotePreviewsWithBodies(getFS());
  notesCache = previews;

  // Hydrate the empty-folder set from disk so user-created folders that
  // contain no notes still show up after reload. Background — never
  // block the UI on this.
  void refreshEmptyFolders(previews).catch((err) => {
    console.warn('Empty-folder refresh failed:', err);
  });

  // Subscribe to search:status events from the Rust indexer. Search is
  // available almost immediately (BM25 reconcile happens on a Rust
  // background task triggered by setup). The SPLADE half streams progress
  // through the same channel.
  startSearchStatusListener();

  onStep?.('initNotes: done');
  initialized = true;
  // Wake any consumers that await whenNotesReady() — typically the tab
  // restore in NotesShell, which must NOT build its valid-noteIds set
  // against an empty pre-scan cache.
  notesReadyResolve?.();
  notesReadyResolve = null;
}

/** Test/diagnostic helper retained for callers that used to await search
 *  index bootstrap. The Rust indexer owns the index now, so this resolves
 *  immediately — search degrades gracefully if the index isn't ready yet. */
export function whenSearchIndexReady(): Promise<void> {
  return Promise.resolve();
}

export async function refreshNotesFromStorage(): Promise<void> {
  const { previews } = await scanNotePreviewsWithBodies(getFS());
  notesCache = previews;
  // Reconcile the empty-folder set against disk after any bulk refresh
  // (sync apply, watcher rebuild, folder operation). Background — the
  // sidebar doesn't gate on this.
  void refreshEmptyFolders(previews).catch((err) => {
    console.warn('Empty-folder refresh failed:', err);
  });
}

export async function refreshNotesAfterSync(_updatedIds: string[], _deletedIds: string[]): Promise<void> {
  await refreshNotesFromStorage();
}

export function getAllNotes(): NotePreview[] {
  return sortedNotes;
}

export function getNoteById(id: string): NotePreview | undefined {
  return notesCache.find(n => n.id === id);
}

export async function createNote(id: string, content: string, overrideMtime?: number): Promise<{ id: string; mtime: number }> {
  id = await getUniqueNoteId(id);
  const mtime = await writeNote(id, content, overrideMtime);

  notesCache.push({
    id,
    title: noteTitleFromId(id),
    preview: makePreview(content),
    modificationTime: mtime,
    tags: extractTags(content),
  });
  // Indexing happens Rust-side via the watcher + the fs_write_note_atomic
  // hook. Nothing to do here.

  return { id, mtime };
}

export async function updateNote(
  id: string,
  _title: string,
  content: string,
  originalId?: string,
  overrideMtime?: number,
): Promise<{ id: string; mtime: number }> {
  const finalId = await getUniqueNoteId(id, originalId);
  let mtime: number;

  if (originalId && originalId !== finalId) {
    mtime = await renameNoteFile(originalId, finalId, content, overrideMtime);
    await rewriteWikilinksForRename(originalId, finalId);
  } else {
    mtime = await writeNote(finalId, content, overrideMtime);
  }

  const preview: NotePreview = {
    id: finalId,
    title: noteTitleFromId(finalId),
    preview: makePreview(content),
    modificationTime: mtime,
    tags: extractTags(content),
  };
  // Prefer the originalId match; if moveNote already optimistically
  // re-keyed the entry to finalId, find it there instead of pushing a
  // duplicate.
  let idx = notesCache.findIndex(n => n.id === (originalId ?? finalId));
  if (idx < 0 && originalId) idx = notesCache.findIndex(n => n.id === finalId);
  if (idx >= 0) notesCache[idx] = preview; else notesCache.push(preview);

  return { id: finalId, mtime };
}

/**
 * Rewrite every wikilink in every other note that targets `oldId` to
 * point at `newId`. Touches only notes whose body actually contains a
 * wikilink — we read each note, run `rewriteWikilinks`, and only write
 * back if the body changed. The rewrites become regular note edits that
 * sync as content changes.
 */
export async function rewriteWikilinksForRename(
  oldId: string,
  newId: string,
): Promise<void> {
  if (oldId === newId) return;
  const fs = getFS();
  const allIds = notesCache.map((n) => n.id);
  // Read in a bounded pool so a large vault doesn't block on serial IPC.
  await runPool(notesCache.slice(), RECONCILE_CONCURRENCY, async (note) => {
    if (note.id === newId || note.id === oldId) return;
    let body: string;
    try {
      body = await readNoteFile(note.id);
    } catch {
      return;
    }
    if (!body.includes('[[')) return;
    const result = rewriteWikilinks(body, oldId, newId, allIds);
    if (result.rewrites === 0 || result.text === body) return;
    try {
      const newMtime = await fs.writeNote(note.id, result.text);
      const idx = notesCache.findIndex((n) => n.id === note.id);
      if (idx >= 0) {
        notesCache[idx] = {
          ...notesCache[idx],
          preview: makePreview(result.text),
          modificationTime: newMtime,
          tags: extractTags(result.text),
        };
      }
    } catch (err) {
      console.warn(`[wikilink-rewrite] Failed to update ${note.id}:`, err);
    }
  });
}

/**
 * Move a note from `fromId` to `toId`. Atomically renames the file on
 * disk so its mtime is preserved (no second sort jump after the
 * optimistic cache update) and rewrites every wikilink in every other
 * note that targets `fromId`. Returns the final ID, which may differ
 * from the requested `toId` if a file already exists there.
 *
 * The cache is updated optimistically — the sidebar reflects the new
 * position the moment this fn is called, without waiting for the
 * IPC chain. If the disk work fails the cache is reverted before the
 * rejection propagates.
 */
export async function moveNote(
  fromId: string,
  toId: string,
): Promise<{ id: string; mtime: number }> {
  if (fromId === toId) {
    const note = notesCache.find((n) => n.id === fromId);
    return { id: fromId, mtime: note?.modificationTime ?? Date.now() };
  }
  const idx = notesCache.findIndex((n) => n.id === fromId);
  const prev = idx >= 0 ? notesCache[idx] : null;
  if (prev) {
    notesCache[idx] = { ...prev, id: toId, title: noteTitleFromId(toId) };
  }
  try {
    const finalId = await getUniqueNoteId(toId);
    if (finalId !== toId && prev) {
      notesCache[idx] = { ...notesCache[idx], id: finalId, title: noteTitleFromId(finalId) };
    }
    // Atomic rename — preserves the file's mtime, so the cache entry's
    // existing modificationTime stays accurate. The sidebar doesn't
    // re-sort after the disk op completes.
    await moveNoteFile(fromId, finalId);
    const mtime = prev?.modificationTime ?? Date.now();
    // The Rust indexer picks up the rename via the watcher (Renamed
    // message). No TS-side index work needed.
    // Other notes' wikilinks targeting fromId now need to point at finalId.
    await rewriteWikilinksForRename(fromId, finalId);
    return { id: finalId, mtime };
  } catch (err) {
    if (prev && idx >= 0) notesCache[idx] = prev;
    throw err;
  }
}

/**
 * Re-base every cached note whose ID lives under `fromPrefix` to live
 * under `toPrefix`. Idempotent across two starting states:
 *
 *   - If the folder still exists on disk at the old prefix, this fn
 *     issues `fs.renameFolder` to move every file in the subtree
 *     atomically before reconciling.
 *   - If the caller already ran `fs.renameFolder` (the typical sidebar
 *     drag-drop / rename path, which needs to validate before touching
 *     the file tree), the rename below is skipped.
 *
 * In both cases we then refresh notesCache from disk and rewrite every
 * wikilink in every other note that targets one of the moved IDs.
 */
export async function moveNotesUnderPrefix(
  fromPrefix: string,
  toPrefix: string,
): Promise<void> {
  if (fromPrefix === toPrefix) return;
  const fs = getFS();
  // Snapshot (oldId, newId) pairs from the current cache before any
  // refresh — the refresh replaces cache contents with new-prefix IDs.
  const pairs: Array<[string, string]> = [];
  for (const note of notesCache) {
    if (note.id === fromPrefix || note.id.startsWith(`${fromPrefix}/`)) {
      const tail = note.id === fromPrefix ? '' : note.id.slice(fromPrefix.length + 1);
      const newId = tail ? `${toPrefix}/${tail}` : toPrefix;
      pairs.push([note.id, newId]);
    }
  }
  // Suppress watcher events for every affected path before the FS work.
  // Without this, an active note under `fromPrefix` sees a watcher unlink
  // and syncManager fires "Note deleted externally", clobbering session
  // state. The 1s TTL covers debounce + dispatch latency.
  for (const [oldId, newId] of pairs) {
    writeSuppressor.recordWrite(`${oldId}.md`);
    writeSuppressor.recordWrite(`${newId}.md`);
  }
  // Try the FS-level rename. If the caller already moved the folder
  // (DrawerSidebar's drag-drop path validates and renames before calling
  // us), fs.renameFolder errors with "source folder does not exist" —
  // ignore and proceed with cache + wikilink reconciliation.
  if (fs.renameFolder) {
    try {
      await fs.renameFolder(fromPrefix, toPrefix);
    } catch (err) {
      const msg = (err as Error).message ?? '';
      if (!/does not exist/i.test(msg)) {
        console.warn(`[moveNotesUnderPrefix] renameFolder failed: ${msg}`);
      }
    }
  }
  await refreshNotesFromStorage();
  for (const [oldId, newId] of pairs) {
    await rewriteWikilinksForRename(oldId, newId);
  }
}

export async function deleteNote(id: string): Promise<void> {
  await deleteNoteFile(id);
  notesCache = notesCache.filter(n => n.id !== id);
  // Indexer picks up the unlink via the watcher.
}

export async function deleteAllNotes(): Promise<void> {
  // Pause auto-sync for the duration of the reset. Without this, a sync can race
  // between steps and see files on disk with stale state.
  pauseSyncV2();
  try {
    await waitForSyncIdleV2();
    await deleteAllContent();
    notesCache = [];
    // Indexer will receive an `unlink` per file via the watcher and
    // drop the entries from Tantivy on the next debounce tick.
  } finally {
    resumeSyncV2();
  }
}

/** Hybrid search: BM25 alone when SPLADE isn't ready, BM25+SPLADE RRF when it is.
 *  Snippet extraction happens locally against `notesCache` previews; we don't
 *  ship bodies through IPC for every result.
 *
 *  Non-Tauri fallback: simple TS-side substring scan of note IDs + bodies.
 *  Web/dev/unit-test environments don't have the Rust indexer; this keeps
 *  search functional. */
export async function search(query: string): Promise<SearchResultItem[]> {
  const trimmed = query.trim();
  if (!trimmed) {
    return getAllNotes().map((note) => ({ note, snippet: null }));
  }
  if (isSearchAvailable()) {
    const hits = await searchQuery(trimmed, 50);
    const results: SearchResultItem[] = [];
    for (const hit of hits) {
      const note = notesCache.find((n) => n.id === hit.noteId);
      if (!note) continue;
      const snippet = extractSnippetFromBody(note.preview, trimmed);
      results.push({ note, snippet, source: 'keyword' as const });
    }
    return results;
  }
  return searchNotesTsFallback(trimmed);
}

/** Substring search over note IDs and bodies. Used outside Tauri (web/dev,
 *  tests) where the Rust Tantivy indices don't exist. */
async function searchNotesTsFallback(query: string): Promise<SearchResultItem[]> {
  const fs = getFS();
  const q = query.toLowerCase();
  const results: SearchResultItem[] = [];
  // Cap concurrency so tests with many notes don't fan out unbounded.
  const candidates = notesCache.slice();
  await runPool(candidates, RECONCILE_CONCURRENCY, async (note) => {
    if (note.id.toLowerCase().includes(q)) {
      results.push({
        note,
        snippet: extractSnippetFromBody(note.preview, query),
        source: 'keyword' as const,
      });
      return;
    }
    let body: string;
    try {
      body = await fs.readNote(note.id);
    } catch {
      return;
    }
    if (body.toLowerCase().includes(q)) {
      results.push({
        note,
        snippet: extractSnippetFromBody(body, query),
        source: 'keyword' as const,
      });
    }
  });
  return results;
}

export async function searchKeyword(query: string): Promise<SearchResultItem[]> {
  return search(query);
}

export async function handleExternalFileChange(
  filename: string,
): Promise<NotePreview | null> {
  // Filename is now the relative path under the notes root (e.g.
  // `Specs/foo.md`); strip `.md` to get the ID.
  const id = filename.replace(/\\/g, '/').replace(/\.md$/, '');

  await refreshNotesFromStorage();
  return getNoteById(id) ?? null;
}

export { readNote, noteExists, getUniqueNoteId } from './fileSystem';
