// Runtime command registry. Plugin.addCommand() registers here; the command
// palette reads from getPluginCommands(). Reactive so the palette refreshes
// when plugins enable/disable.

import type { Editor } from './editor';

export interface PluginCommand {
  id: string;
  pluginId: string;
  name: string;
  callback?: () => unknown | Promise<unknown>;
  editorCallback?: (editor: Editor) => unknown | Promise<unknown>;
  // checkCallback(checking: boolean):
  //   - checking=true: return true iff the command can run right now.
  //   - checking=false: perform the action.
  // Homepage's "Set to active file" uses this.
  checkCallback?: (checking: boolean) => boolean | unknown | Promise<unknown>;
  // editorCheckCallback(checking: boolean, editor: Editor, view: MarkdownView):
  //   - checking=true: return true iff the command can run on this editor.
  //   - checking=false: perform the action.
  // Advanced Tables uses this for `format-table`, `insert-column`, etc.
  editorCheckCallback?: (checking: boolean, editor: Editor, view: unknown) => boolean | unknown | Promise<unknown>;
  hotkeys?: Array<{ modifiers: string[]; key: string }>;
}

// HMR-resilient: share a single Map across every module-duplicate Vite may
// produce. $state can't be in a conditional, so we use a plain map and bump
// a Svelte reactivity tag whenever it changes.
type Slot = { __futoPluginCommands?: Map<string, PluginCommand> };
const slot = globalThis as unknown as Slot;
if (!slot.__futoPluginCommands) slot.__futoPluginCommands = new Map();
const commands = slot.__futoPluginCommands;
let revision = $state(0);
function bump(): void { revision++; }

async function mirrorToAppCommands(): Promise<void> {
  const { getApp } = await import('./app');
  const app = getApp();
  app.commands.commands = {};
  for (const [qualified, cmd] of commands) {
    app.commands.commands[qualified] = {
      id: qualified,
      name: cmd.name,
      callback: cmd.callback,
      editorCallback: cmd.editorCallback as ((e: unknown) => unknown) | undefined,
    };
  }
}

export function registerPluginCommand(cmd: PluginCommand): void {
  commands.set(`${cmd.pluginId}:${cmd.id}`, cmd);
  bump();
  void mirrorToAppCommands();
}

export function unregisterPluginCommandsFor(pluginId: string): void {
  let changed = false;
  for (const key of [...commands.keys()]) {
    if (key.startsWith(`${pluginId}:`)) { commands.delete(key); changed = true; }
  }
  if (changed) { bump(); void mirrorToAppCommands(); }
}

export function getPluginCommands(): PluginCommand[] {
  void revision; // read so Svelte tracks the dependency
  return [...commands.values()];
}

export function runPluginCommand(qualifiedId: string): boolean {
  const cmd = commands.get(qualifiedId);
  if (!cmd) return false;
  Promise.resolve(invoke(cmd)).catch((err) => console.error('[obsidian-shim] command failed', err));
  return true;
}

async function invoke(cmd: PluginCommand): Promise<void> {
  if (cmd.editorCallback) {
    const { Editor, getActiveEditorView } = await import('./editor');
    const view = getActiveEditorView();
    if (!view) {
      console.warn(`[obsidian-shim] command "${cmd.name}" needs an active editor`);
      return;
    }
    await cmd.editorCallback(new Editor(view));
  } else if (cmd.editorCheckCallback) {
    const { Editor, getActiveEditorView } = await import('./editor');
    const view = getActiveEditorView();
    if (!view) {
      console.warn(`[obsidian-shim] command "${cmd.name}" needs an active editor`);
      return;
    }
    const editor = new Editor(view);
    // Synthesize a minimal MarkdownView for the second argument.
    const ws = (await import('./app')).getApp().workspace;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const mdView = ws.getActiveViewOfType((await import('./workspace')).MarkdownView as any);
    const canRun = cmd.editorCheckCallback(true, editor, mdView);
    if (canRun === true || canRun === undefined || canRun === null) {
      await cmd.editorCheckCallback(false, editor, mdView);
    }
  } else if (cmd.checkCallback) {
    // First call with checking=true to see if it's available; then call again
    // with checking=false to actually execute.
    const canRun = cmd.checkCallback(true);
    if (canRun === true) {
      await cmd.checkCallback(false);
    } else if (canRun !== false) {
      // Some plugins return a thenable/value to mean "yes, and here is the
      // result" instead of strict true/false. Fall through to call again.
      await cmd.checkCallback(false);
    }
  } else if (cmd.callback) {
    await cmd.callback();
  }
}
