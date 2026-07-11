import type { NotePreview } from '$shared/types/note';
import type { SearchResultItem } from '$shared/types/search';
import { getFS } from '$lib/platform';
import { idLeaf } from '$lib/platform/pathSafety';
import { runPool } from '$shared/async/runPool';
import {
  addToSearchIndex,
  clearSearchIndex,
  extractSnippet,
  getMtimeMap,
  initSearchIndex,
  loadPersistedIndex,
  persistIndex,
  removeFromSearchIndex,
  searchNotes,
} from './searchIndex';
import { engineQuery, engineRebuild, engineStatus } from './searchEngine';

const INDEX_CONCURRENCY = 8;

let indexReady: Promise<void> | null = null;

export function startNoteSearch(notes: NotePreview[]): void {
  indexReady = bootstrapIndex(notes).catch((error) => {
    console.warn('Search index bootstrap failed:', error);
  });
}

export function whenNoteSearchReady(): Promise<void> {
  return indexReady ?? Promise.resolve();
}

export async function reconcileNoteSearch(notes: NotePreview[]): Promise<void> {
  const priorWork = indexReady ?? Promise.resolve();
  indexReady = priorWork.then(() => reconcileIndex(notes));
  await indexReady;
  void persistIndex();
}

export function indexNote(note: NotePreview, body: string): void {
  addToSearchIndex({
    id: note.id,
    title: idLeaf(note.id),
    body,
    mtime: note.modificationTime,
  });
}

export function removeIndexedNote(id: string): void {
  removeFromSearchIndex(id);
}

export function persistNoteSearch(): void {
  void persistIndex();
}

export async function clearNoteSearch(): Promise<void> {
  if (indexReady) await indexReady;
  clearSearchIndex();
  void engineRebuild();
  indexReady = Promise.resolve();
  void persistIndex();
}

export async function searchNotePreviews(
  query: string,
  notes: NotePreview[],
): Promise<SearchResultItem[]> {
  if (!query.trim()) return notes.map((note) => ({ note, snippet: null }));

  const [engineHits, status] = await Promise.all([engineQuery(query), engineStatus()]);
  if (status?.keyword.ready && engineHits?.length) {
    const notesById = new Map(notes.map((note) => [note.id, note]));
    const results = engineHits.flatMap((hit) => {
      const note = notesById.get(hit.noteId);
      if (!note) return [];
      return [
        {
          note,
          snippet: note.preview ? [{ text: note.preview, highlight: false }] : null,
          source: 'keyword' as const,
        },
      ];
    });
    if (results.length > 0) return results;
  }

  await whenNoteSearchReady();
  const notesById = new Map(notes.map((note) => [note.id, note]));
  return searchNotes(query).flatMap((hit) => {
    const note = notesById.get(hit.noteId);
    return note ? [{ note, snippet: extractSnippet(hit), source: 'keyword' as const }] : [];
  });
}

async function bootstrapIndex(notes: NotePreview[]): Promise<void> {
  if (await loadPersistedIndex()) {
    await reconcileIndex(notes);
  } else {
    initSearchIndex();
    await indexNotes(notes);
  }
  void persistIndex();
}

async function reconcileIndex(notes: NotePreview[]): Promise<void> {
  const mtimes = getMtimeMap();
  const currentIds = new Set(notes.map((note) => note.id));
  for (const indexedId of Object.keys(mtimes)) {
    if (!currentIds.has(indexedId)) removeFromSearchIndex(indexedId);
  }
  await indexNotes(notes.filter((note) => mtimes[note.id] !== note.modificationTime));
}

async function indexNotes(notes: NotePreview[]): Promise<void> {
  const fs = getFS();
  await runPool(notes, INDEX_CONCURRENCY, async (note) => {
    try {
      indexNote(note, await fs.readNote(note.id));
    } catch {
      return;
    }
  });
}
