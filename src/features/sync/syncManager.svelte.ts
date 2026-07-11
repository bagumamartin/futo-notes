import { listen } from '@tauri-apps/api/event';
import { isTauri } from '$lib/platform';
import { writeSuppressor as sharedWriteSuppressor, type WriteSuppressor } from './writeSuppression';
import type { WatcherBatch } from './watcherBatch';
import { createSyncCoordinator, type SyncCoordinator } from './syncCoordinator';
import type { FileChangeEvent } from '$lib/platform/types';
import type { SyncSummary } from './syncServiceE2ee';
import {
  readNote,
  noteExists,
  getNoteById,
  refreshNotesFromStorage,
} from '$features/notes/notes.svelte';
import { startAutoSyncV2, stopAutoSyncV2, notifySavedV2, type SyncTrigger } from './autoSyncV2';
import { updateAppState } from '$shared/state/appState';
import { engineNotify } from '$features/search/searchEngine';
import { createExternalChangeCoordinator } from './createExternalChangeCoordinator';

export interface SyncManagerDeps {
  getOriginalId: () => string | null;
  getEditVersion: () => number;
  isSavePending: () => boolean;
  hasOpenDraftChanges: () => boolean;
  getLastEditTime: () => number;
  applyExternalContent: (content: string) => void;
  applyRemoteRename: (newId: string, newTitle: string) => void;
  cancelAndClear: () => void;
  flushSave: () => Promise<void>;
  seedOpenNote?: (id: string, body: string) => void;

  getEditorContent: () => string | undefined;
  isComposing: () => boolean;
  isEditorFocused: () => boolean;

  patchGraphNode: (from: string, to: string, title: string) => void;
  clearGraphData: () => void;

  showToast: (message: string) => void;
  navigate: (path: string) => void;
  getNoteId: () => string | null;
  getPrevNoteId: () => string | null | undefined;
  setPrevNoteId: (id: string | null | undefined) => void;
  onAnySyncRename?: (fromId: string, toId: string) => void;
  pruneTabsForDeletedIds?: (goneIds: string[]) => void;
}

export interface SyncManager {
  readonly syncStatusMessage: string;
  readonly syncIndicatorVisible: boolean;
  readonly syncOffline: boolean;
  readonly syncError: boolean;
  readonly syncErrorMessage: string;
  readonly live: boolean;

  readonly writeSuppressor: WriteSuppressor;
  readonly watcherBatch: WatcherBatch;

  enqueueFileChange: (event: FileChangeEvent) => void;

  handleEditorFocusChange: (focused: boolean) => Promise<void>;

  notifySaved: () => void;

  clearSyncError: () => void;

  start: () => () => void;

  handleSyncComplete: (summary: SyncSummary, trigger?: SyncTrigger) => Promise<void>;
  handleFileChange: (event: FileChangeEvent) => Promise<void>;
  handleLiveState: (payload: LiveStatePayload) => void;
}

export interface LiveStatePayload {
  live: boolean;
  status: string;
  message?: string;
}

export type SyncErrorSource = 'sync' | 'stream';

function isCollisionVariantId(sourceId: string, candidateId: string): boolean {
  return candidateId.startsWith(`${sourceId} (`) && /\(\d+\)$/.test(candidateId);
}

export function getSyncErrorMessage(error: unknown): string {
  const msg = error instanceof Error ? error.message : String(error);
  if (error instanceof TypeError && /failed to fetch|load failed|networkerror/i.test(msg)) {
    return "Could not reach server — check the URL and make sure it's running";
  }
  return msg;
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
  if (!collisionRenameTarget) return null;

  return { fromId: originalId, toId: collisionRenameTarget };
}

