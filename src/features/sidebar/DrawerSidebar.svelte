<script lang="ts">
  import type { NotePreview } from '$shared/types/note';
  import { isDesktop } from '$lib/platform';
  import FolderTreeView from '$features/folders/FolderTreeView.svelte';
  import SidebarTagView from './SidebarTagView.svelte';
  import SidebarImageView from './SidebarImageView.svelte';
  import CreateFolderModal from '$features/folders/CreateFolderModal.svelte';
  import FolderPickerModal from '$features/folders/FolderPickerModal.svelte';
  import ContextMenu, { type MenuItem } from './components/ContextMenu.svelte';
  import {
    createFolder,
    validateNewFolderName,
    deleteFolder,
    renameOrMoveFolder,
    clearDragHoverExpanded,
    refreshEmptyFolders,
    getEmptyFolders,
  } from '$features/folders/folders.svelte';
  import {
    moveNote,
    moveNotesUnderPrefix,
    deleteNote,
    getAllNotes,
  } from '$features/notes/notes.svelte';
  import { idLeaf } from '$lib/platform/pathSafety';
  import { confirmDialog } from '$shared/dialogs/confirmDialog';
  import { showGlobalToast as showToast } from '$shared/notifications/toastBus';
  import SidebarCreateActions from './components/SidebarCreateActions.svelte';
  import SidebarHeader from './components/SidebarHeader.svelte';
  import SidebarViewSelector, { type SidebarView } from './components/SidebarViewSelector.svelte';

  interface Props {
    notes: NotePreview[];
    activeNoteId: string | null;
    drawerOpen: boolean;
    sidebarCollapsed: boolean;
    sidebarWidth: number;
    onselect: (id: string, event?: MouseEvent) => void;
    onsearch: () => void;
    onsettings: () => void;
    onnewnote: () => void;
    onnewnoteinfolder?: (folderPath: string) => void;
    oncreatetestnote: () => void;
    ontogglecollapse: (collapsed?: boolean) => void;
    drawerEl?: HTMLElement | undefined;
    sidebarResizing?: boolean;
  }

  let {
    notes,
    activeNoteId,
    drawerOpen,
    sidebarCollapsed,
    sidebarWidth = $bindable(280),
    onselect,
    onsearch,
    onsettings,
    onnewnote,
    onnewnoteinfolder,
    oncreatetestnote,
    ontogglecollapse,
    drawerEl = $bindable(undefined),
    sidebarResizing = $bindable(false),
  }: Props = $props();

  let showCreateFolder = $state(false);
  let createFolderParent = $state(''); // '' = root
  let renameRequest = $state<{ path: string; nonce: number } | null>(null);
  let folderPicker = $state<{
    title: string;
    onpick: (target: string) => void;
    excludePaths: string[];
  } | null>(null);
  let contextMenu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  function openCreateFolder(parent: string): void {
    createFolderParent = parent;
    showCreateFolder = true;
  }

  function requestInlineRename(path: string): void {
    renameRequest = { path, nonce: Date.now() };
  }

  async function handleCreateFolderSubmit(name: string): Promise<string | null> {
    const trimmed = name.trim();
    const siblings = collectSiblings(createFolderParent);
    const result = await createFolder(createFolderParent, trimmed, siblings);
    if (!result.ok) return result.error ?? 'Failed to create folder';
    showCreateFolder = false;
    await refreshEmptyFolders(getAllNotes());
    return null;
  }

  function collectSiblings(parentPath: string): string[] {
    const result = new Set<string>();
    const prefix = parentPath ? `${parentPath}/` : '';
    for (const note of getAllNotes()) {
      if (parentPath && !note.id.startsWith(prefix)) continue;
      const rel = parentPath ? note.id.slice(prefix.length) : note.id;
      const slash = rel.indexOf('/');
      if (slash !== -1) {
        result.add(rel.slice(0, slash));
      }
    }
    for (const folder of getEmptyFolders()) {
      if (parentPath && !folder.startsWith(prefix)) {
        if (folder !== parentPath) continue;
      }
      const rel = parentPath ? folder.slice(prefix.length) : folder;
      if (!rel || rel.startsWith('/')) continue;
      const slash = rel.indexOf('/');
      const name = slash !== -1 ? rel.slice(0, slash) : rel;
      if (name) result.add(name);
    }
    return [...result];
  }

  function showFolderContextMenu(path: string, x: number, y: number): void {
    const items: MenuItem[] = [
      { label: 'New Note', onclick: () => onnewnoteinfolder?.(path) },
      { label: 'New Folder', onclick: () => openCreateFolder(path) },
      {
        label: 'Rename',
        onclick: () => requestInlineRename(path),
      },
    ];
    items.push({
      label: 'Delete',
      destructive: true,
      onclick: () => void confirmDeleteFolder(path),
    });
    contextMenu = { x, y, items };
  }

  function showNoteContextMenu(id: string, x: number, y: number): void {
    const items: MenuItem[] = [
      {
        label: 'Move to folder',
        onclick: () => openMoveNotePicker(id),
      },
      {
        label: 'Delete',
        destructive: true,
        onclick: () => void confirmDeleteNote(id),
      },
    ];
    contextMenu = { x, y, items };
  }

  async function handleRenameFolder(path: string, newName: string): Promise<string | null> {
    const trimmed = newName.trim();
    const components = path.split('/');
    const parent = components.slice(0, -1).join('/');
    const newPath = parent ? `${parent}/${trimmed}` : trimmed;
    if (newPath === path) return null;
    const siblings = collectSiblings(parent).filter((s) => s !== components[components.length - 1]);
    const result = await renameOrMoveFolder(path, newPath, siblings);
    if (!result.ok) return result.error ?? 'Failed to rename';
    await moveNotesUnderPrefix(path, newPath);
    await refreshEmptyFolders(getAllNotes());
    return null;
  }

  function openMoveNotePicker(noteId: string): void {
    folderPicker = {
      title: 'Move to folder',
      excludePaths: [],
      onpick: async (target: string) => {
        const components = noteId.split('/');
        const leaf = components[components.length - 1];
        const newId = target ? `${target}/${leaf}` : leaf;
        if (newId === noteId) {
          folderPicker = null;
          return;
        }
        try {
          await moveNote(noteId, newId);
          await refreshEmptyFolders(getAllNotes());
          showToast(target ? `Moved to ${target}` : 'Moved to Notes');
        } catch (err) {
          showToast((err as Error).message ?? 'Move failed');
        }
        folderPicker = null;
      },
    };
  }

  async function confirmDeleteFolder(path: string): Promise<void> {
    let confirmed = false;
    try {
      confirmed = await confirmDialog(
        'Delete this folder? Notes inside it will be moved to the parent folder.',
        { title: 'Delete folder', kind: 'warning' },
      );
    } catch (err) {
      console.warn('[delete-folder] confirmation dialog failed:', err);
      showToast('Unable to show confirmation dialog');
      return;
    }
    if (!confirmed) return;
    const parent = path.includes('/') ? path.slice(0, path.lastIndexOf('/')) : '';
    const prefix = `${path}/`;
    const noteIds = getAllNotes()
      .filter((n) => n.id.startsWith(prefix))
      .map((n) => n.id);
    const moved = new Map<string, string>();
    const failedIds: string[] = [];
    for (const id of noteIds) {
      const tail = id.slice(prefix.length);
      const target = parent ? `${parent}/${tail}` : tail;
      try {
        const result = await moveNote(id, target);
        moved.set(id, result.id);
      } catch {
        failedIds.push(id);
      }
    }
    // CRITICAL: never call deleteFolder() while notes inside it still
    // failed to move out. On mobile notes_delete_folder is a hard
    // remove_dir_all; on desktop it routes to the system trash. Either
    // way the orphan notes go with it — silent data loss. Bail and
    // surface the partial move to the user.
    if (failedIds.length > 0) {
      await refreshEmptyFolders(getAllNotes());
      showToast(
        `Folder NOT deleted — ${failedIds.length} note${failedIds.length > 1 ? 's' : ''} could not move`,
      );
      return;
    }
    const folderResult = await deleteFolder(path);
    if (!folderResult.ok) {
      showToast(folderResult.error ?? 'Failed to delete folder');
      return;
    }
    await refreshEmptyFolders(getAllNotes());
    const activeId = activeNoteId;
    if (activeId && activeId !== 'new' && activeId.startsWith(prefix)) {
      onselect(moved.get(activeId) ?? '__home__');
    }
    const movedCount = moved.size;
    if (movedCount > 0) {
      showToast(`Folder deleted; moved ${movedCount} note${movedCount > 1 ? 's' : ''}`);
    } else {
      showToast('Folder deleted');
    }
  }

  async function confirmDeleteNote(id: string): Promise<void> {
    let confirmed = false;
    try {
      confirmed = await confirmDialog(`Delete note "${idLeaf(id)}"?`, {
        title: 'Delete note',
        kind: 'warning',
      });
    } catch (err) {
      console.warn('[delete-note] confirmation dialog failed:', err);
      showToast('Unable to show confirmation dialog');
      return;
    }
    if (!confirmed) return;
    try {
      await deleteNote(id);
      showToast('Note deleted');
    } catch (err) {
      showToast((err as Error).message ?? 'Delete failed');
    }
  }

  async function handleDropNoteOnFolder(noteId: string, folderPath: string): Promise<void> {
    const newId = `${folderPath}/${idLeaf(noteId)}`;
    if (newId === noteId) return;
    try {
      await moveNote(noteId, newId);
      void refreshEmptyFolders(getAllNotes());
      showToast(`Moved to ${folderPath}`);
    } catch (err) {
      showToast((err as Error).message ?? 'Move failed');
    } finally {
      clearDragHoverExpanded();
    }
  }

  async function handleDropNoteOnRoot(noteId: string): Promise<void> {
    const leaf = idLeaf(noteId);
    if (noteId === leaf) return;
    try {
      await moveNote(noteId, leaf);
      void refreshEmptyFolders(getAllNotes());
      showToast('Moved to Notes');
    } catch (err) {
      showToast((err as Error).message ?? 'Move failed');
    } finally {
      clearDragHoverExpanded();
    }
  }

  async function handleDropFolderOnFolder(folderPath: string, targetPath: string): Promise<void> {
    if (folderPath === targetPath) return;
    if (targetPath.startsWith(`${folderPath}/`)) return;
    const newPath = `${targetPath}/${idLeaf(folderPath)}`;
    const siblings = collectSiblings(targetPath);
    const result = await renameOrMoveFolder(folderPath, newPath, siblings);
    if (!result.ok) {
      showToast(result.error ?? 'Failed to move folder');
      return;
    }
    await moveNotesUnderPrefix(folderPath, newPath);
    await refreshEmptyFolders(getAllNotes());
    showToast(`Moved to ${targetPath}`);
    clearDragHoverExpanded();
  }

  async function handleDropFolderOnRoot(folderPath: string): Promise<void> {
    const leaf = idLeaf(folderPath);
    if (folderPath === leaf) return;
    const siblings = collectSiblings('');
    const result = await renameOrMoveFolder(folderPath, leaf, siblings);
    if (!result.ok) {
      showToast(result.error ?? 'Failed to move folder');
      return;
    }
    await moveNotesUnderPrefix(folderPath, leaf);
    await refreshEmptyFolders(getAllNotes());
    showToast('Moved to Notes');
    clearDragHoverExpanded();
  }

  let sidebarView: SidebarView = $state(
    (typeof localStorage !== 'undefined' &&
      (localStorage.getItem('futo-notes:sidebarView') as 'notes' | 'tags' | 'images')) ||
      'notes',
  );

  function handleBrandClick(): void {
    onselect('__home__');
  }

  function selectSidebarView(view: SidebarView): void {
    sidebarView = view;
    localStorage.setItem('futo-notes:sidebarView', view);
  }

  let fabPressTimer: number | null = null;
  let ignoreFabClick = false;

  function handleFabTouchStart(): void {
    fabPressTimer = window.setTimeout(() => {
      oncreatetestnote();
      fabPressTimer = null;
    }, 500);
  }

  function handleFabTouchEnd(): void {
    ignoreFabClick = true;
    window.setTimeout(() => {
      ignoreFabClick = false;
    }, 350);
    if (fabPressTimer !== null) {
      clearTimeout(fabPressTimer);
      fabPressTimer = null;
      onnewnote();
    }
  }

  function handleFabTouchCancel(): void {
    ignoreFabClick = true;
    window.setTimeout(() => {
      ignoreFabClick = false;
    }, 350);
    if (fabPressTimer !== null) {
      clearTimeout(fabPressTimer);
      fabPressTimer = null;
    }
  }

  function handleFabClick(): void {
    if (ignoreFabClick) return;
    if (fabPressTimer !== null) return;
    onnewnote();
  }

  let resizeStartX = 0;
  let resizeStartWidth = 0;

  function handleResizeStart(e: PointerEvent): void {
    e.preventDefault();
    sidebarResizing = true;
    resizeStartX = e.clientX;
    resizeStartWidth = sidebarWidth;
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
  }

  function handleResizeMove(e: PointerEvent): void {
    if (!sidebarResizing) return;
    sidebarWidth = Math.max(200, Math.min(600, resizeStartWidth + (e.clientX - resizeStartX)));
  }

  function handleResizeEnd(): void {
    if (!sidebarResizing) return;
    sidebarResizing = false;
    persistSidebarWidth(sidebarWidth);
  }

  function persistSidebarWidth(width: number): void {
    if (isDesktop) {
      import('$lib/platform/tauri').then(({ saveConfig }) => {
        saveConfig({ sidebarWidth: width }).catch((err) => {
          console.warn('Failed to persist sidebar width:', err);
        });
      });
    } else {
      localStorage.setItem('futo-notes:sidebarWidth', String(width));
    }
  }
