import type { NotePreview } from '$shared/types/note';
import type { SearchResultItem } from '$shared/types/search';
import { engineQuery, engineStatus, isEngineAvailable } from './searchEngine';

export async function searchNotePreviews(
  query: string,
  notes: NotePreview[],
): Promise<SearchResultItem[]> {
  if (!query.trim()) return notes.map((note) => ({ note, snippet: null }));

  if (isEngineAvailable()) {
    const status = await engineStatus();
    if (status?.keyword.ready) {
      const hits = await engineQuery(query);
      if (hits === null) return searchLoadedMetadata(query, notes);

      const notesById = new Map(notes.map((note) => [note.id, note]));
      return hits.flatMap((hit) => {
        const note = notesById.get(hit.noteId);
        return note ? [{ note, snippet: note.preview || null }] : [];
      });
    }
  }

  return searchLoadedMetadata(query, notes);
}

function searchLoadedMetadata(query: string, notes: NotePreview[]): SearchResultItem[] {
  const terms = query.toLocaleLowerCase().trim().split(/\s+/).filter(Boolean);

  return notes.flatMap((note) => {
    const searchableMetadata = [note.id, note.title, note.preview, ...note.tags]
      .join('\n')
      .toLocaleLowerCase();
    return terms.every((term) => searchableMetadata.includes(term))
      ? [{ note, snippet: note.preview || null }]
      : [];
  });
}
