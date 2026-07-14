import { deleteAllNotesFromVault } from '$features/notes/notes.svelte';
import { engineRebuild } from '$features/search/searchEngine';
import { pauseSyncV2, resumeSyncV2, waitForSyncIdleV2 } from '$features/sync/autoSyncV2';
import { disconnectE2ee, stopLiveSync } from '$features/sync/syncServiceE2ee';

export async function resetAllNotes(): Promise<void> {
  pauseSyncV2();
  try {
    await stopLiveSync();
    await waitForSyncIdleV2();
    await disconnectE2ee();
    await deleteAllNotesFromVault();
    void engineRebuild();
  } finally {
    resumeSyncV2();
  }
}