</script>

<aside bind:this={drawerEl} class="notes-drawer" aria-hidden={!drawerOpen}>
  <SidebarHeader onhome={handleBrandClick} {onsettings} oncollapse={() => ontogglecollapse(true)} />
  <div class="drawer-search-area">
    <button class="search-button" onclick={onsearch}>
      <svg
        width="15"
        height="15"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <circle cx="11" cy="11" r="8" />
        <line x1="21" y1="21" x2="16.65" y2="16.65" />
      </svg>
      Search
    </button>
  </div>
  <SidebarViewSelector selected={sidebarView} onselect={selectSidebarView} />
  {#if sidebarView === 'tags'}
    <SidebarTagView {notes} selectedId={activeNoteId !== 'new' ? activeNoteId : null} {onselect} />
  {:else if sidebarView === 'images'}
    <SidebarImageView />
  {:else}
    <FolderTreeView
      items={notes}
      selectedId={activeNoteId !== 'new' ? activeNoteId : null}
      {onselect}
      onfoldercontextmenu={showFolderContextMenu}
      onnotecontextmenu={showNoteContextMenu}
      onrenamefolder={handleRenameFolder}
      {renameRequest}
      ondropnoteonfolder={handleDropNoteOnFolder}
      ondropfolderonfolder={handleDropFolderOnFolder}
      ondropnoteonroot={handleDropNoteOnRoot}
      ondropfolderonroot={handleDropFolderOnRoot}
    />
  {/if}
  <SidebarCreateActions
    onclicknewnote={handleFabClick}
    onclicknewfolder={() => openCreateFolder('')}
    ontouchstart={handleFabTouchStart}
    ontouchend={handleFabTouchEnd}
    ontouchcancel={handleFabTouchCancel}
  />
  {#if showCreateFolder}
    <CreateFolderModal
      title={createFolderParent ? `New folder in "${createFolderParent}"` : 'New folder'}
      validate={(v) =>
        validateNewFolderName(createFolderParent, v.trim(), collectSiblings(createFolderParent))}
      onsubmit={handleCreateFolderSubmit}
      oncancel={() => (showCreateFolder = false)}
    />
  {/if}
  {#if folderPicker}
    <FolderPickerModal
      title={folderPicker.title}
      {notes}
      excludePaths={folderPicker.excludePaths}
      onpick={folderPicker.onpick}
      oncancel={() => (folderPicker = null)}
    />
  {/if}
  {#if contextMenu}
    <ContextMenu
      x={contextMenu.x}
      y={contextMenu.y}
      items={contextMenu.items}
      onclose={() => (contextMenu = null)}
    />
  {/if}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="sidebar-resize-handle"
    onpointerdown={handleResizeStart}
    onpointermove={handleResizeMove}
    onpointerup={handleResizeEnd}
    onpointercancel={handleResizeEnd}
  ></div>
</aside>

<style>
  /* The "+" New note button and the new-folder button share the same row at
     the bottom of the sidebar. The folder button uses a neutral light-gray
     background with a dark-gray folder-plus icon (per spec § UI/Add-folder
     button). It sits to the right of the New button at the same height. */
  :global(.notes-drawer .fab-row) {
    position: absolute;
    bottom: max(16px, calc(16px + env(safe-area-inset-bottom)));
    right: max(16px, calc(16px + env(safe-area-inset-right)));
    display: flex;
    align-items: center;
    gap: 10px;
    z-index: 100;
  }
  :global(.notes-drawer .fab-row > .fab) {
    position: static;
    bottom: auto;
    right: auto;
  }
  :global(.notes-drawer .fab-row > .fab.fab-folder) {
    width: 48px;
    padding: 0;
    background: var(--color-surface, rgba(0, 0, 0, 0.06));
    color: var(--color-muted, #555);
    box-shadow:
      0 1px 4px rgba(0, 0, 0, 0.1),
      0 0 0 1px var(--color-border, rgba(0, 0, 0, 0.08));
  }
  :global(.notes-drawer .fab-row > .fab.fab-folder:active) {
    transform: scale(0.96);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.1);
  }
  :global(.notes-shell.desktop-layout .notes-drawer .fab-row) {
    bottom: 16px;
    right: 16px;
  }
</style>
