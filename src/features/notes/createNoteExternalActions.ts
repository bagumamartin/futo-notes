import { getNoteById } from './notes.svelte';

interface ExternalNoteStatePatch {
  content?: string;
  originalId?: string | null;
  savedContent?: string;
  savedTitle?: string;
  title?: string;
}

interface CreateNoteExternalActionsOptions {
  cancelPendingSave: () => void;
  clearTitleWarning: () => void;
  getOriginalId: () => string | null;
  navigate: (path: string) => void;
  patchState: (patch: ExternalNoteStatePatch) => void;
  setEditorContent: (content: string, options?: { preserveSelection?: boolean }) => void;
  setPrevNoteId: (id: string) => void;
}

export function createNoteExternalActions(options: CreateNoteExternalActionsOptions) {
  function applyExternalContent(freshContent: string): void {
    options.patchState({ content: freshContent, savedContent: freshContent });
    options.setEditorContent(freshContent, { preserveSelection: true });

    const originalId = options.getOriginalId();
    const meta = originalId ? getNoteById(originalId) : null;
    if (meta) options.patchState({ title: meta.title, savedTitle: meta.title });
    options.clearTitleWarning();
  }

  function applyRemoteRename(toId: string, newTitle: string): void {
    options.patchState({ originalId: toId, title: newTitle, savedTitle: newTitle });
    options.clearTitleWarning();
  }

  function seedOpenNote(id: string, body: string): void {
    options.patchState({
      originalId: id,
      title: id,
      savedTitle: id,
      content: body,
      savedContent: body,
    });
    options.setEditorContent(body);
    options.setPrevNoteId(id);
    options.clearTitleWarning();
    options.navigate(`/note/${encodeURIComponent(id)}`);
  }

  function cancelAndClear(): void {
    options.cancelPendingSave();
    options.clearTitleWarning();
    options.patchState({
      originalId: null,
      content: '',
      savedContent: '',
      savedTitle: '',
    });
    options.navigate('/');
  }

  return { applyExternalContent, applyRemoteRename, seedOpenNote, cancelAndClear };
}
