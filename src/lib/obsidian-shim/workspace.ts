import { Events } from './events';
import { TFile, noteIdFromPath, tfileFromNoteId } from './tfile';
import { tabsStore } from '../tabsStore.svelte';
import { getAllNotes, getNoteById } from '../notes.svelte';

function getAllNotesForLookup() { return getAllNotes(); }

// Workspace is the heaviest mismatch — Obsidian has split panes / leaves;
// FUTO has tabs with one active note. We pretend each tab is a Leaf, and
// the active tab is the active leaf. `splitActiveLeaf` is a no-op + warn.

// Base View class. Real Obsidian has View < ItemView < FileView < MarkdownView.
// Plugins extend one of these to register custom views. v1 is "class is
// constructible and onload/onunload/onOpen/onClose are called" — we don't
// actually mount the view anywhere because FUTO has no leaf system to host
// them. Plugins relying on custom views (Calendar, Recent Files sidebar)
// won't render their UI but won't crash on load.
export class View {
  app: unknown;
  leaf: WorkspaceLeaf | null = null;
  containerEl: HTMLElement;
  scope = { register(_m: string[], _k: string | null, _f: () => unknown): void {} };

  constructor(leaf?: WorkspaceLeaf | null) {
    this.leaf = leaf ?? null;
    this.containerEl = typeof document !== 'undefined' ? document.createElement('div') : ({} as HTMLElement);
  }
  getViewType(): string { return 'view'; }
  getDisplayText(): string { return ''; }
  getIcon(): string { return 'document'; }
  async onload(): Promise<void> { /* override */ }
  async onunload(): Promise<void> { /* override */ }
  async onOpen(): Promise<void> { /* override */ }
  async onClose(): Promise<void> { /* override */ }
  load(): void { void this.onload(); }
  unload(): void { void this.onunload(); }
}

export class ItemView extends View {
  getViewType(): string { return 'item'; }
}

export class FileView extends ItemView {
  file: TFile | null = null;
  allowNoFile = false;
  getViewType(): string { return 'file'; }
  async onLoadFile(_file: TFile): Promise<void> { /* override */ }
  async onUnloadFile(_file: TFile): Promise<void> { /* override */ }
  canAcceptExtension(_ext: string): boolean { return false; }
}

export class TextFileView extends FileView {
  data = '';
  getViewType(): string { return 'text'; }
  getViewData(): string { return this.data; }
  setViewData(data: string, _clear?: boolean): void { this.data = data; }
  clear(): void { this.data = ''; }
}

export class MarkdownView extends TextFileView {
  // Editor facade is filled in by the active-editor coordinator (editor.ts).
  editor: unknown = null;

  constructor(leafOrFile?: WorkspaceLeaf | TFile | null) {
    // Accept both the Obsidian-style (leaf) constructor and the legacy
    // single-arg form we used earlier for getActiveViewOfType.
    super(leafOrFile instanceof TFile ? null : (leafOrFile ?? null));
    if (leafOrFile instanceof TFile) this.file = leafOrFile;
  }
  getViewType(): string { return 'markdown'; }
  getMode(): 'source' | 'preview' { return 'source'; }
}

export class WorkspaceLeaf {
  view: MarkdownView;
  pinned = false;
  constructor(view: MarkdownView) {
    this.view = view;
  }
  async openFile(file: TFile): Promise<void> {
    tabsStore.openNote(noteIdFromPath(file.path), 'current');
  }
  detach(): void {
    /* no-op */
  }
  getViewState(): unknown {
    return { type: this.view.getViewType() };
  }
  setPinned(pinned: boolean): void { this.pinned = pinned; }
  setViewState(_state: unknown): Promise<void> { return Promise.resolve(); }
  getDisplayText(): string { return this.view.file?.basename ?? ''; }
  getRoot(): unknown { return {}; }
  on(_evt: string, _cb: (...a: unknown[]) => unknown): { off(): void } { return { off: () => {} }; }
}

export class Workspace extends Events {
  rootSplit: unknown = {}; // unused stub

  constructor() {
    super();
    // Bridge FUTO's tabsStore.activeNoteId changes into Obsidian's
    // workspace.on('file-open', file => …) and 'active-leaf-change' events.
    // Polling on a 1s interval — too-fast polling churned Svelte's reactive
    // system and triggered cascading HMR. 1s is fine for Recent Files /
    // Homepage.
    if (typeof window !== 'undefined') {
      let lastNoteId: string | null = tabsStore.activeNoteId;
      const tick = () => {
        const id = tabsStore.activeNoteId;
        if (id !== lastNoteId) {
          lastNoteId = id;
          const file = this.getActiveFile();
          this.trigger('file-open', file);
          this.trigger('active-leaf-change', this.getActiveLeaf());
        }
      };
      setInterval(tick, 1000);
    }
  }

