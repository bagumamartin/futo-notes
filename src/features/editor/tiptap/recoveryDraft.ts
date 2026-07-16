import type { JSONContent } from '@tiptap/core';

export interface TiptapRecoveryDraft {
  noteId: string;
  source: string;
  document: JSONContent;
  plainText: string;
  updatedAt: number;
}

const RECOVERY_PREFIX = 'futo-notes:tiptap-recovery:';
const RECOVERY_DATABASE = 'futo-notes-tiptap-recovery';
const RECOVERY_STORE = 'drafts';

export type RecoveryWriteResult = { ok: true } | { ok: false; error: unknown };

function sourceKey(noteId: string, source: string): string {
  const identity = `${noteId}\0${source}`;
  let hash = 0x811c9dc5;
  for (let index = 0; index < identity.length; index += 1) {
    hash ^= identity.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return `${RECOVERY_PREFIX}${(hash >>> 0).toString(16)}`;
}

interface IndexedRecoveryDraft {
  key: string;
  draft: TiptapRecoveryDraft;
}

export interface RecoveryAppDataStorage {
  readAppData(path: string): Promise<string | null>;
  writeAppData(path: string, content: string): Promise<void>;
  deleteAppData(path: string): Promise<void>;
}

function appDataPath(noteId: string, source: string): string {
  return `.${sourceKey(noteId, source).replace(RECOVERY_PREFIX, 'tiptap-recovery-')}.json`;
}

function openRecoveryDatabase(factory: IDBFactory): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = factory.open(RECOVERY_DATABASE, 1);
    request.onupgradeneeded = () => {
      if (!request.result.objectStoreNames.contains(RECOVERY_STORE)) {
        request.result.createObjectStore(RECOVERY_STORE, { keyPath: 'key' });
      }
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error('Could not open recovery storage'));
  });
}

async function withRecoveryStore<T>(
  factory: IDBFactory,
  mode: IDBTransactionMode,
  action: (store: IDBObjectStore) => IDBRequest<T>,
): Promise<T> {
  const database = await openRecoveryDatabase(factory);
  try {
    return await new Promise<T>((resolve, reject) => {
      const transaction = database.transaction(RECOVERY_STORE, mode);
      const request = action(transaction.objectStore(RECOVERY_STORE));
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error ?? new Error('Recovery storage request failed'));
      transaction.onabort = () =>
        reject(transaction.error ?? new Error('Recovery storage transaction aborted'));
    });
  } finally {
    database.close();
  }
}

export function saveRecoveryDraft(
  storage: Pick<Storage, 'setItem'>,
  draft: TiptapRecoveryDraft,
): RecoveryWriteResult {
  try {
    storage.setItem(sourceKey(draft.noteId, draft.source), JSON.stringify(draft));
    return { ok: true };
  } catch (error) {
    return { ok: false, error };
  }
}

