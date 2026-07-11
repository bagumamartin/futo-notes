import { hasFileSystem } from '$lib/platform';
import { updateNote, readNote, getNoteById } from './notes.svelte';
import { sanitizeFilename } from '$lib/rules';
import { FORBIDDEN_CHARS_RE, validateTitle } from '$lib/rules';
import type { NotePreview } from '$shared/types/note';

export interface NoteSessionDeps {
  getEditorContent: () => string | undefined;
  setEditorContent: (text: string, opts?: { preserveSelection?: boolean }) => void;
  focusEditor: () => void;
  focusTitle: () => void;
  getNotes: () => NotePreview[];
  patchGraphNode: (fromId: string, toId: string, newTitle: string) => void;
  showToast: (message: string) => void;
  notifySaved: () => void;
  getNoteBody: () => HTMLElement | undefined;
  getTitleTextarea: () => HTMLTextAreaElement | undefined;
  getNoteId: () => string | null;
  setPrevNoteId: (id: string) => void;
  getPendingFolder?: () => string | null;
  clearPendingFolder?: () => void;
  onNoteRenamed: (savedOriginalId: string | null, realId: string) => void;
  navigate: (path: string) => void;
}

export interface NoteSession {
  readonly title: string;
  readonly content: string;
  readonly originalId: string | null;
  readonly savedTitle: string;
  readonly titleWarning: string;
  readonly loading: boolean;

  readonly editVersion: number;
  readonly lastEditTime: number;
  isSavePending: () => boolean;
  hasOpenDraftChanges: () => boolean;
  debouncedSave: (content?: string) => void;
  flushSave: () => Promise<void>;
  loadNote: (id: string | null) => Promise<void>;
  handleTitleInput: (event: Event) => void;
  handleTitleKeydown: (event: KeyboardEvent) => void;
  handleTitleFocus: (event: FocusEvent) => void;
  handleTitlePointerDown: (event: PointerEvent) => void;
  autoResizeTitleTextarea: () => void;
  seedOpenNote: (id: string, body: string) => void;
  cancelAndClear: () => void;
  setPrevNoteId: (id: string) => void;
  applyExternalContent: (freshContent: string) => void;
  applyRemoteRename: (toId: string, newTitle: string) => void;
}

export function shouldWriteNoteToDisk(params: {
  savedTitle: string;
  newTitle: string;
  content: string;
  newContent: string;
}): boolean {
  return !(params.newTitle === params.savedTitle && params.newContent === params.content);
}

export function editorHasUnseenChanges(params: {
  editorContent: string | undefined;
  savedContent: string;
  title: string;
  savedTitle: string;
}): boolean {
  if (params.editorContent === undefined) return false;
  return params.editorContent !== params.savedContent || params.title !== params.savedTitle;
}

export function isEditorChangeEcho(params: {
  nextContent: string | undefined;
  content: string;
  savedContent: string;
}): boolean {
  if (params.nextContent === undefined) return false;
  return params.nextContent === params.content && params.nextContent === params.savedContent;
}

const BODY_SAVE_DEBOUNCE_MS = 500;
const TITLE_SAVE_DEBOUNCE_MS = 10_000;