  getActiveFile(): TFile | null {
    const id = tabsStore.activeNoteId;
    if (!id || id === 'new') return null;
    const note = getNoteById(id);
    if (!note) return null;
    return tfileFromNoteId(note.id, note.modificationTime);
  }

  getActiveViewOfType<T>(type: new (...args: unknown[]) => T): T | null {
    // FUTO's only active view is a markdown editor. Accept queries for any
    // class in the View hierarchy (View, ItemView, FileView, TextFileView,
    // MarkdownView) and return the active MarkdownView. Reject anything else.
    const acceptable = new Set<unknown>([View, ItemView, FileView, TextFileView, MarkdownView]);
    if (!acceptable.has(type)) return null;
    const file = this.getActiveFile();
    // Synthesize a leaf so plugins that do `view.leaf.setPinned(false)` etc.
    // don't crash on a null leaf.
    const v = new MarkdownView(file);
    v.leaf = this.getActiveLeaf();
    v.leaf.view = v;
    // Bind containerEl to FUTO's actual editor container so plugins like
    // Editing Toolbar that mount UI into `view.containerEl` appear above
    // the real editor instead of in a detached div.
    if (typeof document !== 'undefined') {
      const real = document.querySelector('.editor-container') as HTMLElement | null;
      if (real) v.containerEl = real;
    }
    return v as unknown as T;
  }

  getLeaf(_newLeaf?: boolean | 'tab' | 'split' | 'window'): WorkspaceLeaf {
    return new WorkspaceLeaf(new MarkdownView(this.getActiveFile()));
  }

  getActiveLeaf(): WorkspaceLeaf {
    return this.getLeaf();
  }

  getMostRecentLeaf(): WorkspaceLeaf {
    return this.getLeaf();
  }

  async openLinkText(linktext: string, _sourcePath: string, _newLeaf?: boolean): Promise<void> {
    // Strip a trailing #heading or ^block fragment Obsidian's linktext supports.
    const head = linktext.replace(/[#^].*$/, '');
    // Try exact id, then a basename match across the vault — same algorithm
    // as MetadataCache.getFirstLinkpathDest but inlined to avoid the import
    // cycle.
    const all = getAllNotesForLookup();
    const exact = all.find((n) => n.id === head);
    if (exact) { tabsStore.openNote(exact.id, 'current'); return; }
    const leaf = head.includes('/') ? (head.split('/').pop() ?? head) : head;
    const byBase = all.find((n) => (n.id.split('/').pop() ?? n.id) === leaf);
    if (byBase) { tabsStore.openNote(byBase.id, 'current'); return; }
    // Fall through to opening literally — caller's responsibility if it doesn't exist.
    tabsStore.openNote(head, 'current');
  }

  setActiveLeaf(_leaf: WorkspaceLeaf, _focus?: boolean | { focus?: boolean }): void {
    // FUTO has one active tab; opening a note via the leaf already activated
    // the tab that hosts it. Nothing extra to do here.
  }

  iterateAllLeaves(cb: (leaf: WorkspaceLeaf) => void): void {
    cb(this.getActiveLeaf());
  }

  iterateRootLeaves(cb: (leaf: WorkspaceLeaf) => void): void {
    cb(this.getActiveLeaf());
  }

  // Layout-ready handshake. Obsidian fires once at app boot; we fire
  // immediately because by the time a plugin can register, the app is up.
  onLayoutReady(cb: () => unknown): void {
    queueMicrotask(() => cb());
  }

  // Stubs for less-common APIs used by some top-25 plugins.
  detachLeavesOfType(_type: string): void {
    /* no-op */
  }
  getLeavesOfType(_type: string): WorkspaceLeaf[] {
    return [];
  }
  revealLeaf(_leaf: WorkspaceLeaf): void {
    /* no-op */
  }
  // Hover popovers on links — Tag Wrangler, Excalidraw, others use it to
  // declare what "kinds" of links they own. v1 stub: no preview popover.
  registerHoverLinkSource(_id: string, _info: { display: string; defaultMod: boolean }): void {}
  // Editor-specific events Obsidian fires through workspace. Plugins listen
  // for them via workspace.on('editor-menu', cb). Events.on inherited from
  // Events handles this; nothing extra needed.
  ensureSideLeaf(_type: string, _side: 'left' | 'right', _options?: unknown): WorkspaceLeaf | null {
    return null;
  }
  getRightLeaf(_split: boolean): WorkspaceLeaf | null { return null; }
  getLeftLeaf(_split: boolean): WorkspaceLeaf | null { return null; }
  changeLayout(_layout: unknown): Promise<void> { return Promise.resolve(); }
  getLayout(): unknown { return {}; }
  setLayout(_layout: unknown): Promise<void> { return Promise.resolve(); }
}