// eslint-disable-next-line max-lines-per-function -- Sync lifecycle, watcher coordination, and Svelte rune state are intentionally kept together.
export function createSyncManager(deps: SyncManagerDeps): SyncManager {
  let syncStatusMessage = $state('');
  let syncIndicatorVisible = $state(false);
  let syncOffline = $state(false);
  let syncError = $state(false);
  let syncErrorMessage = $state('');
  let live = $state(false);
  let syncErrorSource: SyncErrorSource | null = null;

  function raiseSyncError(message: string, source: SyncErrorSource = 'sync'): void {
    const changed = message !== syncErrorMessage;
    syncError = true;
    syncErrorMessage = message;
    syncErrorSource = source;
    if (changed) deps.showToast(`Sync error: ${message}`);
  }

  function clearSyncError(source?: SyncErrorSource): void {
    if (source && syncErrorSource !== null && syncErrorSource !== source) return;
    syncError = false;
    syncErrorMessage = '';
    syncErrorSource = null;
  }

  const writeSuppressor = sharedWriteSuppressor;

  const notifySaved = () => {
    notifySavedV2();
  };

  const externalChanges = createExternalChangeCoordinator({
    applyExternalContent: deps.applyExternalContent,
    cancelAndClear: deps.cancelAndClear,
    getEditorContent: deps.getEditorContent,
    getOriginalId: deps.getOriginalId,
    hasOpenDraftChanges: deps.hasOpenDraftChanges,
    isEditorFocused: deps.isEditorFocused,
    isSavePending: deps.isSavePending,
    notifySaved,
    showToast: deps.showToast,
    writeSuppressor,
  });
  const watcherBatch = externalChanges.watcherBatch;

  let syncCoord: SyncCoordinator | null = null;

  function handleLiveState(payload: LiveStatePayload): void {
    live = payload.live;
    if (payload.message) {
      raiseSyncError(payload.message, payload.status === 'cycle-error' ? 'sync' : 'stream');
    } else if (payload.live) {
      clearSyncError('stream');
    }
  }

  async function handleSyncComplete(summary: SyncSummary, trigger?: SyncTrigger): Promise<void> {
    if (summary.failureMessage) {
      raiseSyncError(summary.failureMessage);
    } else {
      clearSyncError('sync');
      if (trigger === 'manual') deps.showToast('Sync complete');
    }
    void updateAppState({ lastSyncedAt: Date.now() }).catch((err) => {
      console.warn('Failed to persist lastSyncedAt:', err);
    });
    function applyActiveRename(fromId: string, toId: string): void {
      const meta = getNoteById(toId);
      const newTitle = meta?.title ?? toId;
      deps.applyRemoteRename(toId, newTitle);

      deps.patchGraphNode(fromId, toId, newTitle);

      const currentPath = window.location.hash.slice(1) || '/';
      if (currentPath === `/note/${encodeURIComponent(fromId)}`) {
        deps.setPrevNoteId(toId);
        deps.navigate(`/note/${encodeURIComponent(toId)}`);
      }
    }

    const hasPeerNoteChanges =
      summary.peerUpdatedIds.length > 0 ||
      summary.peerDeletedIds.length > 0 ||
      summary.renamed.length > 0;
    for (const id of summary.updatedIds) writeSuppressor.recordSyncWrite(`${id}.md`);
    for (const id of summary.deletedIds) writeSuppressor.recordSyncWrite(`${id}.md`);
    for (const rename of summary.renamed) {
      writeSuppressor.recordSyncWrite(`${rename.fromId}.md`);
      writeSuppressor.recordSyncWrite(`${rename.toId}.md`);
      writeSuppressor.recordRemoteRename(rename.fromId, rename.toId);
      deps.onAnySyncRename?.(rename.fromId, rename.toId);
      void engineNotify('rename', `${rename.toId}.md`, `${rename.fromId}.md`);
    }
    if (hasPeerNoteChanges) {
      for (const id of summary.peerUpdatedIds) void engineNotify('change', `${id}.md`);
      for (const id of summary.peerDeletedIds) void engineNotify('unlink', `${id}.md`);
      setTimeout(() => void externalChanges.runRescan(), 50);
    }

    const originalId = deps.getOriginalId();

    const activeRename = originalId ? findActiveSyncRename(summary, originalId) : null;
    if (activeRename) {
      applyActiveRename(activeRename.fromId, activeRename.toId);
      if (
        !summary.renamed.some(
          (rename) => rename.fromId === activeRename.fromId && rename.toId === activeRename.toId,
        )
      ) {
        writeSuppressor.recordRemoteRename(activeRename.fromId, activeRename.toId);
        // Collision-inferred renames are absent from summary.renamed, so the
        // normal loop above did not retarget tabs for this move.
        deps.onAnySyncRename?.(activeRename.fromId, activeRename.toId);
      }
    }

    const reconcileOpenNote = async (): Promise<string | null> => {
      const openId = deps.getOriginalId();
      const openDeleted = !!openId && summary.deletedIds.includes(openId);
      const openUpdated = !!openId && summary.updatedIds.includes(openId);
      if (!openId || !(openDeleted || openUpdated)) return null;

      let keptDraftId: string | null = null;
      const closeOrKeepDeletedOpenNote = async (): Promise<void> => {
        if (deps.hasOpenDraftChanges()) {
          keptDraftId = openId;
          deps.showToast('Open note was deleted during sync; keeping local draft');
          await refreshNotesFromStorage();
        } else {
          deps.cancelAndClear();
          deps.showToast('Note was deleted during sync');
        }
      };

      // updatedIds aggregates push and pull, so a deleted id may also appear
      // updated. Ask the filesystem before adopting content into the editor.
      let openNoteGone = false;
      if (openDeleted) {
        try {
          openNoteGone = !(await noteExists(openId));
        } catch {
          openNoteGone = true;
        }
      }
      if (deps.getOriginalId() !== openId) return keptDraftId;

      if (openNoteGone) {
        await closeOrKeepDeletedOpenNote();
        return keptDraftId;
      }

      try {
        const freshContent = await readNote(openId);
        // read_note returns an empty string for a missing file. If this cycle
        // deleted the id, re-check after the read to close the TOCTOU window.
        let vanished = false;
        if (openDeleted && freshContent === '') {
          try {
            vanished = !(await noteExists(openId));
          } catch {
            vanished = true;
          }
        }
        if (deps.getOriginalId() !== openId) return keptDraftId;
        if (vanished) {
          await closeOrKeepDeletedOpenNote();
          return keptDraftId;
        }
        if (freshContent !== deps.getEditorContent()) {
          const editedDuringSync =
            deps.getEditVersion() !== (syncCoord?.getSyncStartEditVersion() ?? 0);
          if (!editedDuringSync && !deps.hasOpenDraftChanges()) {
            if (deps.isEditorFocused()) {
              externalChanges.deferAdopt(openId, freshContent);
            } else {
              deps.applyExternalContent(freshContent);
            }
          }
        }
        const meta = getNoteById(openId);
        if (meta) {
          deps.applyRemoteRename(openId, meta.title);
        }
      } catch {
        if (deps.getOriginalId() !== openId) return keptDraftId;
        deps.showToast('Open note changed during sync; keeping local draft');
      }
      return keptDraftId;
    };

    const keptDeletedDraftId = await reconcileOpenNote();

    // Remove tabs that still point at notes this sync deleted and that are now
    // authoritatively absent. Keep a live/recreated note and the unsaved draft
    // intentionally left open above.
    const pruneCandidates = summary.deletedIds.filter((id) => id !== keptDeletedDraftId);
    const pruneExistence = await Promise.all(
      pruneCandidates.map((id) => noteExists(id).catch(() => true)),
    );
    const goneIds = pruneCandidates.filter((_, index) => !pruneExistence[index]);
    if (goneIds.length > 0) deps.pruneTabsForDeletedIds?.(goneIds);

    const totalChanges =
      summary.updatedIds.length + summary.deletedIds.length + summary.renamed.length;
    if (totalChanges > 20 && !summary.failureMessage) {
      syncCoord?.setStatusWithTimeout('Sync complete', 3000);
    } else {
      syncStatusMessage = '';
    }
  }

  function start(): () => void {
    syncCoord = createSyncCoordinator(
      {
        watcherBatch,
        getEditVersion: () => deps.getEditVersion(),
        isSavePending: () => deps.isSavePending(),
        isComposing: () => deps.isComposing(),
        getLastEditTime: () => deps.getLastEditTime(),
      },
      {
        onStatusMessage: (msg) => {
          syncStatusMessage = msg;
        },
        onIndicatorChange: (visible) => {
          syncIndicatorVisible = visible;
        },
        onOfflineChange: (offline) => {
          syncOffline = offline;
        },
      },
    );
    const coord = syncCoord;
    startAutoSyncV2({
      onSyncComplete: handleSyncComplete,
      onSyncError: (err) => {
        raiseSyncError(getSyncErrorMessage(err));
        console.warn('Auto-sync error:', err);
      },
      flushPendingSave: deps.flushSave,
      shouldDeferSync: coord.shouldDeferSync,
      onOfflineChange: coord.onOfflineChange,
      onSyncStateChange: coord.onSyncStateChange,
    });

    let liveUnlisteners: Array<() => void> = [];
    if (isTauri) {
      void listen('sync:live-synced', (e) => {
        void handleSyncComplete(e.payload as SyncSummary);
      }).then((un) => liveUnlisteners.push(un));
      void listen<LiveStatePayload>('sync:live-state', (e) => handleLiveState(e.payload)).then(
        (un) => liveUnlisteners.push(un),
      );
    }

    return () => {
      stopAutoSyncV2();
      for (const un of liveUnlisteners) un();
      liveUnlisteners = [];
      externalChanges.stop();
      syncCoord?.destroy();
    };
  }

  return {
    get syncStatusMessage() {
      return syncStatusMessage;
    },
    get syncIndicatorVisible() {
      return syncIndicatorVisible;
    },
    get syncOffline() {
      return syncOffline;
    },
    get syncError() {
      return syncError;
    },
    get syncErrorMessage() {
      return syncErrorMessage;
    },
    get live() {
      return live;
    },

    writeSuppressor,
    watcherBatch,

    enqueueFileChange: (event: FileChangeEvent) => watcherBatch.enqueue(event),
    handleEditorFocusChange: externalChanges.handleEditorFocusChange,
    notifySaved,
    clearSyncError,

    start,
    handleSyncComplete,
    handleFileChange: externalChanges.handleFileChange,
    handleLiveState,
  };
}
