import type { NotePreview } from '$shared/types/note';
import { engineNotify } from '$features/search/searchEngine';
import { indexNote } from '$features/search/noteSearch';
import { readNote } from './noteFiles';
import { makePreview, noteTags } from './notesIndex';
import { getFS } from '$lib/platform';
import { idLeaf } from '$lib/platform/pathSafety';
import { runPool } from '$shared/async/runPool';
import { rewriteWikilinks } from '$features/editor/wikilinks';

interface RewriteWikilinkOptions {
  oldId: string;
  newId: string;
  notes: NotePreview[];
  replacePreview: (currentId: string, preview: NotePreview) => void;
}

const WRITE_CONCURRENCY = 8;

export async function rewriteWikilinksForRename({
  oldId,
  newId,
  notes,
  replacePreview,
}: RewriteWikilinkOptions): Promise<void> {
  if (oldId === newId) return;

  const fs = getFS();
  const noteIds = notes.map((note) => note.id);
  await runPool(notes, WRITE_CONCURRENCY, async (note) => {
    const fileId = note.id === oldId ? newId : note.id;
    let body: string;
    try {
      body = await readNote(fileId);
    } catch {
      return;
    }
    if (!body.includes('[[')) return;

    const rewritten = rewriteWikilinks(body, oldId, newId, noteIds);
    if (rewritten.rewrites === 0 || rewritten.text === body) return;

    try {
      const modificationTime = await fs.writeNote(fileId, rewritten.text);
      const preview: NotePreview = {
        id: fileId,
        title: idLeaf(fileId),
        preview: makePreview(rewritten.text),
        modificationTime,
        tags: noteTags(rewritten.text),
      };
      replacePreview(note.id, preview);
      indexNote(preview, rewritten.text);
      void engineNotify('change', `${fileId}.md`);
    } catch (error) {
      console.warn(`[wikilink-rewrite] Failed to update ${fileId}:`, error);
    }
  });
}
