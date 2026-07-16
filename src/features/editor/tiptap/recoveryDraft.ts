import type { JSONContent } from '@tiptap/core';

export interface TiptapRecoveryDraft {
  noteId: string;
  source: string;
  document: JSONContent;
  plainText: string;
  updatedAt: number;
}

const RECOVERY_PREFIX = 'futo-notes:tiptap-recovery:';

function sourceKey(noteId: string, source: string): string {
  const identity = `${noteId}\0${source}`;
  let hash = 0x811c9dc5;
  for (let index = 0; index < identity.length; index += 1) {
    hash ^= identity.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return `${RECOVERY_PREFIX}${(hash >>> 0).toString(16)}`;
}

export function saveRecoveryDraft(
  storage: Pick<Storage, 'setItem'>,
  draft: TiptapRecoveryDraft,
): void {
  storage.setItem(sourceKey(draft.noteId, draft.source), JSON.stringify(draft));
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