export function loadRecoveryDraft(
  storage: Pick<Storage, 'getItem'>,
  noteId: string,
  source: string,
): TiptapRecoveryDraft | null {
  const raw = storage.getItem(sourceKey(noteId, source));
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as TiptapRecoveryDraft;
    if (
      parsed.noteId !== noteId ||
      parsed.source !== source ||
      !parsed.document ||
      typeof parsed.plainText !== 'string'
    ) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export function clearRecoveryDraft(
  storage: Pick<Storage, 'removeItem'>,
  noteId: string,
  source: string,
): void {
  storage.removeItem(sourceKey(noteId, source));
}

export function moveRecoveryDraft(
  storage: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>,
  previousNoteId: string,
  nextNoteId: string,
  source: string,
): RecoveryWriteResult {
  if (previousNoteId === nextNoteId) return { ok: true };
  const draft = loadRecoveryDraft(storage, previousNoteId, source);
  if (!draft) return { ok: true };
  const result = saveRecoveryDraft(storage, { ...draft, noteId: nextNoteId });
  if (!result.ok) return result;
  clearRecoveryDraft(storage, previousNoteId, source);
  return { ok: true };
}

export async function saveRecoveryDraftDurably(
  storage: Pick<Storage, 'setItem'>,
  factory: IDBFactory | undefined,
  draft: TiptapRecoveryDraft,
  appData?: RecoveryAppDataStorage,
): Promise<RecoveryWriteResult & { location?: 'localStorage' | 'indexedDB' | 'appData' }> {
  const local = saveRecoveryDraft(storage, draft);
  let fallback: RecoveryWriteResult & { location?: 'localStorage' | 'indexedDB' } = local.ok
    ? { ok: true, location: 'localStorage' }
    : local;
  if (!local.ok && factory) {
    try {
      const record: IndexedRecoveryDraft = {
        key: sourceKey(draft.noteId, draft.source),
        draft,
      };
      await withRecoveryStore(factory, 'readwrite', (store) => store.put(record));
      fallback = { ok: true, location: 'indexedDB' };
    } catch (error) {
      fallback = { ok: false, error };
    }
  }

  if (!appData) return fallback;
  try {
    await appData.writeAppData(appDataPath(draft.noteId, draft.source), JSON.stringify(draft));
    return { ok: true, location: 'appData' };
  } catch (error) {
    // Tauri process recovery depends on app-data, so a WebView-only success is
    // not sufficient to claim the draft is crash-safe.
    return { ok: false, error };
  }
}

export async function loadRecoveryDraftDurably(
  storage: Pick<Storage, 'getItem'>,
  factory: IDBFactory | undefined,
  noteId: string,
  source: string,
  appData?: RecoveryAppDataStorage,
): Promise<TiptapRecoveryDraft | null> {
  const local = loadRecoveryDraft(storage, noteId, source);
  if (local) return local;

  if (appData) {
    try {
      const raw = await appData.readAppData(appDataPath(noteId, source));
      if (raw) {
        const draft = JSON.parse(raw) as TiptapRecoveryDraft;
        if (
          draft.noteId === noteId &&
          draft.source === source &&
          draft.document &&
          typeof draft.plainText === 'string'
        ) {
          return draft;
        }
      }
    } catch {
      // Fall through to the WebView database.
    }
  }

  if (!factory) return null;
  try {
    const record = await withRecoveryStore<IndexedRecoveryDraft | undefined>(
      factory,
      'readonly',
      (store) => store.get(sourceKey(noteId, source)),
    );
    const draft = record?.draft;
    return draft &&
      draft.noteId === noteId &&
      draft.source === source &&
      draft.document &&
      typeof draft.plainText === 'string'
      ? draft
      : null;
  } catch {
    return null;
  }
}

export async function clearRecoveryDraftDurably(
  storage: Pick<Storage, 'removeItem'>,
  factory: IDBFactory | undefined,
  noteId: string,
  source: string,
  appData?: RecoveryAppDataStorage,
): Promise<void> {
  try {
    clearRecoveryDraft(storage, noteId, source);
  } catch {
    // A blocked localStorage origin must not prevent clearing the fallback.
  }
  if (factory) {
    try {
      await withRecoveryStore(factory, 'readwrite', (store) =>
        store.delete(sourceKey(noteId, source)),
      );
    } catch {
      // Best-effort cleanup; a stale draft is baseline-scoped and cannot attach
      // to different source bytes.
    }
  }
  if (appData) {
    try {
      await appData.deleteAppData(appDataPath(noteId, source));
    } catch {
      // Same best-effort cleanup rule as the WebView stores.
    }
  }
}

export async function moveRecoveryDraftDurably(
  storage: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>,
  factory: IDBFactory | undefined,
  previousNoteId: string,
  nextNoteId: string,
  source: string,
  appData?: RecoveryAppDataStorage,
): Promise<RecoveryWriteResult> {
  if (previousNoteId === nextNoteId) return { ok: true };
  const draft = await loadRecoveryDraftDurably(storage, factory, previousNoteId, source, appData);
  if (!draft) return { ok: true };
  const result = await saveRecoveryDraftDurably(
    storage,
    factory,
    {
      ...draft,
      noteId: nextNoteId,
    },
    appData,
  );
  if (!result.ok) return result;
  await clearRecoveryDraftDurably(storage, factory, previousNoteId, source, appData);
  return { ok: true };
}
