<script lang="ts">
  import {
    listPlugins,
    enablePlugin,
    disablePlugin,
    uninstallPlugin,
    installPluginFromBundle,
  } from '$lib/obsidian-shim/registry.svelte';
  import { getSettingTabs } from '$lib/obsidian-shim/settingTabs.svelte';
  import { parseManifest } from '$lib/obsidian-shim/loader';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { readTextFile } from '@tauri-apps/plugin-fs';
  import { showGlobalToast } from '$lib/toast';

  const plugins = $derived(listPlugins());
  const settingTabs = $derived(getSettingTabs());
  let installing = $state(false);
  let expandedSettingsFor = $state<string | null>(null);
  let settingsContainerEl: HTMLDivElement | null = $state(null);

  // Mount a plugin's settings tab into the expand-area when opened.
  $effect(() => {
    const container = settingsContainerEl;
    const pluginId = expandedSettingsFor;
    if (!container || !pluginId) return;
    container.innerHTML = '';
    const tab = settingTabs.find((t) => t.pluginId === pluginId);
    if (!tab) return;
    container.appendChild(tab.tab.containerEl);
    try { tab.tab.display(); } catch (err) { console.error(err); }
    return () => {
      try { tab.tab.hide(); } catch { /* ignore */ }
    };
  });

  async function installFromFolder(): Promise<void> {
    if (installing) return;
    installing = true;
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: 'Select plugin folder (containing main.js + manifest.json)' });
      if (typeof picked !== 'string') { installing = false; return; }
      const manifestText = await readTextFile(`${picked}/manifest.json`);
      const mainJs = await readTextFile(`${picked}/main.js`);
      const manifest = parseManifest(manifestText);
      let styles: string | null = null;
      try { styles = await readTextFile(`${picked}/styles.css`); } catch { /* optional */ }
      await installPluginFromBundle(manifest, mainJs, styles);
      showGlobalToast(`Installed "${manifest.name}". Enable it below.`);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showGlobalToast(`Install failed: ${msg}`);
      console.error('[plugin-manager] install failed', err);
    } finally {
      installing = false;
    }
  }

  async function toggle(id: string, current: boolean): Promise<void> {
    if (current) await disablePlugin(id);
    else await enablePlugin(id);
  }

  async function remove(id: string, name: string): Promise<void> {
    if (!confirm(`Remove "${name}"? Its data and code will be deleted from this device.`)) return;
    await uninstallPlugin(id);
    if (expandedSettingsFor === id) expandedSettingsFor = null;
    showGlobalToast(`Removed "${name}"`);
  }
</script>

<div class="plugin-manager">
  <div class="hdr">
    <div class="hdr-text">
      <strong>Obsidian-compatible plugins</strong>
      <p class="hdr-desc">
        Mobile-compatible Obsidian plugins (those declaring <code>isDesktopOnly: false</code>) run here.
        Plugins are third-party code — only install ones you trust.
      </p>
    </div>
    <button class="install-btn" onclick={installFromFolder} disabled={installing}>
      {installing ? 'Installing…' : 'Install from folder'}
    </button>
  </div>

  {#if plugins.length === 0}
    <div class="empty">No plugins installed. Click <strong>Install from folder</strong> and pick a directory containing <code>manifest.json</code> and <code>main.js</code>.</div>
  {:else}
    <ul class="plugin-list">
      {#each plugins as p (p.manifest.id)}
        {@const hasSettings = settingTabs.some((t) => t.pluginId === p.manifest.id)}
        <li class="plugin-row" class:errored={!!p.loadError}>
          <div class="plugin-info">
            <div class="plugin-name">{p.manifest.name} <span class="plugin-version">v{p.manifest.version}</span></div>
            {#if p.manifest.description}
              <div class="plugin-desc">{p.manifest.description}</div>
            {/if}
            {#if p.loadError}
              <div class="plugin-error">{p.loadError}</div>
            {/if}
          </div>
          <div class="plugin-actions">
            <label class="toggle">
              <input
                type="checkbox"
                checked={!!p.loaded}
                onchange={() => toggle(p.manifest.id, !!p.loaded)}
              />
              <span>{p.loaded ? 'Enabled' : 'Disabled'}</span>
            </label>
            {#if hasSettings}
              <button
                class="link-btn"
                onclick={() => { expandedSettingsFor = expandedSettingsFor === p.manifest.id ? null : p.manifest.id; }}
              >{expandedSettingsFor === p.manifest.id ? 'Close settings' : 'Settings'}</button>
            {/if}
            <button class="link-btn danger" onclick={() => remove(p.manifest.id, p.manifest.name)}>Remove</button>
          </div>

          {#if expandedSettingsFor === p.manifest.id}
            <div class="plugin-settings-host" bind:this={settingsContainerEl}></div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .plugin-manager { display: flex; flex-direction: column; gap: 12px; }
  .hdr { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; }
  .hdr-text { flex: 1; }
  .hdr-desc { margin: 4px 0 0; opacity: 0.7; font-size: 0.9em; }
  .install-btn {
    padding: 8px 14px;
    border-radius: 6px;
    border: 1px solid var(--color-border, rgba(127,127,127,0.25));
    background: transparent;
    color: inherit;
    cursor: pointer;
    font: inherit;
  }
  .install-btn:hover { background: rgba(127,127,127,0.08); }
  .empty {
    padding: 18px;
    border: 1px dashed var(--color-border, rgba(127,127,127,0.25));
    border-radius: 8px;
    opacity: 0.7;
    font-size: 0.9em;
  }
  .plugin-list { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 6px; }
  .plugin-row {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 12px 16px;
    padding: 10px 12px;
    border: 1px solid var(--color-border, rgba(127,127,127,0.18));
    border-radius: 8px;
  }
  .plugin-row.errored { border-color: var(--color-danger, #DC2626); }
  .plugin-name { font-weight: 600; }
  .plugin-version { font-weight: 400; font-size: 0.85em; opacity: 0.6; margin-left: 6px; }
  .plugin-desc { font-size: 0.9em; opacity: 0.75; margin-top: 2px; }
  .plugin-error { font-size: 0.85em; color: var(--color-danger, #DC2626); margin-top: 4px; }
  .plugin-actions { display: flex; align-items: center; gap: 12px; }
  .toggle { display: inline-flex; align-items: center; gap: 6px; cursor: pointer; font-size: 0.9em; }
  .link-btn { background: transparent; border: 0; color: inherit; cursor: pointer; padding: 4px 6px; font-size: 0.9em; opacity: 0.85; }
  .link-btn:hover { opacity: 1; text-decoration: underline; }
  .link-btn.danger { color: var(--color-danger, #DC2626); }
  .plugin-settings-host {
    grid-column: 1 / -1;
    margin-top: 8px;
    padding-top: 10px;
    border-top: 1px solid var(--color-border, rgba(127,127,127,0.18));
  }
</style>
