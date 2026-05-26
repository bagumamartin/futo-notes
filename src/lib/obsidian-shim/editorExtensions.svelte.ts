import type { Extension } from '@codemirror/state';

// Per-plugin editor extension store. MarkdownEditor.svelte holds a CM6
// `Compartment` that reconfigures whenever the combined list changes.
// One Compartment for the union; we recompute on each plugin update.

type Slot = { __futoPluginEditorExts?: Map<string, Extension[]> };
const slot = globalThis as unknown as Slot;
if (!slot.__futoPluginEditorExts) slot.__futoPluginEditorExts = new Map();
const perPlugin = slot.__futoPluginEditorExts;
let revision = $state(0);
function bump(): void { revision++; }

export function setPluginEditorExtensions(pluginId: string, exts: Extension[]): void {
  if (exts.length === 0) perPlugin.delete(pluginId);
  else perPlugin.set(pluginId, exts);
  bump();
}

export function getAllPluginEditorExtensions(): Extension[] {
  void revision;
  const out: Extension[] = [];
  for (const exts of perPlugin.values()) out.push(...exts);
  return out;
}

// Used by MarkdownEditor.svelte's $effect to know when to reconfigure.
export function getPluginEditorExtensionsVersion(): number {
  return revision;
}
