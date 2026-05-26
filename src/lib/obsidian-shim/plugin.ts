import type { App } from './app';
import type { Editor } from './editor';
import type { PluginSettingTab } from './setting';
import { registerPluginCommand, unregisterPluginCommandsFor } from './pluginCommands.svelte';
import { registerSettingTab, unregisterSettingTabsFor } from './settingTabs.svelte';
import type { Extension } from '@codemirror/state';
import { setPluginEditorExtensions } from './editorExtensions.svelte';

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  minAppVersion?: string;
  description?: string;
  author?: string;
  isDesktopOnly?: boolean;
}

export interface CommandSpec {
  id: string;
  name: string;
  callback?: () => unknown | Promise<unknown>;
  editorCallback?: (editor: Editor) => unknown | Promise<unknown>;
  checkCallback?: (checking: boolean) => boolean | unknown | Promise<unknown>;
  editorCheckCallback?: (checking: boolean, editor: Editor, view: unknown) => boolean | unknown | Promise<unknown>;
  hotkeys?: Array<{ modifiers: string[]; key: string }>;
}

// Plugin base class. Real plugins extend this and override onload/onunload.
export class Plugin {
  app: App;
  manifest: PluginManifest;
  private cleanups: Array<() => void> = [];
  private editorExtensions: Extension[] = [];

  constructor(app: App, manifest: PluginManifest) {
    this.app = app;
    this.manifest = manifest;
  }

  // Lifecycle hooks plugins override.
  async onload(): Promise<void> { /* override */ }
  async onunload(): Promise<void> { /* override */ }

  // Persistence. Plugins call this.loadData() / this.saveData(...) to round-trip
  // JSON-serializable settings. Backed by localStorage keyed on plugin id.
  async loadData(): Promise<unknown> {
    try {
      const raw = localStorage.getItem(`futo-plugin-data:${this.manifest.id}`);
      return raw ? JSON.parse(raw) : null;
    } catch {
      return null;
    }
  }

  async saveData(data: unknown): Promise<void> {
    localStorage.setItem(`futo-plugin-data:${this.manifest.id}`, JSON.stringify(data));
  }

  addCommand(cmd: CommandSpec): CommandSpec {
    registerPluginCommand({
      id: cmd.id,
      pluginId: this.manifest.id,
      name: cmd.name,
      callback: cmd.callback,
      editorCallback: cmd.editorCallback,
      checkCallback: cmd.checkCallback,
      editorCheckCallback: cmd.editorCheckCallback,
      hotkeys: cmd.hotkeys,
    });
    return cmd;
  }

  // FUTO has no ribbon. We register the icon as a command-only entry surfaced
  // in the command palette (plan §"Ribbon: omit"). Returns an HTMLElement
  // stub so plugins that decorate `.addClass(...)` on it don't break.
  addRibbonIcon(_iconId: string, title: string, callback: (evt: MouseEvent) => unknown): HTMLElement {
    const cmdId = `ribbon-${title.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`;
    registerPluginCommand({
      id: cmdId,
      pluginId: this.manifest.id,
      name: title,
      callback: () => callback(new MouseEvent('click')),
    });
    const stub = document.createElement('div');
    return stub;
  }

  // Status bar items mount into FUTO's bottom bar. Stubbed for v1 — return a
  // detached element so chainable `.setText(...)` works.
  addStatusBarItem(): HTMLElement {
    return document.createElement('div');
  }

  addSettingTab(tab: PluginSettingTab): void {
    registerSettingTab(this.manifest.id, this.manifest.name, tab);
  }

  registerEvent(ref: { off(): void }): void {
    this.cleanups.push(() => ref.off());
  }

  // Generic cleanup registration. `register(fn)` runs `fn()` on plugin unload.
  // Used by many plugins (Tag Wrangler, Iconize) for ad-hoc teardown logic.
  register(cb: () => unknown): void {
    this.cleanups.push(() => { try { cb(); } catch (e) { console.error(e); } });
  }

  // Component-style child management. Real Obsidian's Plugin extends Component;
  // many plugins call this.addChild(new SomeComponent()) to bind its lifecycle.
  private childComponents: Array<{ unload?: () => unknown }> = [];
  addChild<T extends { load?: () => unknown; unload?: () => unknown }>(c: T): T {
    this.childComponents.push(c);
    try { c.load?.(); } catch (e) { console.error(e); }
    return c;
  }
  removeChild<T extends { unload?: () => unknown }>(c: T): T {
    const i = this.childComponents.indexOf(c);
    if (i >= 0) {
      this.childComponents.splice(i, 1);
      try { c.unload?.(); } catch (e) { console.error(e); }
    }
    return c;
  }
  load(): void { /* Plugin already loaded via constructor + onload */ }
  unload(): void {
    for (const c of this.childComponents.splice(0)) {
      try { c.unload?.(); } catch (e) { console.error(e); }
    }
  }

  registerDomEvent<K extends keyof DocumentEventMap>(
    el: Document | HTMLElement | Window,
    type: K,
    listener: (evt: DocumentEventMap[K]) => unknown,
  ): void {
    el.addEventListener(type as string, listener as EventListener);
    this.cleanups.push(() => el.removeEventListener(type as string, listener as EventListener));
  }

  registerInterval(id: number): number {
    this.cleanups.push(() => window.clearInterval(id));
    return id;
  }

  registerEditorExtension(ext: Extension | Extension[]): void {
    const arr = Array.isArray(ext) ? ext : [ext];
    this.editorExtensions.push(...arr);
    setPluginEditorExtensions(this.manifest.id, this.editorExtensions);
    this.cleanups.push(() => setPluginEditorExtensions(this.manifest.id, []));
  }

  registerMarkdownPostProcessor(_proc: unknown): void {
    /* Phase 4 — post-processor pipeline */
  }

  registerView(_type: string, _viewCreator: unknown): void {
    /* custom views not in v1 */
  }

  registerMarkdownCodeBlockProcessor(_lang: string, _proc: unknown): void {
    /* Phase 4 */
  }

  registerObsidianProtocolHandler(_action: string, _handler: unknown): void {
    /* Obsidian deep-link protocol — FUTO doesn't register an obsidian:// URI */
  }

  // CLI handler is an undocumented method some plugins call to register
  // "obsidian-cli" hooks. Stub for compatibility — no CLI exists in FUTO.
  registerCliHandler(_id: string, _desc: string, _flags: unknown, _handler: unknown): void {}

  // Editor extension registered without the full registerEditorExtension path.
  registerEditorSuggest(_suggest: unknown): void {}

  registerHoverLinkSource(_id: string, _info: unknown): void {}

  // Extension-based file association — plugins like Excalidraw use this.
  registerExtensions(_extensions: string[], _viewType: string): void {}

  // Generic file-type association.
  registerView2(_type: string, _viewCreator: unknown): void {}

  // Called by the loader during disable/uninstall.
  async _teardown(): Promise<void> {
    for (const c of this.cleanups.splice(0)) {
      try { c(); } catch (e) { console.error(e); }
    }
    unregisterPluginCommandsFor(this.manifest.id);
    unregisterSettingTabsFor(this.manifest.id);
    setPluginEditorExtensions(this.manifest.id, []);
    try { await this.onunload(); } catch (e) { console.error(e); }
  }
}
