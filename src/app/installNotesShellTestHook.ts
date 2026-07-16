import type { SyncSummary } from '$features/sync/syncServiceE2ee';

interface NotesShellTestState {
  originalId: string | null;
  title: string;
  toastMessage: string;
  hash: string;
  editorContent: string;
  savePending: boolean;
}

interface NotesShellTestHookOptions {
  handleSyncComplete: (summary: SyncSummary) => Promise<void>;
  handleLiveState: (payload: { live: boolean; status: string; message?: string }) => void;
  handleFileChange: (event: {
    type: 'add' | 'change' | 'unlink';
    filename: string;
  }) => Promise<void>;
  seedOpenNote: (id: string, body: string) => void;
  flushSave: () => Promise<void>;
  typeInEditor: (text: string) => string | undefined;
  focusEditor: () => void;
  getState: () => NotesShellTestState;
}

interface NotesShellTestHook {
  handleSyncComplete: NotesShellTestHookOptions['handleSyncComplete'];
  handleLiveState: NotesShellTestHookOptions['handleLiveState'];
  handleFileChange: NotesShellTestHookOptions['handleFileChange'];
  seedOpenNote: NotesShellTestHookOptions['seedOpenNote'];
  flushSave: NotesShellTestHookOptions['flushSave'];
  typeInEditor: (text: string) => string;
  getState: NotesShellTestHookOptions['getState'];
}

type TestHookWindow = typeof window & { __notesShellTest?: NotesShellTestHook };

export function installNotesShellTestHook(options: NotesShellTestHookOptions): () => void {
  const testWindow = window as TestHookWindow;
  testWindow.__notesShellTest = {
    handleSyncComplete: options.handleSyncComplete,
    handleLiveState: options.handleLiveState,
    handleFileChange: options.handleFileChange,
    seedOpenNote: (id, body) => {
      options.seedOpenNote(id, body);
      queueMicrotask(options.focusEditor);
    },
    flushSave: options.flushSave,
    typeInEditor: (text) => options.typeInEditor(text) ?? '',
    getState: options.getState,
  };
  return () => {
    delete testWindow.__notesShellTest;
  };
}
