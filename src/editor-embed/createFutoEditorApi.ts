import { Transaction } from '@codemirror/state';
import type { EditorView } from '@codemirror/view';
import type { BridgeNote, EditorTheme, FutoEditorApi } from '@futo-notes/editor';

import type { SetEditorContentOptions } from '$features/editor/editorContentSync';
import { setNotesUniverse } from '$features/notes/notes.svelte';
import type { NotePreview } from '$shared/types/note';

export interface EmbeddedEditorHandle {
  blur: () => void;
  exec: (commandId: string) => void;
  focus: () => void;
  getContent: () => string;
  insertImage: (filename: string) => void;
  getView: () => EditorView | null;
  refreshDecorations: () => void;
  setContent: (text: string, options?: SetEditorContentOptions) => void;
  setImageBaseUrl: (base: string) => void;
  setRecoveryId: (noteId: string) => void;
  moveRecoveryDraft: (previousNoteId: string, nextNoteId: string) => void;
  warmScroll: () => { grew: number; steps: number } | null;
}

export interface EmbeddedToolbarHandle {
  setCursorContext: (onListLine: boolean) => void;
  setFocused: (focused: boolean) => void;
}

interface CreateFutoEditorApiOptions {
  editor: EmbeddedEditorHandle;
  /** Called after the host's content lands, with what the editor now holds. */
  onHostContentApplied: (content: string) => void;
  setNativeToolbar: (enabled: boolean) => void;
}

const EXTERNAL_UPDATE_OPTIONS: SetEditorContentOptions = {
  preserveSelection: true,
  annotations: [Transaction.addToHistory.of(false)],
};

function parseBridgeNotes(notesJson: string): NotePreview[] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(notesJson);
  } catch (error) {
    console.warn('FutoEditor.setNotes: malformed JSON, ignoring', error);
    return null;
  }
  if (!Array.isArray(parsed)) {
    console.warn('FutoEditor.setNotes: expected a JSON array, ignoring');
    return null;
  }

  return (parsed as BridgeNote[]).map((note) => ({
    id: note.id,
    title: note.title,
    preview: '',
    modificationTime: note.modifiedMs,
    tags: note.tags ?? [],
  }));
}

export function createFutoEditorApi(options: CreateFutoEditorApiOptions): FutoEditorApi {
  const { editor } = options;

  return {
    setNoteId(noteId: string): void {
      editor.setRecoveryId(noteId);
    },
    moveRecoveryDraft(previousNoteId: string, nextNoteId: string): void {
      editor.moveRecoveryDraft(previousNoteId, nextNoteId);
    },
    setContent(markdown: string): void {
      editor.setContent(markdown, { preserveSelection: false });
      options.onHostContentApplied(editor.getContent());
    },
    getContent(): string {
      return editor.getContent();
    },
    focus(): void {
      editor.focus();
    },
    setTheme(theme: EditorTheme): void {
      document.documentElement.dataset.theme = theme;
      document
        .querySelector('meta[name="theme-color"]')
        ?.setAttribute('content', theme === 'dark' ? '#000000' : '#ffffff');
    },
    setNotes(notesJson: string): void {
      const notes = parseBridgeNotes(notesJson);
      if (!notes) return;
      setNotesUniverse(notes);
      editor.refreshDecorations();
    },
    applyExternalContent(markdown: string): void {
      editor.setContent(markdown, EXTERNAL_UPDATE_OPTIONS);
      options.onHostContentApplied(editor.getContent());
    },
    insertImage(filename: string): void {
      editor.insertImage(filename);
    },
    setImageBaseUrl(base: string): void {
      editor.setImageBaseUrl(base);
    },
    exec(commandId: string): void {
      editor.exec(commandId);
    },
    blur(): void {
      editor.blur();
    },
    setNativeToolbar(enabled: boolean): void {
      options.setNativeToolbar(enabled);
    },
  };
}
