import {
  getNoteById,
  noteExists,
  readNote,
  refreshNotesFromStorage,
} from '$features/notes/notes.svelte';
import { engineNotify } from '$features/search/searchEngine';
import { updateAppState } from '$shared/state/appState';

import type { SyncTrigger } from './autoSyncV2';
import type { createExternalChangeCoordinator } from './createExternalChangeCoordinator';
import type { SyncSummary } from './syncServiceE2ee';
import type { WriteSuppressor } from './writeSuppression';

type ExternalChangeCoordinator = Pick<
  ReturnType<typeof createExternalChangeCoordinator>,
  'deferAdopt' | 'runRescan'
>;

interface SyncCompletionDependencies {
  applyExternalContent: (content: string) => void;
  applyRemoteRename: (newId: string, newTitle: string) => void;
  cancelAndClear: () => void;
  getEditVersion: () => number;
  getEditorContent: () => string | undefined;
  getOriginalId: () => string | null;
  hasOpenDraftChanges: () => boolean;
  isEditorFocused: () => boolean;
  navigate: (path: string) => void;
  onAnySyncRename?: (fromId: string, toId: string) => void;
  patchGraphNode: (from: string, to: string, title: string) => void;
  pruneTabsForDeletedIds?: (goneIds: string[]) => void;
  setPrevNoteId: (id: string | null | undefined) => void;
  showToast: (message: string) => void;
}

interface SyncCompletionOptions {
  clearSyncError: () => void;
  dependencies: SyncCompletionDependencies;
  externalChanges: ExternalChangeCoordinator;
  getSyncStartEditVersion: () => number;
  raiseSyncError: (message: string) => void;
  setCompletionStatus: (message: string, durationMs: number) => void;
  setSyncStatusMessage: (message: string) => void;
  writeSuppressor: WriteSuppressor;
}

function isCollisionVariantId(sourceId: string, candidateId: string): boolean {
  return candidateId.startsWith(`${sourceId} (`) && /\(\d+\)$/.test(candidateId);
}

export function findActiveSyncRename(
  summary: Pick<SyncSummary, 'updatedIds' | 'deletedIds' | 'renamed'>,
  originalId: string,
  recentRenameTarget?: string | null,
): { fromId: string; toId: string } | null {
  const explicitRename = summary.renamed.find((rename) => rename.fromId === originalId);
  if (explicitRename) return explicitRename;
  if (recentRenameTarget && recentRenameTarget !== originalId) {
    return { fromId: originalId, toId: recentRenameTarget };
  }
  if (!summary.deletedIds.includes(originalId)) return null;

  const collisionRenameTarget = summary.updatedIds.find((id) =>
    isCollisionVariantId(originalId, id),
  );
  return collisionRenameTarget ? { fromId: originalId, toId: collisionRenameTarget } : null;
}

