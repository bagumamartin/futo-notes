<script lang="ts">
  import { hasFileSystem, isDesktop, isTauri, isMac } from '$lib/platform';
  import MarkdownEditor from '$features/editor/MarkdownEditor.svelte';
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let SettingsScreen: any = $state(null);
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let SearchPopup: any = $state(null);
  import { getAllNotes, createNote, deleteNote, moveNote } from '$features/notes/notes.svelte';
  import { sanitizeFilename } from '$lib/rules';
  import type { SyncSummary } from '$features/sync/syncServiceE2ee';
  import { createNoteSession } from '$features/notes/noteSession.svelte';
  import ForYouPage from '$features/notes/ForYouPage.svelte';
  import NoteTagBar from '$features/editor/NoteTagBar.svelte';
  import SyncStatusBar from '$features/sync/SyncStatusBar.svelte';
  import GraphSidebarPanel from '$features/graph/GraphSidebarPanel.svelte';
  import FolderPickerModal from '$features/folders/FolderPickerModal.svelte';
  import DrawerSidebar from '$features/sidebar/DrawerSidebar.svelte';
  import TabsStrip from '$features/tabs/TabsStrip.svelte';
  import DeleteNoteDialog from './components/DeleteNoteDialog.svelte';
  import NoteActionsMenu from './components/NoteActionsMenu.svelte';
  import { createSyncManager } from '$features/sync/syncManager.svelte';
  import { keyboard } from '$features/editor/keyboard.svelte';
  import { navigate, noteIdFromHash } from './router';
  import { tabsStore, type OpenMode } from '$features/tabs/tabsStore.svelte';
  import { onToast } from '$shared/notifications/toastBus';
  import { startNativeShell } from './startNativeShell';
  import { startTabsPersistence } from './startTabsPersistence';

  interface Props {
    noteId: string | null;
  }

  let { noteId }: Props = $props();

  let drawerOpen = $state(true);
  let drawerProgress = $state(1);
  const notes = $derived(hasFileSystem ? getAllNotes() : []);

  let lastIdSignature = '';
  $effect(() => {
    const sig = notes
      .map((n) => n.id)
      .sort()
      .join('\n');
    if (sig === lastIdSignature) return;
    lastIdSignature = sig;
    graphPanel?.clearGraphData();
    editor?.refreshDecorations?.();
  });

  let editor: ReturnType<typeof MarkdownEditor> | null = $state(null);
  let graphPanel: ReturnType<typeof GraphSidebarPanel> | null = $state(null);
  let editorFocused = $state(false);
  let shell: HTMLElement | undefined = $state(undefined);
  let drawer: HTMLElement | undefined = $state(undefined);
  let noteBody: HTMLElement | undefined = $state(undefined);
  let titleTextarea: HTMLTextAreaElement | undefined = $state(undefined);

  let drawerWidth = $state(0);

  let sidebarWidth = $state(280);
  let sidebarCollapsed = $state(false);
  let sidebarResizing = $state(false);

  function toggleSidebar(collapsed?: boolean) {
    sidebarCollapsed = collapsed ?? !sidebarCollapsed;
    localStorage.setItem('futo-notes:sidebarCollapsed', String(sidebarCollapsed));
  }
  let graphSidebarWidth = $state(320);

  let settingsOpen = $state(false);

  let searchOpen = $state(false);

  async function openSearch(): Promise<void> {
    if (!SearchPopup) {
      SearchPopup = (await import('$features/search/SearchPopup.svelte')).default;
    }
    searchOpen = true;
  }

  function openFromEvent(id: string | null, event?: MouseEvent): OpenMode {
    const mode = isDesktop ? tabsStore.modeFromEvent(event) : 'current';
    tabsStore.openNote(id, mode);
    return mode;
  }

  function handleSearchSelect(id: string, event?: MouseEvent): void {
    const mode = openFromEvent(id, event);
    if (mode === 'current') searchOpen = false;
  }

  let noteMenuOpen = $state(false);
  let deleteConfirmOpen = $state(false);

  let graphSidebarOpen = $state(false);
  let graphLoading = $state(false);
  let graphPanelResizing = $state(false);

  let prevNoteId: string | null | undefined = undefined;
  let prevTabId: string | null = null;

  const sync = createSyncManager({
    getOriginalId: () => session.originalId,
    getEditVersion: () => session.editVersion,
    isSavePending: () => session.isSavePending(),
    hasOpenDraftChanges: () => session.hasOpenDraftChanges(),
    getLastEditTime: () => session.lastEditTime,
    applyExternalContent: (content) => session.applyExternalContent(content),
    applyRemoteRename: (newId, newTitle) => session.applyRemoteRename(newId, newTitle),
    cancelAndClear: () => session.cancelAndClear(),
    flushSave: () => session.flushSave(),
    seedOpenNote: (id, body) => session.seedOpenNote(id, body),

    getEditorContent: () => editor?.getContent(),
    isComposing: () => Boolean(editor?.isComposing?.()),
    isEditorFocused: () => editor?.hasFocus?.() ?? false,

    patchGraphNode: (from, to, title) => graphPanel?.patchGraphNode(from, to, title),
    clearGraphData: () => graphPanel?.clearGraphData(),

    showToast,
    navigate: (path) => navigate(path),
    getNoteId: () => noteId,
    getPrevNoteId: () => prevNoteId,
    setPrevNoteId: (id) => {
      prevNoteId = id;
    },
    onAnySyncRename: (fromId, toId) => {
      tabsStore.applyRename(fromId, toId);
    },
    pruneTabsForDeletedIds: (goneIds) => {
      const gone = new Set(goneIds);
      tabsStore.pruneMissingNoteIds((id) => !gone.has(id));
    },
  });

  const session = createNoteSession({
    getEditorContent: () => editor?.getContent(),
    setEditorContent: (text, opts) => editor?.setContent(text, opts),
    focusEditor: () => editor?.focus(),
    focusTitle: () => {
      const attempt = (retries: number) => {
        if (titleTextarea && document.activeElement !== titleTextarea) {
          titleTextarea.focus();
        }
        if (retries > 0) requestAnimationFrame(() => attempt(retries - 1));
      };
      attempt(2);
    },
    getNotes: () => notes,
    patchGraphNode: (from, to, t) => graphPanel?.patchGraphNode(from, to, t),
    showToast,
    notifySaved: () => sync.notifySaved(),
    getNoteBody: () => noteBody,
    getTitleTextarea: () => titleTextarea,
    getNoteId: () => noteId,
    setPrevNoteId: (id) => {
      prevNoteId = id;
    },
    getPendingFolder: () => tabsStore.activeTab.pendingFolder ?? null,
    clearPendingFolder: () => {
      tabsStore.setPendingFolder(tabsStore.activeTabId, null);
    },
    onNoteRenamed: (savedOriginalId, realId) => {
      const oldKey = savedOriginalId ?? 'new';
      const activeTab = tabsStore.activeTab;
      if (activeTab.noteId === oldKey) {
        prevNoteId = realId;
        prevTabId = activeTab.id;
      }
      for (const t of tabsStore.tabs) {
        if (t.noteId === oldKey) {
          tabsStore.replaceTabNoteId(t.id, realId);
        }
      }
    },
    navigate,
  });

  let toastMessage = $state('');
  let toastTimer: number | null = null;

  function showToast(message: string): void {
    if (toastTimer !== null) clearTimeout(toastTimer);
    toastMessage = message;
    toastTimer = window.setTimeout(() => {
      toastMessage = '';
      toastTimer = null;
    }, 3000);
  }

  const unsubToast = onToast(showToast);
  $effect(() => () => unsubToast());

  function updateDrawerMetrics(): void {
    if (drawer) {
      drawerWidth = drawer.getBoundingClientRect().width || 1;
    }
  }

  function editorIsComposing(): boolean {
    return editor?.isComposing?.() ?? false;
  }

  function setDrawerOpen(open: boolean): void {
    drawerOpen = open;
    if (open && !editorIsComposing()) {
      editor?.blur();
    }
    setDrawerProgress(open ? 1 : 0);
    void updateNativeDrawerState(open);
  }

  function setDrawerProgress(progress: number): void {
    drawerProgress = Math.min(1, Math.max(0, progress));
    if (drawerProgress > 0 && !editorIsComposing()) {
      editor?.blur();
    }
  }

  async function updateNativeDrawerState(open: boolean): Promise<void> {
    void open;
  }

  function handleNoteSelect(id: string, event?: MouseEvent): void {
    openFromEvent(id, event);
  }

  function handleDrawerSelect(id: string, event?: MouseEvent): void {
    if (id === '__home__') {
      openFromEvent(null, event);
    } else {
      handleNoteSelect(id, event);
    }
  }

  async function handleOpenSettings(): Promise<void> {
    if (!SettingsScreen) {
      SettingsScreen = (await import('$features/settings/SettingsScreen.svelte')).default;
    }
    settingsOpen = true;
  }

  async function createNewNote(): Promise<void> {
    await session.flushSave();
    tabsStore.openNote('new', 'current');
  }

  async function createNewNoteInFolder(folderPath: string): Promise<void> {
    await session.flushSave();
    const tab = tabsStore.openNote('new', 'current');
    tabsStore.setPendingFolder(tab.id, folderPath);
  }

  async function createTestNote(): Promise<void> {
    if (!hasFileSystem) return;
    const [{ GFM_TEST_CONTENT }, { SCROLL_TEST_NOTES }] = await Promise.all([
      import('$features/editor/gfmTestContent'),
      import('$features/editor/scrollTestNotes'),
    ]);
    await createNote(sanitizeFilename('Markdown test note'), GFM_TEST_CONTENT);
    for (const note of SCROLL_TEST_NOTES) {
      await createNote(sanitizeFilename(note.title), note.content);
    }
  }

  function handleEditorFocusChange(focused: boolean): void {
    if (focused) {
      if (noteId) editorFocused = true;
      void sync.handleEditorFocusChange(true);
      void session.flushSave();
    } else {
      editorFocused = false;
      void sync.handleEditorFocusChange(false);
    }
  }

  function handleNoteBodyFocusIn(event: FocusEvent): void {
    keyboard.refresh();
    const target = event.target as HTMLElement | null;
    if (target?.closest('.cm-editor') && noteId) {
      editorFocused = true;
    }
  }

  function handleNoteBodyClick(event: MouseEvent): void {
    if (!editor) return;
    const target = event.target as HTMLElement;
    if (target.closest('.cm-editor')) return;
    if (target.closest('.note-title-row, .note-tag-bar, a, button, input, textarea, select'))
      return;

    const editorRect = editor.getView()?.dom.getBoundingClientRect();
    if (editorRect && event.clientY > editorRect.bottom) {
      editor.placeCaretAtEnd();
    }
    editor.focus();
  }

  async function handleDeleteNote(): Promise<void> {
    deleteConfirmOpen = false;
    noteMenuOpen = false;
    const idToDelete = session.originalId;
    if (!idToDelete) return;
    session.cancelAndClear();
    await deleteNote(idToDelete);
    sync.notifySaved();
    showToast('Note deleted');
  }

  let movePickerOpen = $state(false);
  let movePickerNoteId = $state<string | null>(null);

  function openMoveCurrentNoteToFolder(): void {
    if (!noteId || noteId === 'new') return;
    movePickerNoteId = noteId;
    movePickerOpen = true;
  }

  async function handleMovePick(target: string): Promise<void> {
    const id = movePickerNoteId;
    movePickerOpen = false;
    movePickerNoteId = null;
    if (!id) return;
    const components = id.split('/');
    const leaf = components[components.length - 1];
    const newId = target ? `${target}/${leaf}` : leaf;
    if (newId === id) return;
    try {
      const result = await moveNote(id, newId);
      if (result.id !== id) {
        tabsStore.applyRename(id, result.id);
      }
      showToast(target ? `Moved to ${target}` : 'Moved to Notes');
    } catch (err) {
      showToast((err as Error).message ?? 'Move failed');
    }
  }

  async function copyNotePath(): Promise<void> {
    if (!noteId || noteId === 'new') return;
    try {
      const [{ getConfig }, { writeText }] = await Promise.all([
        import('$lib/platform/tauri'),
        import('@tauri-apps/plugin-clipboard-manager'),
      ]);
      const cfg = await getConfig();
      const fullPath = `${cfg.notesDir}/${noteId}.md`;
      await writeText(fullPath);
      showToast('Path copied');
    } catch {
      showToast('Failed to copy path');
    }
  }

  function openGraphSidebar(): void {
    graphPanel?.openGraph();
  }

  function closeGraphSidebar(): void {
    graphSidebarOpen = false;
  }

  function handleGraphNavigate(targetNoteId: string, event?: MouseEvent): void {
    openFromEvent(targetNoteId, event);
  }

  function handleWikilinkOpen(title: string, event: MouseEvent): void {
    openFromEvent(title, event);
  }

  function registerBackSwipeHandler(): void {
    const win = window as typeof window & { __toggleNotesDrawer?: () => void };
    win.__toggleNotesDrawer = () => setDrawerOpen(!drawerOpen);
  }

  async function loadNoteAndResetUI(id: string | null): Promise<void> {
    noteMenuOpen = false;
    deleteConfirmOpen = false;
    if (!id) editorFocused = false;
    await session.loadNote(id);
  }

  $effect(() => {
    keyboard.init();
    registerBackSwipeHandler();
    updateDrawerMetrics();

    const cleanupSync = sync.start();
    const cleanupTabs = startTabsPersistence({
      initialNoteId: noteIdFromHash(window.location.hash),
      setSidebarCollapsed: (collapsed) => {
        sidebarCollapsed = collapsed;
      },
      setSidebarWidth: (width) => {
        sidebarWidth = width;
      },
      setGraphSidebarWidth: (width) => {
        graphSidebarWidth = width;
      },
    });

    const cleanupNativeShell = startNativeShell({
      createNote: () => void createNewNote(),
      enqueueFileChange: sync.enqueueFileChange,
      flushSave: session.flushSave,
      toggleSidebar: () => toggleSidebar(),
    });

    function handleGlobalShortcut(e: KeyboardEvent) {
      const mod = isMac ? e.metaKey : e.ctrlKey;

      if (isDesktop) {
        if (e.ctrlKey && !e.shiftKey && e.key === 'PageDown') {
          e.preventDefault();
          tabsStore.nextTab();
          return;
        }
        if (e.ctrlKey && !e.shiftKey && e.key === 'PageUp') {
          e.preventDefault();
          tabsStore.prevTab();
          return;
        }
        if (e.ctrlKey && e.key === 'Tab') {
          e.preventDefault();
          if (e.shiftKey) tabsStore.prevTab();
          else tabsStore.nextTab();
          return;
        }
        if (isMac && e.metaKey && e.altKey && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
          e.preventDefault();
          if (e.key === 'ArrowRight') tabsStore.nextTab();
          else tabsStore.prevTab();
          return;
        }

        if (mod) {
          if (e.key === 't' && !e.shiftKey) {
            e.preventDefault();
            tabsStore.newTab();
            return;
          }
          if (e.key === 'w') {
            e.preventDefault();
            tabsStore.closeActive();
            return;
          }
          if (e.key === 'T' || (e.shiftKey && e.key === 't')) {
            e.preventDefault();
            tabsStore.reopenLastClosed();
            return;
          }
          if (e.key >= '1' && e.key <= '9') {
            e.preventDefault();
            const n = Number(e.key);
            if (n === 9) tabsStore.activateLast();
            else tabsStore.activateByIndex(n - 1);
            return;
          }
        }
      }

      if (!mod) return;
      if (e.key === 'p') {
        e.preventDefault();
        void openSearch();
      } else if (e.key === 'n') {
        e.preventDefault();
        createNewNote();
      }
    }
    window.addEventListener('keydown', handleGlobalShortcut);

    return () => {
      cleanupSync();
      cleanupTabs();
      cleanupNativeShell();
      void session.flushSave();
      window.removeEventListener('keydown', handleGlobalShortcut);
    };
  });

  $effect(() => {
    const currentNoteId = noteId;
    const currentTabId = tabsStore.activeTabId;
    if (prevNoteId === currentNoteId && prevTabId === currentTabId) return;

    if (prevTabId && prevTabId !== currentTabId && editor) {
      const sel = editor.getSelection?.();
      const scroll = noteBody?.scrollTop ?? 0;
      tabsStore.setTabState(
        prevTabId,
        sel ? { scroll, selFrom: sel.from, selTo: sel.to } : undefined,
      );
    }

    const incomingTabId = currentTabId;
    const incomingState = tabsStore.tabs.find((t) => t.id === incomingTabId)?.state;
    const incomingNoteId = currentNoteId;

    prevNoteId = currentNoteId;
    prevTabId = currentTabId;

    void loadNoteAndResetUI(currentNoteId).then(() => {
      if (!incomingState) return;
      if (tabsStore.activeTabId !== incomingTabId) return;
      if (incomingNoteId !== noteId) return;
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (tabsStore.activeTabId !== incomingTabId) return;
          editor?.setSelection?.(incomingState.selFrom, incomingState.selTo);
          if (noteBody) noteBody.scrollTop = incomingState.scroll;
        }),
      );
    });
  });

  const drawerOffset = $derived(drawerProgress * drawerWidth);

  $effect(() => {
    if (!(import.meta.env.DEV || import.meta.env.VITE_INCLUDE_TEST_HOOKS === 'true')) return;
    const win = window as typeof window & {
      __notesShellTest?: {
        handleSyncComplete: (summary: SyncSummary) => Promise<void>;
        handleLiveState: (payload: { live: boolean; status: string; message?: string }) => void;
        handleFileChange: (event: {
          type: 'add' | 'change' | 'unlink';
          filename: string;
        }) => Promise<void>;
        seedOpenNote: (id: string, body: string) => void;
        flushSave: () => Promise<void>;
        typeInEditor: (text: string) => string;
        getState: () => {
          originalId: string | null;
          title: string;
          toastMessage: string;
          hash: string;
          editorContent: string;
          savePending: boolean;
        };
      };
    };
    win.__notesShellTest = {
      handleSyncComplete: sync.handleSyncComplete,
      handleLiveState: sync.handleLiveState,
      handleFileChange: sync.handleFileChange,
      seedOpenNote: (id: string, body: string) => {
        session.seedOpenNote(id, body);
        queueMicrotask(() => editor?.focus());
      },
      flushSave: () => session.flushSave(),
      typeInEditor: (text: string) => {
        const view = editor?.getView();
        if (!view) throw new Error('editor view not ready');
        view.focus();
        const { main } = view.state.selection;
        view.dispatch({
          changes: { from: main.from, to: main.to, insert: text },
          selection: { anchor: main.from + text.length },
          scrollIntoView: true,
          userEvent: 'input.type',
        });
        return view.state.doc.toString();
      },
      getState: () => ({
        originalId: session.originalId,
        title: session.title,
        toastMessage,
        hash: window.location.hash,
        editorContent: editor?.getContent() ?? '',
        savePending: session.isSavePending(),
      }),
    };
    return () => {
      delete win.__notesShellTest;
    };
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  bind:this={shell}
  class="notes-shell desktop-layout"
  class:sidebar-collapsed={sidebarCollapsed}
  class:sidebar-resizing={sidebarResizing}
  class:graph-resizing={graphPanelResizing}
  class:drawer-open={drawerOpen}
  class:graph-sidebar-open={graphSidebarOpen}
  style="--drawer-offset: {drawerOffset}px; --sidebar-width: {sidebarWidth}px; --graph-sidebar-width: {graphSidebarWidth}px; --vv-offset: {keyboard.offsetTop}px"
>
  <!-- Drawer -->
  <DrawerSidebar
    {notes}
    activeNoteId={noteId}
    {drawerOpen}
    {sidebarCollapsed}
    bind:sidebarWidth
    onselect={handleDrawerSelect}
    onsearch={() => {
      void openSearch();
    }}
    onsettings={handleOpenSettings}
    onnewnote={createNewNote}
    onnewnoteinfolder={createNewNoteInFolder}
    oncreatetestnote={createTestNote}
    ontogglecollapse={toggleSidebar}
    bind:drawerEl={drawer}
    bind:sidebarResizing
  />

  <!-- Main content -->
  <div class="note-main">
    {#if noteId}
      <NoteActionsMenu
        {noteId}
        bind:open={noteMenuOpen}
        showNativeActions={isTauri}
        ongraph={openGraphSidebar}
        oncopy={() => void copyNotePath()}
        onmove={openMoveCurrentNoteToFolder}
        ondelete={() => (deleteConfirmOpen = true)}
      />
    {/if}
    {#if !isDesktop && sidebarCollapsed}
      <button
        class="sidebar-expand-btn sidebar-expand-fallback-btn"
        aria-label="Expand sidebar"
        onclick={() => {
          toggleSidebar(false);
        }}
      >
        <svg
          width="20"
          height="20"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.75"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <rect x="3" y="3" width="18" height="18" rx="2" />
          <line x1="9" y1="3" x2="9" y2="21" />
          <polyline points="14 8 17 12 14 16" />
        </svg>
      </button>
    {/if}
    {#if isDesktop}
      <TabsStrip
        {notes}
        {sidebarCollapsed}
        onExpandSidebar={() => {
          toggleSidebar(false);
        }}
      />
    {/if}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div
      class="note-body"
      data-editor-focused={editorFocused ? '' : undefined}
      bind:this={noteBody}
      onclick={handleNoteBodyClick}
      onfocusin={handleNoteBodyFocusIn}
    >
      {#if noteId}
        <div class="note-title-row">
          <textarea
            rows="1"
            class="title-input w-full border-none bg-transparent p-0 focus:outline-none"
            style="font-family: var(--font-serif); font-size: 30px; font-weight: 700; line-height: 1.2; letter-spacing: -0.01em; color: var(--color-text); resize: none; overflow: hidden; min-height: 36px;"
            placeholder="Untitled"
            bind:value={session.title}
            oninput={session.handleTitleInput}
            onkeydown={session.handleTitleKeydown}
            onfocus={session.handleTitleFocus}
            onpointerdown={session.handleTitlePointerDown}
            maxlength={200}
            enterkeyhint="done"
            bind:this={titleTextarea}></textarea>
          {#if session.titleWarning}
            <div class="text-xs pt-0.5" style="color: var(--color-danger)">
              {session.titleWarning}
            </div>
          {/if}
        </div>
        <NoteTagBar
          content={session.content}
          getEditorView={() => editor?.getView() ?? null}
          {notes}
        />
        <div class="editor-container">
          <MarkdownEditor
            bind:this={editor}
            content={session.content}
            onchange={session.debouncedSave}
            onfocuschange={handleEditorFocusChange}
            scrollParent={noteBody ?? null}
            onopenlink={handleWikilinkOpen}
          />
        </div>
      {:else}
        <ForYouPage {notes} onnavigate={(id) => openFromEvent(id)} />
      {/if}
    </div>
    <SyncStatusBar
      statusMessage={sync.syncStatusMessage}
      indicatorVisible={sync.syncIndicatorVisible}
      offline={sync.syncOffline}
      error={sync.syncError}
      errorMessage={sync.syncErrorMessage}
      connected={sync.live}
      onclear={sync.clearSyncError}
    />
  </div>

  <!-- Graph sidebar -->
  <GraphSidebarPanel
    bind:this={graphPanel}
    open={graphSidebarOpen}
    currentNoteId={noteId}
    bind:graphSidebarWidth
    {notes}
    onclose={closeGraphSidebar}
    onnavigate={handleGraphNavigate}
    onopen={() => {
      graphSidebarOpen = true;
    }}
    ontoast={showToast}
    bind:resizing={graphPanelResizing}
    bind:loading={graphLoading}
  />
</div>

{#if settingsOpen && SettingsScreen}
  <SettingsScreen
    onclose={() => {
      settingsOpen = false;
    }}
    syncError={sync.syncError}
    syncErrorMessage={sync.syncErrorMessage}
    {...import.meta.env.DEV ? { simulateSyncSummary: sync.handleSyncComplete } : {}}
  />
{/if}

{#if deleteConfirmOpen}
  <DeleteNoteDialog oncancel={() => (deleteConfirmOpen = false)} onconfirm={handleDeleteNote} />
{/if}

{#if searchOpen && SearchPopup}
  <SearchPopup
    onclose={() => {
      searchOpen = false;
    }}
    onselect={handleSearchSelect}
  />
{/if}

{#if movePickerOpen}
  <FolderPickerModal
    title="Move to folder"
    {notes}
    onpick={handleMovePick}
    oncancel={() => {
      movePickerOpen = false;
      movePickerNoteId = null;
    }}
  />
{/if}

{#if toastMessage}
  <div class="toast">{toastMessage}</div>
{/if}
