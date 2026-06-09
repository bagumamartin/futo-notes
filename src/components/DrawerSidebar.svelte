<script lang="ts">
  import { getContext } from 'svelte';
  import { APP_CONTEXT_KEY, type AppContext } from '$lib/appContext.svelte';
  import { isMobile, isDesktop } from '$lib/platform';
  import FolderTreeView from './FolderTreeView.svelte';
  import SidebarTagView from './SidebarTagView.svelte';
  import SidebarImageView from './SidebarImageView.svelte';
  import CreateFolderModal from './CreateFolderModal.svelte';
  import FolderPickerModal from './FolderPickerModal.svelte';
  import ContextMenu, { type MenuItem } from './ContextMenu.svelte';
  import {
    createFolder,
    deleteFolder,
    renameOrMoveFolder,
    clearDragHoverExpanded,
    refreshEmptyFolders,
    getEmptyFolders,
  } from '$lib/folders.svelte';
  import { moveNote, moveNotesUnderPrefix, deleteNote, getAllNotes } from '$lib/notes.svelte';
  import { idLeaf } from '$lib/platform/pathSafety';
  import { ask } from '@tauri-apps/plugin-dialog';
  import { invoke } from '@tauri-apps/api/core';
  import { showGlobalToast as showToast } from '$lib/toast';

  const appCtx = getContext<AppContext>(APP_CONTEXT_KEY);

  interface Props {
    drawerOpen: boolean;
    sidebarCollapsed: boolean;
    sidebarWidth: number;
    isDragging: boolean;
    onselect: (id: string, event?: MouseEvent) => void;
    onsearch: () => void;
    onsettings: () => void;
    onnewnote: () => void;
    onnewnoteinfolder?: (folderPath: string) => void;
    onvoicerecord?: () => void;
    ontogglecollapse: (collapsed?: boolean) => void;
    drawerEl?: HTMLElement | undefined;
    sidebarResizing?: boolean;
  }

  let {
    drawerOpen,
    sidebarCollapsed,
    sidebarWidth = $bindable(280),
    isDragging,
    onselect,
    onsearch,
    onsettings,
    onnewnote,
    onnewnoteinfolder,
    onvoicerecord,
    ontogglecollapse,
    drawerEl = $bindable(undefined),
    sidebarResizing = $bindable(false),
  }: Props = $props();

  // ── Folder UI state ──────────────────────────────────────────────────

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
    // Include sibling folders implied by note paths (e.g. parent/Foo/note.md
    // proves "Foo" is a sibling under parent).
    for (const note of getAllNotes()) {
      if (parentPath && !note.id.startsWith(prefix)) continue;
      const rel = parentPath ? note.id.slice(prefix.length) : note.id;
      const slash = rel.indexOf('/');
      if (slash !== -1) {
        result.add(rel.slice(0, slash));
      }
    }
    // Include empty folders too — they're real on disk and must collide
    // case-insensitively with attempted siblings.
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
    if (isMobile) {
      items.push({
        label: 'Move folder',
        onclick: () => openMoveFolderPicker(path),
      });
    }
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
    // Wikilinks in every contained note rewrite themselves via the
    // moveNote → updateNote → rewriteWikilinksForRename path during
    // the bulk move.
    await moveNotesUnderPrefix(path, newPath);
    await refreshEmptyFolders(getAllNotes());
    return null;
  }

  function openMoveFolderPicker(path: string): void {
    folderPicker = {
      title: 'Move folder',
      excludePaths: [path],
      onpick: async (target: string) => {
        const tail = idLeaf(path);
        const newPath = target ? `${target}/${tail}` : tail;
        if (newPath === path) {
          folderPicker = null;
          return;
        }
        const siblings = collectSiblings(target);
        const result = await renameOrMoveFolder(path, newPath, siblings);
        if (!result.ok) {
          showToast(result.error ?? 'Failed to move folder');
          folderPicker = null;
          return;
        }
        await moveNotesUnderPrefix(path, newPath);
        await refreshEmptyFolders(getAllNotes());
        folderPicker = null;
        showToast(target ? `Moved to ${target}` : 'Moved to Notes');
      },
    };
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
    // window.confirm doesn't block in Tauri webviews (see AGENTS.md), so
    // we must NOT fall back to it. If `ask` throws (missing dialog
    // capability, etc.), treat as "cancel" — silently destroying user
    // data on a dialog plugin error would be far worse than refusing
    // to act.
    let confirmed = false;
    try {
      confirmed = await ask(
        'Delete this folder? Notes inside it will be moved to the parent folder.',
        { title: 'Delete folder', kind: 'warning' },
      );
    } catch (err) {
      console.warn('[delete-folder] confirmation dialog failed:', err);
      showToast('Unable to show confirmation dialog');
      return;
    }
    if (!confirmed) return;
    // Folder deletion is non-destructive: remove the path segment and
    // keep notes by moving them up to the deleted folder's parent. This
    // turns the sync operation into note moves instead of cascading
    // tombstones across every connected device.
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
    // failed to move out. On mobile fs_delete_folder is a hard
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
    const activeId = appCtx.activeNoteId;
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
    // Same rule as confirmDeleteFolder: never fall back to window.confirm
    // in Tauri webviews. A dialog failure is treated as cancel.
    let confirmed = false;
    try {
      confirmed = await ask(`Delete note "${idLeaf(id)}"?`, {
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
      // Empty-folder reconcile doesn't gate the visible move — fire and
      // forget so the toast/animation don't wait on a full listFolders IPC.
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

  async function handleDropFolderOnFolder(
    folderPath: string,
    targetPath: string,
  ): Promise<void> {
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

  let sidebarView: 'notes' | 'tags' | 'images' = $state(
    (typeof localStorage !== 'undefined' && localStorage.getItem('futo-notes:sidebarView') as 'notes' | 'tags' | 'images') || 'notes'
  );

  function handleBrandClick(): void {
    onselect('__home__');
  }

  // FAB gesture: short tap → new note. Long press + slide onto the mic
  // popover → start a voice recording. The 500 ms timer reveals the popover;
  // setPointerCapture on the FAB keeps subsequent moves/ups bound to it so we
  // can hit-test the mic button's rect even when the finger has slid off the
  // FAB itself.
  let fabRef = $state<HTMLButtonElement | null>(null);
  let voiceBtnRef = $state<HTMLButtonElement | null>(null);
  let voicePopoverVisible = $state(false);
  let voiceHovered = $state(false);
  let fabPointerId: number | null = null;
  let fabLongPressTimer: number | null = null;
  let fabSuppressClick = false;
  const VOICE_HOLD_MS = 500;

  function cleanupFabGesture(): void {
    if (fabLongPressTimer !== null) {
      clearTimeout(fabLongPressTimer);
      fabLongPressTimer = null;
    }
    if (fabPointerId !== null && fabRef) {
      try {
        fabRef.releasePointerCapture(fabPointerId);
      } catch {
        /* pointer may have been released already */
      }
    }
    fabPointerId = null;
    voicePopoverVisible = false;
    voiceHovered = false;
  }

  function isPointOver(el: HTMLElement | null, x: number, y: number): boolean {
    if (!el) return false;
    const r = el.getBoundingClientRect();
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  }

  function handleFabPointerDown(e: PointerEvent): void {
    // Desktop pointer (mouse) keeps the simple click path — no slide gesture.
    if (e.pointerType === 'mouse') return;
    if (fabPointerId !== null) return;
    fabPointerId = e.pointerId;
    try {
      fabRef?.setPointerCapture(e.pointerId);
    } catch {
      /* not all environments support pointer capture; gesture still works */
    }
    fabLongPressTimer = window.setTimeout(() => {
      voicePopoverVisible = true;
      fabLongPressTimer = null;
      // Fire-and-forget: load the Whisper model + JIT Metal kernels while
      // the user is still deciding whether to slide onto the mic. By the
      // time they release + finish talking, the model is warm and the
      // transcribe call returns in well under a second instead of paying a
      // multi-second cold cost. Errors are non-fatal — the real
      // voice_transcribe call also handles loading.
      void invoke('voice_prewarm').catch(() => { /* benign */ });
    }, VOICE_HOLD_MS);
  }

  function handleFabPointerMove(e: PointerEvent): void {
    if (e.pointerId !== fabPointerId) return;
    if (!voicePopoverVisible) return;
    voiceHovered = isPointOver(voiceBtnRef, e.clientX, e.clientY);
  }

  function handleFabPointerUp(e: PointerEvent): void {
    if (e.pointerId !== fabPointerId) return;
    const popoverWasShown = voicePopoverVisible;
    const wantsVoice = popoverWasShown && voiceHovered;
    const longPressFired = fabLongPressTimer === null;
    cleanupFabGesture();

    // Always swallow the synthetic click that follows a touch pointerup,
    // even when we're just falling through to onnewnote — otherwise the
    // click handler would double-fire.
    fabSuppressClick = true;
    window.setTimeout(() => {
      fabSuppressClick = false;
    }, 350);

    if (wantsVoice) {
      onvoicerecord?.();
    } else if (!longPressFired) {
      onnewnote();
    }
    // longPressFired && !wantsVoice → user revealed the popover but
    // released off-target. Dismiss silently.
  }

  function handleFabPointerCancel(e: PointerEvent): void {
    if (e.pointerId !== fabPointerId) return;
    cleanupFabGesture();
  }

  function handleFabClick(): void {
    if (fabSuppressClick) return;
    // Desktop / mouse path. Touch path runs through pointerup.
    onnewnote();
  }

  // Sidebar resize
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
    sidebarWidth = Math.max(180, Math.min(600, resizeStartWidth + (e.clientX - resizeStartX)));
  }

  function handleResizeEnd(): void {
    if (!sidebarResizing) return;
    sidebarResizing = false;
    persistSidebarWidth(sidebarWidth);
  }

  function persistSidebarWidth(width: number): void {
    if (isDesktop) {
      import('$lib/platform/tauri').then(({ saveConfig }) => {
        saveConfig({ sidebarWidth: width });
      });
    } else {
      localStorage.setItem('futo-notes:sidebarWidth', String(width));
    }
  }
</script>

<aside bind:this={drawerEl} class="notes-drawer" aria-hidden={!drawerOpen}>
  <div class="sidebar-header">
    <div class="sidebar-brand">
      <button class="brand-text" onclick={handleBrandClick}>FUTO Notes{#if import.meta.env.DEV}<span class="dev-badge">DEV</span>{/if}</button>
    </div>
    <div class="sidebar-header-actions">
      <button
        class="sidebar-settings-btn"
        aria-label="Settings"
        onclick={onsettings}
      >
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">
          <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/>
          <circle cx="12" cy="12" r="3"/>
        </svg>
      </button>
      {#if !isMobile}
        <button class="sidebar-collapse-btn" aria-label="Collapse sidebar"
          onclick={() => { ontogglecollapse(true); }}>
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">
            <rect x="3" y="3" width="18" height="18" rx="2"/>
            <line x1="9" y1="3" x2="9" y2="21"/>
            <polyline points="15 8 12 12 15 16"/>
          </svg>
        </button>
      {/if}
    </div>
  </div>
  <div class="drawer-search-area">
    <button class="search-button" onclick={onsearch}>
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="11" cy="11" r="8"/>
        <line x1="21" y1="21" x2="16.65" y2="16.65"/>
      </svg>
      Search
    </button>
  </div>
  <div class="sidebar-view-toggle">
    <button class:active={sidebarView === 'notes'} aria-label="Notes view" onclick={() => { sidebarView = 'notes'; localStorage.setItem('futo-notes:sidebarView', 'notes'); }}>
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M14.5 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7.5L14.5 2z"/><polyline points="14 2 14 8 20 8"/>
      </svg>
    </button>
    <button class:active={sidebarView === 'tags'} aria-label="Tags view" onclick={() => { sidebarView = 'tags'; localStorage.setItem('futo-notes:sidebarView', 'tags'); }}>
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M12 2H2v10l9.29 9.29c.94.94 2.48.94 3.42 0l6.58-6.58c.94-.94.94-2.48 0-3.42L12 2Z"/><path d="M7 7h.01"/>
      </svg>
    </button>
    <button class:active={sidebarView === 'images'} aria-label="Images view" onclick={() => { sidebarView = 'images'; localStorage.setItem('futo-notes:sidebarView', 'images'); }}>
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>
      </svg>
    </button>
  </div>
  {#if sidebarView === 'tags'}
    <SidebarTagView
      notes={appCtx.notes}
      selectedId={appCtx.activeNoteId !== 'new' ? appCtx.activeNoteId : null}
      onselect={onselect}
    />
  {:else if sidebarView === 'images'}
    <SidebarImageView />
  {:else}
    <FolderTreeView
      items={appCtx.notes}
      selectedId={appCtx.activeNoteId !== 'new' ? appCtx.activeNoteId : null}
      onselect={onselect}
      {isDragging}
      onfoldercontextmenu={showFolderContextMenu}
      onnotecontextmenu={showNoteContextMenu}
      oncreatefolder={openCreateFolder}
      onrenamefolder={handleRenameFolder}
      {renameRequest}
      ondropnoteonfolder={handleDropNoteOnFolder}
      ondropfolderonfolder={handleDropFolderOnFolder}
      ondropnoteonroot={handleDropNoteOnRoot}
      ondropfolderonroot={handleDropFolderOnRoot}
    />
  {/if}
  <div class="fab-row">
    <div class="fab-with-popover">
      <button
        bind:this={fabRef}
        class="fab"
        aria-label="New note"
        onpointerdown={handleFabPointerDown}
        onpointermove={handleFabPointerMove}
        onpointerup={handleFabPointerUp}
        onpointercancel={handleFabPointerCancel}
        onclick={handleFabClick}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round">
          <line x1="12" y1="5" x2="12" y2="19"/>
          <line x1="5" y1="12" x2="19" y2="12"/>
        </svg>
        New
      </button>
      {#if voicePopoverVisible}
        <div class="voice-popover" aria-hidden="true">
          <button
            bind:this={voiceBtnRef}
            type="button"
            tabindex="-1"
            class="voice-mic-btn"
            class:hovered={voiceHovered}
            aria-label="Record voice note"
          >
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <rect x="9" y="2" width="6" height="13" rx="3"/>
              <path d="M5 11a7 7 0 0 0 14 0"/>
              <line x1="12" y1="19" x2="12" y2="22"/>
            </svg>
          </button>
        </div>
      {/if}
    </div>
    <button
      class="fab fab-folder"
      aria-label="New folder"
      data-testid="new-folder-btn"
      onclick={() => openCreateFolder('')}
    >
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.93a2 2 0 0 1-1.66-.9l-.82-1.2A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>
        <line x1="12" y1="11" x2="12" y2="17"/>
        <line x1="9" y1="14" x2="15" y2="14"/>
      </svg>
    </button>
  </div>
  {#if showCreateFolder}
    <CreateFolderModal
      title={createFolderParent ? `New folder in "${createFolderParent}"` : 'New folder'}
      onsubmit={handleCreateFolderSubmit}
      oncancel={() => (showCreateFolder = false)}
    />
  {/if}
  {#if folderPicker}
    <FolderPickerModal
      title={folderPicker.title}
      notes={appCtx.notes}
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
  {#if !isMobile}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="sidebar-resize-handle"
      onpointerdown={handleResizeStart}
      onpointermove={handleResizeMove}
      onpointerup={handleResizeEnd}
      onpointercancel={handleResizeEnd}
    ></div>
  {/if}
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
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.1), 0 0 0 1px var(--color-border, rgba(0, 0, 0, 0.08));
  }
  :global(.notes-drawer .fab-row > .fab.fab-folder:active) {
    transform: scale(0.96);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.1);
  }
  :global(.notes-shell.desktop-layout .notes-drawer .fab-row) {
    bottom: 16px;
    right: 16px;
  }

  /* Wrap the "+" FAB so the slide-to-record popover can absolute-position
     directly above it without breaking the flex layout of .fab-row. */
  :global(.notes-drawer .fab-row .fab-with-popover) {
    position: relative;
    display: flex;
  }

  :global(.notes-drawer .voice-popover) {
    position: absolute;
    bottom: calc(100% + 14px);
    left: 50%;
    transform: translateX(-50%);
    /* Pointer capture stays on the FAB while the gesture is in progress,
       so the popover never needs to receive its own pointer events. We
       hit-test in JS against its bounding rect. */
    pointer-events: none;
    z-index: 110;
    animation: voice-popover-in 120ms ease-out;
  }

  :global(.notes-drawer .voice-mic-btn) {
    width: 56px;
    height: 56px;
    border-radius: 999px;
    background: var(--color-surface, #f3f4f6);
    color: var(--color-text, #1f2937);
    border: 1px solid var(--color-border, rgba(0, 0, 0, 0.1));
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.18);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: transform 130ms ease, background 130ms ease, color 130ms ease, box-shadow 130ms ease;
  }
  :global(.notes-drawer .voice-mic-btn.hovered) {
    transform: scale(1.18);
    background: #ef4444;
    color: #fff;
    box-shadow: 0 10px 28px rgba(239, 68, 68, 0.5);
  }

  @keyframes voice-popover-in {
    from { opacity: 0; transform: translate(-50%, 6px); }
    to   { opacity: 1; transform: translate(-50%, 0); }
  }
</style>