export function createSyncCompletionReconciler(options: SyncCompletionOptions) {
  const { dependencies, externalChanges, writeSuppressor } = options;

  function applyActiveRename(fromId: string, toId: string): void {
    const newTitle = getNoteById(toId)?.title ?? toId;
    dependencies.applyRemoteRename(toId, newTitle);
    dependencies.patchGraphNode(fromId, toId, newTitle);

    const currentPath = window.location.hash.slice(1) || '/';
    if (currentPath === `/note/${encodeURIComponent(fromId)}`) {
      dependencies.setPrevNoteId(toId);
      dependencies.navigate(`/note/${encodeURIComponent(toId)}`);
    }
  }

  function recordSyncedFiles(summary: SyncSummary): void {
    for (const id of summary.updatedIds) writeSuppressor.recordSyncWrite(`${id}.md`);
    for (const id of summary.deletedIds) writeSuppressor.recordSyncWrite(`${id}.md`);
    for (const rename of summary.renamed) {
      writeSuppressor.recordSyncWrite(`${rename.fromId}.md`);
      writeSuppressor.recordSyncWrite(`${rename.toId}.md`);
      writeSuppressor.recordRemoteRename(rename.fromId, rename.toId);
      dependencies.onAnySyncRename?.(rename.fromId, rename.toId);
      void engineNotify('rename', `${rename.toId}.md`, `${rename.fromId}.md`);
    }
  }

  function reindexPeerChanges(summary: SyncSummary): void {
    const hasPeerNoteChanges =
      summary.peerUpdatedIds.length > 0 ||
      summary.peerDeletedIds.length > 0 ||
      summary.renamed.length > 0;
    if (!hasPeerNoteChanges) return;

    for (const id of summary.peerUpdatedIds) void engineNotify('change', `${id}.md`);
    for (const id of summary.peerDeletedIds) void engineNotify('unlink', `${id}.md`);
    setTimeout(() => void externalChanges.runRescan(), 50);
  }

  function reconcileActiveRename(summary: SyncSummary): void {
    const originalId = dependencies.getOriginalId();
    const activeRename = originalId ? findActiveSyncRename(summary, originalId) : null;
    if (!activeRename) return;

    applyActiveRename(activeRename.fromId, activeRename.toId);
    const wasExplicit = summary.renamed.some(
      (rename) => rename.fromId === activeRename.fromId && rename.toId === activeRename.toId,
    );
    if (!wasExplicit) {
      writeSuppressor.recordRemoteRename(activeRename.fromId, activeRename.toId);
      dependencies.onAnySyncRename?.(activeRename.fromId, activeRename.toId);
    }
  }

  async function reconcileOpenNote(summary: SyncSummary): Promise<string | null> {
    const openId = dependencies.getOriginalId();
    const openDeleted = !!openId && summary.deletedIds.includes(openId);
    const openUpdated = !!openId && summary.updatedIds.includes(openId);
    if (!openId || !(openDeleted || openUpdated)) return null;

    let keptDraftId: string | null = null;
    const closeOrKeepDeletedOpenNote = async (): Promise<void> => {
      if (dependencies.hasOpenDraftChanges()) {
        keptDraftId = openId;
        dependencies.showToast('Open note was deleted during sync; keeping local draft');
        await refreshNotesFromStorage();
      } else {
        dependencies.cancelAndClear();
        dependencies.showToast('Note was deleted during sync');
      }
    };

    let openNoteGone = false;
    if (openDeleted) {
      try {
        openNoteGone = !(await noteExists(openId));
      } catch {
        openNoteGone = true;
      }
    }
    if (dependencies.getOriginalId() !== openId) return keptDraftId;
    if (openNoteGone) {
      await closeOrKeepDeletedOpenNote();
      return keptDraftId;
    }

    try {
      const freshContent = await readNote(openId);
      let vanished = false;
      if (openDeleted && freshContent === '') {
        try {
          vanished = !(await noteExists(openId));
        } catch {
          vanished = true;
        }
      }
      if (dependencies.getOriginalId() !== openId) return keptDraftId;
      if (vanished) {
        await closeOrKeepDeletedOpenNote();
        return keptDraftId;
      }
      if (freshContent !== dependencies.getEditorContent()) {
        const editedDuringSync =
          dependencies.getEditVersion() !== options.getSyncStartEditVersion();
        if (!editedDuringSync && !dependencies.hasOpenDraftChanges()) {
          if (dependencies.isEditorFocused()) {
            externalChanges.deferAdopt(openId, freshContent);
          } else {
            dependencies.applyExternalContent(freshContent);
          }
        }
      }
      const meta = getNoteById(openId);
      if (meta) dependencies.applyRemoteRename(openId, meta.title);
    } catch {
      if (dependencies.getOriginalId() !== openId) return keptDraftId;
      dependencies.showToast('Open note changed during sync; keeping local draft');
    }
    return keptDraftId;
  }

  return async function reconcileSyncCompletion(
    summary: SyncSummary,
    trigger?: SyncTrigger,
  ): Promise<void> {
    if (summary.failureMessage) {
      options.raiseSyncError(summary.failureMessage);
    } else {
      options.clearSyncError();
      if (trigger === 'manual') dependencies.showToast('Sync complete');
    }
    void updateAppState({ lastSyncedAt: Date.now() }).catch((error) => {
      console.warn('Failed to persist lastSyncedAt:', error);
    });

    recordSyncedFiles(summary);
    reindexPeerChanges(summary);
    reconcileActiveRename(summary);
    const keptDeletedDraftId = await reconcileOpenNote(summary);

    const pruneCandidates = summary.deletedIds.filter((id) => id !== keptDeletedDraftId);
    const pruneExistence = await Promise.all(
      pruneCandidates.map((id) => noteExists(id).catch(() => true)),
    );
    const goneIds = pruneCandidates.filter((_, index) => !pruneExistence[index]);
    if (goneIds.length > 0) dependencies.pruneTabsForDeletedIds?.(goneIds);

    const totalChanges =
      summary.updatedIds.length + summary.deletedIds.length + summary.renamed.length;
    if (totalChanges > 20 && !summary.failureMessage) {
      options.setCompletionStatus('Sync complete', 3000);
    } else {
      options.setSyncStatusMessage('');
    }
  };
}
