import type { PluginManifest } from './plugin';
import type { LoadedPlugin } from './loader';
import { loadPlugin, unloadPlugin, parseManifest, showLoadError } from './loader';
import { getFS } from '../platform';

// Persistent plugin registry. Plugin files live in app data:
//   .futo-plugins/<id>/manifest.json
//   .futo-plugins/<id>/main.js
//   .futo-plugins/state.json   ← { [id]: { enabled: boolean } }

const APPDATA_DIR = '.futo-plugins';
const STATE_FILE = `${APPDATA_DIR}/state.json`;

export interface PluginRecord {
  manifest: PluginManifest;
  enabled: boolean;
  loaded: LoadedPlugin | null;
  loadError?: string;
}

type Slot = { __futoPluginRecords?: Map<string, PluginRecord>; __futoPluginRegistryInited?: boolean };
const slot = globalThis as unknown as Slot;
if (!slot.__futoPluginRecords) slot.__futoPluginRecords = new Map();
const records = slot.__futoPluginRecords;
let revision = $state(0);
function bump(): void { revision++; }
function getInited(): boolean { return !!slot.__futoPluginRegistryInited; }
function setInited(v: boolean): void { slot.__futoPluginRegistryInited = v; }

interface PersistedState { [id: string]: { enabled: boolean } }

async function loadPersistedState(): Promise<PersistedState> {
  try {
    const raw = await getFS().readAppData(STATE_FILE);
    if (!raw) return {};
    return JSON.parse(raw) as PersistedState;
  } catch {
    return {};
  }
}

async function savePersistedState(): Promise<void> {
  const state: PersistedState = {};
  for (const [id, rec] of records) state[id] = { enabled: rec.enabled };
  await getFS().writeAppData(STATE_FILE, JSON.stringify(state, null, 2));
}

async function readPluginBundle(id: string): Promise<{ manifest: PluginManifest; mainJs: string; styles: string | null } | null> {
  const fs = getFS();
  try {
    const manifestText = await fs.readAppData(`${APPDATA_DIR}/${id}/manifest.json`);
    const mainJs = await fs.readAppData(`${APPDATA_DIR}/${id}/main.js`);
    if (!manifestText || !mainJs) return null;
    const styles = await fs.readAppData(`${APPDATA_DIR}/${id}/styles.css`).catch(() => null);
    return { manifest: parseManifest(manifestText), mainJs, styles };
  } catch (err) {
    console.warn(`[plugin-registry] failed to read bundle for ${id}:`, err);
    return null;
  }
}

// Per-plugin <style> nodes — injected on enable, removed on disable.
const styleNodes = new Map<string, HTMLStyleElement>();

function injectPluginStyles(id: string, css: string | null): void {
  removePluginStyles(id);
  if (!css || typeof document === 'undefined') return;
  const el = document.createElement('style');
  el.setAttribute('data-obsidian-plugin', id);
  el.textContent = css;
  document.head.appendChild(el);
  styleNodes.set(id, el);
}

function removePluginStyles(id: string): void {
  const el = styleNodes.get(id);
  if (el) {
    el.remove();
    styleNodes.delete(id);
  }
}

export async function initPluginRegistry(): Promise<void> {
  if (getInited()) return;
  setInited(true);
  const fs = getFS();
  // Ensure dir exists by writing an empty state on first run.
  const stateExists = await fs.readAppData(STATE_FILE);
  if (stateExists === null) {
    await fs.writeAppData(STATE_FILE, '{}').catch(() => {});
  }
  const persisted = await loadPersistedState();
  const ids = new Set<string>();
  for (const name of await fs.listAppData(APPDATA_DIR).catch(() => [])) {
    // listAppData may return either bare names or paths under the dir. Strip
    // either form to get the immediate child name.
    const child = name.replace(`${APPDATA_DIR}/`, '').split('/')[0]!;
    if (child && child !== 'state.json') ids.add(child);
  }
  for (const id of ids) {
    const bundle = await readPluginBundle(id);
    if (!bundle) continue;
    const rec: PluginRecord = {
      manifest: bundle.manifest,
      enabled: persisted[id]?.enabled ?? false,
      loaded: null,
    };
    records.set(id, rec);
    bump();
    if (rec.enabled) {
      try {
        injectPluginStyles(id, bundle.styles);
        rec.loaded = await loadPlugin(bundle);
      } catch (err) {
        removePluginStyles(id);
        rec.loadError = err instanceof Error ? err.message : String(err);
        rec.enabled = false;
        showLoadError(id, err);
      }
    }
  }
  await savePersistedState();
}

export function listPlugins(): PluginRecord[] {
  void revision;
  return [...records.values()];
}

export function getPlugin(id: string): PluginRecord | undefined {
  return records.get(id);
}

export async function installPluginFromBundle(manifest: PluginManifest, mainJs: string, styles?: string | null): Promise<void> {
  parseManifest(JSON.stringify(manifest)); // validate
  const fs = getFS();
  const dir = `${APPDATA_DIR}/${manifest.id}`;
  await fs.writeAppData(`${dir}/manifest.json`, JSON.stringify(manifest, null, 2));
  await fs.writeAppData(`${dir}/main.js`, mainJs);
  if (styles != null && styles.length > 0) {
    await fs.writeAppData(`${dir}/styles.css`, styles);
  } else {
    await fs.deleteAppData(`${dir}/styles.css`).catch(() => {});
  }
  const existing = records.get(manifest.id);
  if (existing?.loaded) {
    await unloadPlugin(existing.loaded).catch(() => {});
    removePluginStyles(manifest.id);
  }
  records.set(manifest.id, { manifest, enabled: false, loaded: null });
  bump();
  await savePersistedState();
}

export async function enablePlugin(id: string): Promise<void> {
  const rec = records.get(id);
  if (!rec) return;
  if (rec.loaded) return; // already enabled
  const bundle = await readPluginBundle(id);
  if (!bundle) {
    rec.loadError = 'plugin files missing';
    return;
  }
  try {
    injectPluginStyles(id, bundle.styles);
    rec.loaded = await loadPlugin(bundle);
    rec.enabled = true;
    rec.loadError = undefined;
    bump();
    await savePersistedState();
  } catch (err) {
    removePluginStyles(id);
    rec.loadError = err instanceof Error ? err.message : String(err);
    rec.enabled = false;
    bump();
    showLoadError(id, err);
  }
}

export async function disablePlugin(id: string): Promise<void> {
  const rec = records.get(id);
  if (!rec) return;
  if (rec.loaded) {
    await unloadPlugin(rec.loaded).catch((e) => console.error('[plugin-registry] unload failed', e));
    rec.loaded = null;
  }
  removePluginStyles(id);
  rec.enabled = false;
  bump();
  await savePersistedState();
}

export async function uninstallPlugin(id: string): Promise<void> {
  await disablePlugin(id);
  removePluginStyles(id);
  const fs = getFS();
  for (const f of ['manifest.json', 'main.js', 'styles.css']) {
    await fs.deleteAppData(`${APPDATA_DIR}/${id}/${f}`).catch(() => {});
  }
  records.delete(id);
  bump();
  await savePersistedState();
}
