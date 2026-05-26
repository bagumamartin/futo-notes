// Obsidian-style theme support.
//
// Themes are CSS files distributed with a manifest.json (id, name, version,
// minAppVersion, author). Only one theme is active at a time. We install
// theme files under `.futo-themes/<id>/` in app data, mirroring the plugin
// registry. When activated, the theme's CSS is injected into <head>, and
// `theme-light`/`theme-dark` classes on <body> let the CSS branch by mode.

import { getFS } from '../platform';

export interface ThemeManifest {
  id?: string; // optional in Obsidian theme manifests; we derive from name if missing
  name: string;
  version: string;
  author?: string;
  authorUrl?: string;
  minAppVersion?: string;
}

export interface ThemeRecord {
  manifest: ThemeManifest;
  /** Canonical id used for storage and CSS marking. */
  id: string;
  enabled: boolean;
}

const APPDATA_DIR = '.futo-themes';
const STATE_FILE = `${APPDATA_DIR}/state.json`;

type Slot = { __futoThemes?: Map<string, ThemeRecord>; __futoThemesInit?: boolean; __futoActiveThemeId?: string | null };
const slot = globalThis as unknown as Slot;
if (!slot.__futoThemes) slot.__futoThemes = new Map();
const themes = slot.__futoThemes;
let revision = $state(0);
function bump(): void { revision++; }

const STYLE_NODE_ID = 'obsidian-shim-theme';

interface PersistedState { activeThemeId?: string | null; themes?: Record<string, { enabled: boolean }> }

function deriveId(manifest: ThemeManifest): string {
  if (manifest.id && manifest.id.trim()) return manifest.id.trim();
  return manifest.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
}

async function loadState(): Promise<PersistedState> {
  try {
    const raw = await getFS().readAppData(STATE_FILE);
    return raw ? (JSON.parse(raw) as PersistedState) : {};
  } catch {
    return {};
  }
}

async function saveState(): Promise<void> {
  const t: Record<string, { enabled: boolean }> = {};
  for (const [id, rec] of themes) t[id] = { enabled: rec.enabled };
  await getFS().writeAppData(STATE_FILE, JSON.stringify({
    activeThemeId: slot.__futoActiveThemeId ?? null,
    themes: t,
  }, null, 2));
}

async function readThemeBundle(id: string): Promise<{ manifest: ThemeManifest; css: string } | null> {
  const fs = getFS();
  try {
    const manifestText = await fs.readAppData(`${APPDATA_DIR}/${id}/manifest.json`);
    const css = await fs.readAppData(`${APPDATA_DIR}/${id}/theme.css`);
    if (!manifestText || !css) return null;
    return { manifest: JSON.parse(manifestText) as ThemeManifest, css };
  } catch (err) {
    console.warn(`[theme-registry] failed to read theme ${id}:`, err);
    return null;
  }
}

function injectThemeCss(css: string): void {
  removeThemeCss();
  const el = document.createElement('style');
  el.id = STYLE_NODE_ID;
  el.textContent = css;
  document.head.appendChild(el);
}

function removeThemeCss(): void {
  document.getElementById(STYLE_NODE_ID)?.remove();
}

function applyThemeModeClasses(): void {
  // Obsidian themes expect either `theme-light` or `theme-dark` on <body>.
  // Branch on FUTO's effective mode (the data-theme attribute set by
  // src/lib/theme.ts or the prefers-color-scheme media query).
  const isDark =
    document.documentElement.getAttribute('data-theme') === 'dark' ||
    (document.documentElement.getAttribute('data-theme') !== 'light' &&
      window.matchMedia('(prefers-color-scheme: dark)').matches);
  document.body.classList.toggle('theme-dark', isDark);
  document.body.classList.toggle('theme-light', !isDark);
}

let themeModeWatcherInstalled = false;
function installThemeModeWatcher(): void {
  if (themeModeWatcherInstalled) return;
  themeModeWatcherInstalled = true;
  applyThemeModeClasses();
  // Re-apply when system prefers-color-scheme changes.
  const mq = window.matchMedia('(prefers-color-scheme: dark)');
  mq.addEventListener?.('change', applyThemeModeClasses);
  // Re-apply when FUTO toggles data-theme on the root.
  const obs = new MutationObserver(applyThemeModeClasses);
  obs.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
}

export async function initThemeRegistry(): Promise<void> {
  if (slot.__futoThemesInit) return;
  slot.__futoThemesInit = true;
  if (typeof window !== 'undefined') installThemeModeWatcher();
  const fs = getFS();
  const state = await loadState();
  const ids = new Set<string>();
  for (const name of await fs.listAppData(APPDATA_DIR).catch(() => [])) {
    const child = name.replace(`${APPDATA_DIR}/`, '').split('/')[0]!;
    if (child && child !== 'state.json') ids.add(child);
  }
  for (const id of ids) {
    const bundle = await readThemeBundle(id);
    if (!bundle) continue;
    themes.set(id, {
      manifest: bundle.manifest,
      id,
      enabled: state.themes?.[id]?.enabled ?? false,
    });
  }
  bump();
  const desiredActive = state.activeThemeId ?? null;
  if (desiredActive && themes.has(desiredActive)) {
    await activateTheme(desiredActive);
  } else {
    slot.__futoActiveThemeId = null;
  }
}

export function listThemes(): ThemeRecord[] {
  void revision;
  return [...themes.values()];
}

export function getActiveThemeId(): string | null {
  return slot.__futoActiveThemeId ?? null;
}

export async function installThemeFromBundle(manifest: ThemeManifest, css: string): Promise<string> {
  const id = deriveId(manifest);
  const fs = getFS();
  const dir = `${APPDATA_DIR}/${id}`;
  await fs.writeAppData(`${dir}/manifest.json`, JSON.stringify({ ...manifest, id }, null, 2));
  await fs.writeAppData(`${dir}/theme.css`, css);
  themes.set(id, { manifest: { ...manifest, id }, id, enabled: false });
  bump();
  await saveState();
  return id;
}

export async function activateTheme(id: string): Promise<void> {
  const rec = themes.get(id);
  if (!rec) return;
  const bundle = await readThemeBundle(id);
  if (!bundle) return;
  // Deactivate any other active theme so only one is on.
  for (const [otherId, r] of themes) {
    if (otherId !== id && r.enabled) r.enabled = false;
  }
  rec.enabled = true;
  slot.__futoActiveThemeId = id;
  injectThemeCss(bundle.css);
  document.body.classList.add('obsidian-theme-active');
  applyThemeModeClasses();
  bump();
  await saveState();
}

export async function deactivateTheme(id: string): Promise<void> {
  const rec = themes.get(id);
  if (!rec) return;
  rec.enabled = false;
  if (slot.__futoActiveThemeId === id) {
    slot.__futoActiveThemeId = null;
    removeThemeCss();
    document.body.classList.remove('obsidian-theme-active');
  }
  bump();
  await saveState();
}

export async function uninstallTheme(id: string): Promise<void> {
  await deactivateTheme(id);
  const fs = getFS();
  for (const f of ['manifest.json', 'theme.css']) {
    await fs.deleteAppData(`${APPDATA_DIR}/${id}/${f}`).catch(() => {});
  }
  themes.delete(id);
  bump();
  await saveState();
}
