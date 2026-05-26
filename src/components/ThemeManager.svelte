<script lang="ts">
  import {
    listThemes,
    getActiveThemeId,
    installThemeFromBundle,
    activateTheme,
    deactivateTheme,
    uninstallTheme,
    type ThemeManifest,
  } from '$lib/obsidian-shim/themes.svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { readTextFile } from '@tauri-apps/plugin-fs';
  import { showGlobalToast } from '$lib/toast';

  const themes = $derived(listThemes());
  const activeId = $derived(getActiveThemeId());
  let installing = $state(false);

  async function installFromFolder(): Promise<void> {
    if (installing) return;
    installing = true;
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: 'Select theme folder (containing theme.css + manifest.json)' });
      if (typeof picked !== 'string') { installing = false; return; }
      const manifestText = await readTextFile(`${picked}/manifest.json`);
      const css = await readTextFile(`${picked}/theme.css`);
      const manifest = JSON.parse(manifestText) as ThemeManifest;
      if (!manifest.name || !manifest.version) {
        throw new Error('theme manifest needs at least "name" and "version"');
      }
      const id = await installThemeFromBundle(manifest, css);
      showGlobalToast(`Installed theme "${manifest.name}".`);
      // Activate immediately so the user sees the result.
      await activateTheme(id);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      showGlobalToast(`Install failed: ${msg}`);
      console.error('[theme-manager] install failed', err);
    } finally {
      installing = false;
    }
  }

  async function setActive(id: string): Promise<void> {
    if (id === activeId) {
      await deactivateTheme(id);
    } else {
      await activateTheme(id);
    }
  }

  async function remove(id: string, name: string): Promise<void> {
    if (!confirm(`Remove theme "${name}"?`)) return;
    await uninstallTheme(id);
    showGlobalToast(`Removed theme "${name}"`);
  }
</script>

<div class="theme-manager">
  <div class="hdr">
    <div class="hdr-text">
      <strong>Obsidian-compatible themes</strong>
      <p class="hdr-desc">
        Install community themes by selecting a folder containing <code>theme.css</code> and <code>manifest.json</code>.
        Only one theme is active at a time; themes layer their styling on top of FUTO's base UI.
      </p>
    </div>
    <button class="install-btn" onclick={installFromFolder} disabled={installing}>
      {installing ? 'Installing…' : 'Install from folder'}
    </button>
  </div>

  {#if themes.length === 0}
    <div class="empty">No themes installed.</div>
  {:else}
    <ul class="theme-list">
      {#each themes as t (t.id)}
        <li class="theme-row" class:active={t.id === activeId}>
          <div class="theme-info">
            <div class="theme-name">{t.manifest.name} <span class="theme-version">v{t.manifest.version}</span></div>
            {#if t.manifest.author}
              <div class="theme-author">by {t.manifest.author}</div>
            {/if}
          </div>
          <div class="theme-actions">
            <button class="link-btn" onclick={() => setActive(t.id)}>
              {t.id === activeId ? 'Deactivate' : 'Activate'}
            </button>
            <button class="link-btn danger" onclick={() => remove(t.id, t.manifest.name)}>Remove</button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .theme-manager { display: flex; flex-direction: column; gap: 12px; }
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
  .theme-list { list-style: none; padding: 0; margin: 0; display: flex; flex-direction: column; gap: 6px; }
  .theme-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px 16px;
    padding: 10px 12px;
    border: 1px solid var(--color-border, rgba(127,127,127,0.18));
    border-radius: 8px;
  }
  .theme-row.active {
    border-color: var(--color-primary, #F26B1F);
    background: color-mix(in srgb, var(--color-primary, #F26B1F) 6%, transparent);
  }
  .theme-name { font-weight: 600; }
  .theme-version { font-weight: 400; font-size: 0.85em; opacity: 0.6; margin-left: 6px; }
  .theme-author { font-size: 0.85em; opacity: 0.7; margin-top: 2px; }
  .theme-actions { display: flex; align-items: center; gap: 12px; }
  .link-btn { background: transparent; border: 0; color: inherit; cursor: pointer; padding: 4px 6px; font-size: 0.9em; opacity: 0.85; }
  .link-btn:hover { opacity: 1; text-decoration: underline; }
  .link-btn.danger { color: var(--color-danger, #DC2626); }
</style>