// eslint-disable-next-line max-lines-per-function -- Svelte 5 rune factory keeps reactive state, save queue, and note lifecycle colocated.
export function createNoteSession(deps: NoteSessionDeps): NoteSession {
  let title = $state('');
  let content = $state('');
  let originalId: string | null = $state(null);
  let savedTitle = $state('');
  let titleWarning = $state('');
  let loading = $state(false);
  let savedContent = '';

  let saveTimeout: number | null = null;
  let saveInFlight: Promise<void> | null = null;
  let saveQueued = false;
  let lastEditTime = 0;
  let editVersion = 0;
  let noteLoadVersion = 0;
  let titleWarningTimer: number | null = null;
  let suppressSaveOnChange = false;

  function getNextUntitledTitle(): string {
    const base = 'Untitled';
    const notes = deps.getNotes();
    const existingIds = new Set(notes.map((n) => n.id));
    if (!existingIds.has(sanitizeFilename(base))) return base;
    let i = 1;
    while (existingIds.has(sanitizeFilename(`${base} (${i})`))) i++;
    return `${base} (${i})`;
  }

  function hasDuplicateTitle(checkTitle: string): boolean {
    const leaf = sanitizeFilename(checkTitle.trim() || 'Untitled');
    const parentFolder = (() => {
      if (originalId) {
        const slash = originalId.lastIndexOf('/');
        return slash === -1 ? '' : originalId.slice(0, slash);
      }
      return deps.getPendingFolder?.() ?? '';
    })();
    const checkId = parentFolder ? `${parentFolder}/${leaf}` : leaf;
    const notes = deps.getNotes();
    return notes.some((n) => n.id === checkId && n.id !== originalId);
  }

  function showTitleWarning(message: string, autoHideMs: number | null): void {
    if (titleWarningTimer !== null) clearTimeout(titleWarningTimer);
    titleWarning = message;
    titleWarningTimer =
      autoHideMs !== null
        ? window.setTimeout(() => {
            titleWarning = '';
            titleWarningTimer = null;
          }, autoHideMs)
        : null;
  }

  function clearTitleWarning(): void {
    if (titleWarningTimer !== null) clearTimeout(titleWarningTimer);
    titleWarning = '';
    titleWarningTimer = null;
  }

  function autoResizeTitleTextarea(): void {
    const el = deps.getTitleTextarea();
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 120)}px`;
  }

  function debouncedSave(nextContent?: string): void {
    if (suppressSaveOnChange) return;
    if (isEditorChangeEcho({ nextContent, content, savedContent })) return;
    if (nextContent !== undefined) {
      content = nextContent;
    }
    if (loading || !hasFileSystem || deps.getNoteId() === null) return;
    lastEditTime = Date.now();
    editVersion++;
    if (saveTimeout !== null) {
      clearTimeout(saveTimeout);
    }
    const debounceMs = nextContent === undefined ? TITLE_SAVE_DEBOUNCE_MS : BODY_SAVE_DEBOUNCE_MS;
    saveTimeout = window.setTimeout(() => {
      saveTimeout = null;
      void runQueuedSave();
    }, debounceMs);
  }

  async function flushSave(): Promise<void> {
    const hadPendingTimer = saveTimeout !== null;
    if (saveTimeout !== null) {
      clearTimeout(saveTimeout);
      saveTimeout = null;
    }
    try {
      if (hadPendingTimer) {
        await runQueuedSave();
      } else if (saveInFlight !== null) {
        await saveInFlight;
      } else if (!loading && hasUnseenEditorChanges()) {
        await runQueuedSave();
      }
    } catch (e) {
      console.warn('Failed to flush note save:', e);
    }
  }

  function hasUnseenEditorChanges(): boolean {
    if (!hasFileSystem || deps.getNoteId() === null) return false;
    return editorHasUnseenChanges({
      editorContent: deps.getEditorContent(),
      savedContent,
      title,
      savedTitle,
    });
  }

  async function runQueuedSave(): Promise<void> {
    if (saveInFlight !== null) {
      saveQueued = true;
      await saveInFlight;
      return;
    }

    const run = (async () => {
      do {
        saveQueued = false;
        const wrote = await saveNote();
        if (wrote) deps.notifySaved();
      } while (saveQueued);
    })();

    saveInFlight = run;
    try {
      await run;
    } finally {
      if (saveInFlight === run) {
        saveInFlight = null;
      }
    }
  }

  async function saveNote(): Promise<boolean> {
    const noteId = deps.getNoteId();
    const editorContent = deps.getEditorContent();
    if (!hasFileSystem || editorContent === undefined || noteId === null) return false;
    try {
      const newTitle = title.trim() || 'Untitled';
      const titleIssues = validateTitle(newTitle);
      const blockingTitleIssue = titleIssues.find((issue) => issue.kind !== 'empty');
      if (blockingTitleIssue) {
        showTitleWarning(blockingTitleIssue.message, null);
        return false;
      }
      let newId = sanitizeFilename(newTitle);
      if (originalId) {
        const slash = originalId.lastIndexOf('/');
        if (slash !== -1) {
          newId = `${originalId.slice(0, slash + 1)}${newId}`;
        }
      } else {
        const pendingFolder = deps.getPendingFolder?.();
        if (pendingFolder) {
          newId = `${pendingFolder}/${newId}`;
        }
      }
      const newContent = editorContent;

      if (
        !shouldWriteNoteToDisk({
          savedTitle,
          newTitle,
          content: savedContent,
          newContent,
        })
      ) {
        return false;
      }

      if (hasDuplicateTitle(newTitle)) return false;

      const savedOriginalId = originalId;
      const result = await updateNote(newId, newTitle, newContent, savedOriginalId ?? undefined);

      originalId = result.id;
      deps.clearPendingFolder?.();
      if (deps.getEditorContent() === newContent) {
        content = newContent;
      }
      savedContent = newContent;
      savedTitle = newTitle;

      if (savedOriginalId && savedOriginalId !== result.id) {
        deps.patchGraphNode(savedOriginalId, result.id, newTitle);
      }

      if (savedOriginalId !== result.id) {
        deps.onNoteRenamed(savedOriginalId, result.id);
      }
      return true;
    } catch (e) {
      console.warn('Failed to save note:', e);
      return false;
    }
  }

  async function loadNote(id: string | null): Promise<void> {
    const loadVersion = ++noteLoadVersion;
    await flushSave();
    if (loadVersion !== noteLoadVersion) return;

    loading = true;
    clearTitleWarning();

    const noteBody = deps.getNoteBody();
    if (noteBody) noteBody.scrollTop = 0;

    if (!id) {
      title = '';
      content = '';
      savedContent = '';
      savedTitle = '';
      originalId = null;
      loading = false;
      return;
    }

    originalId = id !== 'new' ? id : null;

    if (id === 'new') {
      title = getNextUntitledTitle();
      content = '';
      savedContent = '';
      savedTitle = title;
      deps.setEditorContent('');
      loading = false;
      requestAnimationFrame(() => {
        if (loadVersion !== noteLoadVersion) return;
        autoResizeTitleTextarea();
        deps.focusEditor();
      });
    } else if (hasFileSystem) {
      try {
        const loadedContent = await readNote(id);
        if (loadVersion !== noteLoadVersion) return;
        content = loadedContent;
        savedContent = loadedContent;
        const meta = getNoteById(id);
        const slash = id.lastIndexOf('/');
        const fallbackTitle = slash === -1 ? id : id.slice(slash + 1);
        title = meta?.title || fallbackTitle;
        savedTitle = title;
        deps.setEditorContent(loadedContent);
        const editorContent = deps.getEditorContent();
        if (editorContent !== undefined && editorContent !== loadedContent) {
          content = editorContent;
          savedContent = editorContent;
        }
        requestAnimationFrame(() => {
          if (loadVersion !== noteLoadVersion) return;
          autoResizeTitleTextarea();
        });
      } catch {
        // read_note returns "" for a missing file on every platform (Tauri
        // notes_read over futo-notes-model::read_note, web.ts, nodeFS), so a
        // wikilink to a not-yet-created note takes the try-path above: it opens
        // an empty editor bound to the target title, and the file is created on
        // the FIRST edit/save — deferred, not eager (2026-07-11 decision;
        // docs/spec/editor.md). This catch therefore only fires on a genuine
        // backend/IPC read failure; we can't open the note, so reset and return
        // home rather than leave the editor stuck loading (and never
        // create-on-missing, which used to resurrect deleted notes).
        if (loadVersion !== noteLoadVersion) return;
        loading = false;
        deps.navigate('/');
        return;
      }
      loading = false;
    }
  }

  function handleTitleInput(event: Event): void {
    const input = event.target as HTMLTextAreaElement;
    let cleaned = input.value.replace(/[\r\n]/g, '');
    const hadForbidden = cleaned !== cleaned.replace(FORBIDDEN_CHARS_RE, '');
    cleaned = cleaned.replace(FORBIDDEN_CHARS_RE, '');
    if (hadForbidden) {
      const pos = input.selectionStart ?? cleaned.length;
      title = cleaned;
      requestAnimationFrame(() => {
        input.setSelectionRange(pos - 1, pos - 1);
      });
      showTitleWarning("That character can't be used in a note title", 2000);
    } else if (input.value !== cleaned) {
      const pos = input.selectionStart ?? cleaned.length;
      title = cleaned;
      requestAnimationFrame(() => {
        input.setSelectionRange(pos, pos);
      });
    } else {
      const issues = validateTitle(cleaned);
      const dotOrLength = issues.find(
        (i) => i.kind === 'leading_dots' || i.kind === 'trailing_dots' || i.kind === 'too_long',
      );
      if (dotOrLength) {
        showTitleWarning(dotOrLength.message, null);
      } else if (hasDuplicateTitle(cleaned)) {
        showTitleWarning('A note with this name already exists', null);
      } else {
        clearTitleWarning();
      }
    }
    autoResizeTitleTextarea();
    debouncedSave();
  }

  function handleTitleKeydown(event: KeyboardEvent): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      deps.focusEditor();
    }
  }

  function shouldAutoSelectUntitledTitle(value: string): boolean {
    return value.startsWith('Untitled');
  }

  function selectAllTitleText(input: HTMLTextAreaElement): void {
    input.setSelectionRange(0, input.value.length);
    requestAnimationFrame(() => {
      input.setSelectionRange(0, input.value.length);
    });
  }

  function handleTitleFocus(event: FocusEvent): void {
    const input = event.currentTarget as HTMLTextAreaElement;
    if (shouldAutoSelectUntitledTitle(input.value)) {
      selectAllTitleText(input);
    }
  }

  function handleTitlePointerDown(event: PointerEvent): void {
    const input = event.currentTarget as HTMLTextAreaElement;
    if (shouldAutoSelectUntitledTitle(input.value)) {
      event.preventDefault();
      input.focus();
      selectAllTitleText(input);
    }
  }

  function applyExternalContent(freshContent: string): void {
    content = freshContent;
    savedContent = freshContent;
    suppressSaveOnChange = true;
    deps.setEditorContent(freshContent, { preserveSelection: true });
    suppressSaveOnChange = false;
    if (originalId) {
      const meta = getNoteById(originalId);
      if (meta) {
        title = meta.title;
        savedTitle = meta.title;
      }
    }
    clearTitleWarning();
  }

  function applyRemoteRename(toId: string, newTitle: string): void {
    originalId = toId;
    title = newTitle;
    savedTitle = newTitle;
    clearTitleWarning();
  }

  function seedOpenNote(id: string, body: string): void {
    originalId = id;
    title = id;
    savedTitle = id;
    content = body;
    savedContent = body;
    deps.setEditorContent(body);
    deps.setPrevNoteId(id);
    clearTitleWarning();
    deps.navigate(`/note/${encodeURIComponent(id)}`);
  }

  function cancelAndClear(): void {
    if (saveTimeout !== null) {
      clearTimeout(saveTimeout);
      saveTimeout = null;
    }
    clearTitleWarning();
    originalId = null;
    content = '';
    savedContent = '';
    savedTitle = '';
    deps.navigate('/');
  }

  function setPrevNoteId(id: string): void {
    deps.setPrevNoteId(id);
  }

  return {
    get title() {
      return title;
    },
    set title(v: string) {
      title = v;
    },
    get content() {
      return content;
    },
    get originalId() {
      return originalId;
    },
    get savedTitle() {
      return savedTitle;
    },
    get titleWarning() {
      return titleWarning;
    },
    get loading() {
      return loading;
    },
    get editVersion() {
      return editVersion;
    },
    get lastEditTime() {
      return lastEditTime;
    },
    isSavePending: () => saveTimeout !== null || saveInFlight !== null || saveQueued,
    hasOpenDraftChanges(): boolean {
      const noteId = deps.getNoteId();
      if (!originalId && noteId !== 'new') return false;
      if (saveTimeout !== null || saveInFlight !== null || saveQueued) return true;
      const currentContent = deps.getEditorContent() ?? content;
      return currentContent !== savedContent || title !== savedTitle;
    },
    debouncedSave,
    flushSave,
    loadNote,
    handleTitleInput,
    handleTitleKeydown,
    handleTitleFocus,
    handleTitlePointerDown,
    autoResizeTitleTextarea,
    seedOpenNote,
    cancelAndClear,
    applyExternalContent,
    applyRemoteRename,
    setPrevNoteId,
  };
}
