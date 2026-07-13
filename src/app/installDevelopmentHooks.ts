import { searchNotes, isSearchIndexPopulated } from '$features/search/searchIndex';
import { getFS } from '$lib/platform';
import {
  _injectTestNote,
  createNote,
  deleteNote,
  getAllNotes,
  moveNote,
} from '$features/notes/notes.svelte';
import { installTestSync } from '$features/sync/testSync';

export function installDevelopmentHooks(): void {
  if (!(import.meta.env.DEV || import.meta.env.VITE_INCLUDE_TEST_HOOKS === 'true')) return;

  const fs = getFS();
  Object.assign(window, {
    __testNotes: {
      createNote,
      getAllNotes,
      _injectTestNote,
      listNoteFiles: () => fs.listNoteFiles(),
      readNote: (id: string) => fs.readNote(id),
      writeNote: (id: string, content: string, modifiedAtMs?: number) =>
        fs.writeNote(id, content, modifiedAtMs),
      deleteNoteFile: (id: string) => fs.deleteNoteFile(id),
      deleteNote,
      deleteAllContent: () => fs.deleteAllContent(),
      noteExists: (id: string) => fs.noteExists(id),
      listFolders: () => fs.listFolders(),
      createFolder: (path: string) => fs.createFolder(path),
      renameFolder: (from: string, to: string) => fs.renameFolder(from, to),
      deleteFolder: (path: string) => fs.deleteFolder(path),
      moveNote: (fromId: string, toId: string) => fs.renameNote(fromId, toId),
      moveNoteWithCollisions: moveNote,
    },
    __testSearch: {
      search: searchNotes,
      isPopulated: isSearchIndexPopulated,
    },
  });
  installTestSync();
}
