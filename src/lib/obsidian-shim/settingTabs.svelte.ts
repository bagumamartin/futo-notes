import type { PluginSettingTab } from './setting';

// Registry of plugin settings tabs. The Plugin Manager UI in
// SettingsScreen.svelte renders each tab's containerEl on demand.

export interface RegisteredSettingTab {
  pluginId: string;
  pluginName: string;
  tab: PluginSettingTab;
}

type Slot = { __futoSettingTabs?: RegisteredSettingTab[] };
const slot = globalThis as unknown as Slot;
if (!slot.__futoSettingTabs) slot.__futoSettingTabs = [];
const tabs = slot.__futoSettingTabs;
let revision = $state(0);
function bump(): void { revision++; }

export function registerSettingTab(pluginId: string, pluginName: string, tab: PluginSettingTab): void {
  unregisterSettingTabsFor(pluginId);
  tabs.push({ pluginId, pluginName, tab });
  bump();
}

export function unregisterSettingTabsFor(pluginId: string): void {
  let changed = false;
  for (let i = tabs.length - 1; i >= 0; i--) {
    if (tabs[i].pluginId === pluginId) { tabs.splice(i, 1); changed = true; }
  }
  if (changed) bump();
}

export function getSettingTabs(): RegisteredSettingTab[] {
  void revision;
  return tabs;
}
