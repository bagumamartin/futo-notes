import type { NotePreview } from '$shared/types/note';
import type { SearchResultItem } from '$shared/types/search';
import {
  writeNote,
  deleteNoteFileToTrash,
  deleteAllContent,
  createNoteFile,
  moveNoteFile,
  readNote as readNoteFile,
} from './noteFiles';
import { getFS, getPlatformFS } from '$lib/platform';
import { idLeaf } from '$lib/platform/pathSafety';
import { pauseSyncV2, resumeSyncV2, waitForSyncIdleV2 } from '$features/sync/autoSyncV2';
import { disconnectE2ee, stopLiveSync } from '$features/sync/syncServiceE2ee';
import { makePreview, noteTags, convertTxtToMd } from './notesIndex';
import {
  clearNoteSearch,
  indexNote,
  persistNoteSearch,
  reconcileNoteSearch,
  removeIndexedNote,
  searchNotePreviews,
  startNoteSearch,
  whenNoteSearchReady,
} from '$features/search/noteSearch';
import { engineNotify } from '$features/search/searchEngine';
import { rewriteWikilinksForRename as rewriteWikilinkReferences } from './rewriteWikilinksForRename';
import { refreshEmptyFolders } from '$features/folders/emptyFolders.svelte';
import { writeSuppressor } from '$features/sync/writeSuppression';

let notesCache = $state<NotePreview[]>([]);
let initialized = false;
let notesReadyResolve: (() => void) | null = null;
const notesReadyPromise: Promise<void> = new Promise((resolve) => {
  notesReadyResolve = resolve;
});

export function whenNotesReady(): Promise<void> {
  return notesReadyPromise;
}

const sortedNotes = $derived.by(() =>
  [...notesCache].sort(
    (a, b) => b.modificationTime - a.modificationTime || a.id.localeCompare(b.id),
  ),
);

export function _injectTestNote(id: string, title: string): void {
  notesCache.push({ id, title, preview: '', modificationTime: Date.now(), tags: [] });
}

export function setNotesUniverse(previews: NotePreview[]): void {
  notesCache = previews;
}

export function noteTitleFromId(id: string): string {
  return idLeaf(id);
}

export async function initNotes(onStep?: (label: string) => void): Promise<void> {
  if (initialized) return;

  onStep?.('initNotes: getPlatformFS');
  const fs = await getPlatformFS();

  onStep?.('initNotes: convertTxtToMd');
  await convertTxtToMd(fs).catch((err) => console.warn('.txt migration failed:', err));

  onStep?.('initNotes: seedIfEmpty');
  await fs.seedIfEmpty().catch((err) => console.warn('Welcome-note seed failed:', err));

  onStep?.('initNotes: notes_scan');
  const previews = await fs.scanNotes();
  notesCache = previews;

  void refreshEmptyFolders(previews).catch((err) => {
    console.warn('Empty-folder refresh failed:', err);
  });

  startNoteSearch(previews);

  onStep?.('initNotes: done');
  initialized = true;
  notesReadyResolve?.();
  notesReadyResolve = null;
}

export function whenSearchIndexReady(): Promise<void> {
  return whenNoteSearchReady();
}

export async function refreshNotesFromStorage(): Promise<void> {
  const previews = await getFS().scanNotes();
  notesCache = previews;
  await reconcileNoteSearch(previews);
  void refreshEmptyFolders(previews).catch((err) => {
    console.warn('Empty-folder refresh failed:', err);
  });
}

export async function refreshNotesAfterSync(
  _updatedIds: string[],
  _deletedIds: string[],
): Promise<void> {
  await refreshNotesFromStorage();
}

export function getAllNotes(): NotePreview[] {
  return sortedNotes;
}

export function getNoteById(id: string): NotePreview | undefined {
  return notesCache.find((n) => n.id === id);
}

export async function createNote(
  id: string,
  content: string,
): Promise<{ id: string; mtime: number }> {
  const slash = id.lastIndexOf('/');
  const folder = slash === -1 ? '' : id.slice(0, slash);
  const title = slash === -1 ? id : id.slice(slash + 1);
  const created = await createNoteFile(folder, title, content);
  id = created.id;
  const mtime = created.mtime;

  const note: NotePreview = {
    id,
    title: noteTitleFromId(id),
    preview: makePreview(content),
    modificationTime: mtime,
    tags: noteTags(content),
  };
  notesCache.push(note);
  indexNote(note, content);

  return { id, mtime };
}

