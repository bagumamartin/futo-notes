import { Vault } from './vault';
import { Workspace } from './workspace';
import { MetadataCache } from './metadataCache';

// Singleton App. Plugins receive this via `this.app` from the Plugin base.

export class App {
  vault: Vault;
  workspace: Workspace;
  metadataCache: MetadataCache;
  // `fileManager` and `keymap` are accessed by some plugins; minimal stubs.
  fileManager = {
    async renameFile(file: { path: string }, newPath: string): Promise<void> {
      const { Vault } = await import('./vault');
      const v = new Vault();
      // Build a TFile-ish on the fly
      const f = v.getFileByPath(file.path);
      if (f) await v.rename(f, newPath);
    },
    generateMarkdownLink(file: { basename: string }, _sourcePath: string, _subpath?: string, alias?: string): string {
      return alias ? `[[${file.basename}|${alias}]]` : `[[${file.basename}]]`;
    },
    getNewFileParent(_sourcePath: string): { path: string } {
      return { path: '' };
    },
  };
  keymap = {
    pushScope(_scope: unknown): void { /* stub */ },
    popScope(_scope: unknown): void { /* stub */ },
  };
  scope = {
    register(_modifiers: string[], _key: string | null, _fn: () => unknown): { off: () => void } {
      return { off: () => {} };
    },
  };
  // Plugins registry — some plugins call `app.plugins.getPlugin(id)` to detect
  // sibling plugins (e.g. Homepage looks for "periodic-notes"). Returning null
  // for unknown ids is the correct "not installed" behavior.
  plugins = {
    getPlugin(_id: string): null { return null; },
    plugins: {} as Record<string, unknown>,
    enabledPlugins: new Set<string>(),
  };
  // Internal-plugins probe (daily notes, file explorer, etc.). FUTO has no
  // equivalents; report all disabled.
  internalPlugins = {
    getPluginById(_id: string): null { return null; },
    plugins: {} as Record<string, unknown>,
    getEnabledPluginById(_id: string): null { return null; },
  };
  // `app.commands` — Obsidian's global command registry. Editing Toolbar
  // reads `.commands` to populate its button picker. We re-expose the plugin
  // command map keyed by `pluginId:cmdId` and offer the same shape Obsidian
  // does (name, id, callback) for each entry.
  commands = {
    commands: {} as Record<string, { id: string; name: string; callback?: () => unknown; editorCallback?: (e: unknown) => unknown }>,
    executeCommandById: (id: string): boolean => {
      // Lazy import to avoid circular deps.
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const m = (globalThis as any).__futoPluginCommands as Map<string, unknown> | undefined;
      if (!m) return false;
      return Boolean(m.get(id));
    },
    findCommand: (id: string) => this.commands.commands[id] ?? null,
    listCommands: () => Object.values(this.commands.commands),
  };

  constructor() {
    this.vault = new Vault();
    this.workspace = new Workspace();
    this.metadataCache = new MetadataCache();
  }
}

let _app: App | null = null;

export function getApp(): App {
  if (!_app) _app = new App();
  return _app;
}