export async function updateNote(
  id: string,
  _title: string,
  content: string,
  originalId?: string,
  overrideMtime?: number,
): Promise<{ id: string; mtime: number }> {
  let finalId: string;
  let mtime: number;

  if (!originalId) {
    const slash = id.lastIndexOf('/');
    const folder = slash === -1 ? '' : id.slice(0, slash);
    const title = slash === -1 ? id : id.slice(slash + 1);
    const created = await createNoteFile(folder, title, content);
    finalId = created.id;
    mtime = created.mtime;
  } else if (originalId !== id) {
    // Persist the current body to the existing id before the atomic rename.
    // A failed write therefore leaves the note intact at its original path.
    mtime = await writeNote(originalId, content, overrideMtime);
    finalId = await moveNoteFile(originalId, id);
    void engineNotify('change', `${finalId}.md`);
    removeIndexedNote(originalId);
    await rewriteWikilinksForRename(originalId, finalId);
  } else {
    finalId = id;
    mtime = await writeNote(finalId, content, overrideMtime);
  }

  const preview: NotePreview = {
    id: finalId,
    title: noteTitleFromId(finalId),
    preview: makePreview(content),
    modificationTime: mtime,
    tags: noteTags(content),
  };
  let idx = notesCache.findIndex((n) => n.id === (originalId ?? finalId));
  if (idx < 0 && originalId) idx = notesCache.findIndex((n) => n.id === finalId);
  if (idx >= 0) notesCache[idx] = preview;
  else notesCache.push(preview);

  indexNote(preview, content);

  return { id: finalId, mtime };
}

export async function rewriteWikilinksForRename(oldId: string, newId: string): Promise<void> {
  await rewriteWikilinkReferences({
    oldId,
    newId,
    notes: notesCache.slice(),
    replacePreview: (currentId, preview) => {
      const index = notesCache.findIndex((note) => note.id === currentId);
      if (index >= 0) notesCache[index] = preview;
    },
  });
}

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
    const finalId = await moveNoteFile(fromId, toId);
    if (finalId !== toId && prev) {
      notesCache[idx] = { ...notesCache[idx], id: finalId, title: noteTitleFromId(finalId) };
    }
    const mtime = prev?.modificationTime ?? Date.now();
    removeIndexedNote(fromId);
    try {
      const body = await readNoteFile(finalId);
      indexNote(
        notesCache[idx] ?? {
          id: finalId,
          title: noteTitleFromId(finalId),
          preview: makePreview(body),
          modificationTime: mtime,
          tags: noteTags(body),
        },
        body,
      );
    } catch {
      /* Intentionally ignored: the operation is best-effort. */
    }
    await rewriteWikilinksForRename(fromId, finalId);
    return { id: finalId, mtime };
  } catch (err) {
    if (prev && idx >= 0) notesCache[idx] = prev;
    throw err;
  }
}

export async function moveNotesUnderPrefix(fromPrefix: string, toPrefix: string): Promise<void> {
  if (fromPrefix === toPrefix) return;
  const fs = getFS();
  const pairs: Array<[string, string]> = [];
  for (const note of notesCache) {
    if (note.id === fromPrefix || note.id.startsWith(`${fromPrefix}/`)) {
      const tail = note.id === fromPrefix ? '' : note.id.slice(fromPrefix.length + 1);
      const newId = tail ? `${toPrefix}/${tail}` : toPrefix;
      pairs.push([note.id, newId]);
    }
  }
  for (const [oldId, newId] of pairs) {
    writeSuppressor.recordWrite(`${oldId}.md`);
    writeSuppressor.recordWrite(`${newId}.md`);
  }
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
  await deleteNoteFileToTrash(id);
  removeIndexedNote(id);
  notesCache = notesCache.filter((n) => n.id !== id);
  persistNoteSearch();
}

export async function deleteAllNotes(): Promise<void> {
  pauseSyncV2();
  try {
    await stopLiveSync();
    await waitForSyncIdleV2();
    await disconnectE2ee();
    await deleteAllContent();
    notesCache = [];
    await clearNoteSearch();
  } finally {
    resumeSyncV2();
  }
}

export async function search(query: string): Promise<SearchResultItem[]> {
  return searchNotePreviews(query, getAllNotes());
}

export async function searchKeyword(query: string): Promise<SearchResultItem[]> {
  return search(query);
}

export async function handleExternalFileChange(filename: string): Promise<NotePreview | null> {
  const id = filename.replace(/\\/g, '/').replace(/\.md$/, '');
  if (!id) return null;

  try {
    const fs = getFS();
    const exists = await fs.noteExists(id);
    if (!exists) {
      const had = notesCache.some((n) => n.id === id);
      if (had) {
        notesCache = notesCache.filter((n) => n.id !== id);
        removeIndexedNote(id);
        persistNoteSearch();
      }
      return null;
    }

    const body = await fs.readNote(id);
    const mtime = await mtimeForId(fs, id);
    const preview: NotePreview = {
      id,
      title: noteTitleFromId(id),
      preview: makePreview(body),
      modificationTime: mtime,
      tags: noteTags(body),
    };
    const idx = notesCache.findIndex((n) => n.id === id);
    if (idx >= 0) notesCache[idx] = preview;
    else notesCache.push(preview);
    indexNote(preview, body);
    persistNoteSearch();
    return preview;
  } catch (err) {
    console.warn(`[note-change] incremental update for "${id}" failed; full rescan:`, err);
    await refreshNotesFromStorage();
    return getNoteById(id) ?? null;
  }
}

async function mtimeForId(fs: ReturnType<typeof getFS>, id: string): Promise<number> {
  try {
    const files = await fs.listNoteFiles();
    const target = `${id}.md`;
    for (const f of files) {
      if (f.name.replace(/\\/g, '/') === target) return f.mtime;
    }
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
  return getNoteById(id)?.modificationTime ?? Date.now();
}

export { readNote, noteExists } from './noteFiles';
