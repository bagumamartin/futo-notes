import * as ObsidianModule from './index';
import { getApp } from './app';
import type { Plugin, PluginManifest } from './plugin';
import { Notice } from './notice';
import { installDomPatches } from './dom-patch';

// Loads + instantiates an Obsidian plugin from raw `main.js` + manifest.json.
// Uses `new Function()` in the main webview realm. See plan §"Trust model".

export interface PluginBundle {
  manifest: PluginManifest;
  mainJs: string;
}

export interface LoadedPlugin {
  manifest: PluginManifest;
  instance: Plugin;
}

export function parseManifest(text: string): PluginManifest {
  const obj = JSON.parse(text) as Partial<PluginManifest>;
  if (!obj.id || typeof obj.id !== 'string') throw new Error('manifest: id required');
  if (!obj.name || typeof obj.name !== 'string') throw new Error('manifest: name required');
  if (!obj.version || typeof obj.version !== 'string') throw new Error('manifest: version required');
  if (obj.isDesktopOnly === true) {
    throw new Error(`Plugin "${obj.name}" is desktop-only (uses Node APIs). FUTO only loads mobile-compatible plugins.`);
  }
  return obj as PluginManifest;
}

// Resolve `require('obsidian')` (and the CM6 / Lezer packages Obsidian also
// vends through the same require) inside the plugin to FUTO's bundled
// modules. Everything else throws.
//
// Real Obsidian exposes a CommonJS shim where these package names map to its
// own bundled copies; bundlers (esbuild/Rollup) treat them as externals at
// plugin build time. We do the same by lazy-importing them once on first
// require and caching the result for the duration of the realm.
const cmCache: Record<string, unknown> = {};
function makeRequire() {
  return function futoRequire(name: string): unknown {
    if (name === 'obsidian') return ObsidianModule;
    if (name in cmCache) return cmCache[name];
    throw new Error(`require("${name}") is not available in FUTO. Only "obsidian" and CodeMirror packages are provided.`);
  };
}

/** Populate the CM6/Lezer require cache. Runs once on first plugin install
 *  so we don't pay the dynamic-import cost on the dev hot path. */
async function ensureCmRequireCache(): Promise<void> {
  if ('@codemirror/state' in cmCache) return;
  const pairs: Array<[string, Promise<unknown>]> = [
    ['@codemirror/state', import('@codemirror/state')],
    ['@codemirror/view', import('@codemirror/view')],
    ['@codemirror/language', import('@codemirror/language')],
    ['@codemirror/commands', import('@codemirror/commands')],
    ['@codemirror/search', import('@codemirror/search')],
    ['@codemirror/autocomplete', import('@codemirror/autocomplete')],
    ['@lezer/common', import('@lezer/common')],
    ['@lezer/highlight', import('@lezer/highlight')],
  ];
  const resolved = await Promise.all(pairs.map(([, p]) => p.catch(() => null)));
  for (let i = 0; i < pairs.length; i++) {
    const mod = resolved[i];
    if (mod) cmCache[pairs[i][0]] = mod;
  }
}

// Build the plugin module via `new Function`. Returns the CommonJS exports.
function evalPluginModule(source: string, pluginId: string): { default?: unknown; exports?: unknown } {
  const module: { exports: unknown } = { exports: {} };
  const factory = new Function(
    'module',
    'exports',
    'require',
    `${source}\n//# sourceURL=futo-plugin:${pluginId}/main.js`,
  );
  factory(module, module.exports, makeRequire());
  return module.exports as { default?: unknown; exports?: unknown };
}

// Pull the Plugin class from CommonJS exports. Obsidian plugins typically
// `module.exports = class extends Plugin { ... }` (default export) or assign
// to module.exports.default (Rollup esModuleInterop).
function pluginClassFromExports(exp: unknown): new (app: unknown, manifest: PluginManifest) => Plugin {
  if (typeof exp === 'function') return exp as new (app: unknown, manifest: PluginManifest) => Plugin;
  if (exp && typeof exp === 'object') {
    const def = (exp as { default?: unknown }).default;
    if (typeof def === 'function') return def as new (app: unknown, manifest: PluginManifest) => Plugin;
  }
  throw new Error('Plugin module.exports did not yield a constructable Plugin class');
}

export async function loadPlugin(bundle: PluginBundle): Promise<LoadedPlugin> {
  installDomPatches();
  await ensureCmRequireCache();
  const app = getApp();
  // Obsidian exposes `window.app` so plugins can reach it without going
  // through `this.app`. Many top-25 plugins (Homepage, QuickAdd, Tag
  // Wrangler) probe it for sibling-plugin detection or to reach
  // workspace.on. Always overwrite — Vite's HMR may pre-seed window.app
  // to an empty object which would otherwise satisfy a "not set" guard.
  if (typeof window !== 'undefined') {
    (window as unknown as { app: unknown }).app = app;
  }
  const exp = evalPluginModule(bundle.mainJs, bundle.manifest.id);
  const Ctor = pluginClassFromExports(exp);
  const instance = new Ctor(app, bundle.manifest);
  await instance.onload();
  return { manifest: bundle.manifest, instance };
}

export async function unloadPlugin(loaded: LoadedPlugin): Promise<void> {
  // Plugin._teardown is the loader's hook to clean up commands, tabs, etc.
  // Using a typed cast — _teardown is intentionally not on the public type.
  const teardown = (loaded.instance as unknown as { _teardown(): Promise<void> })._teardown;
  if (typeof teardown === 'function') await teardown.call(loaded.instance);
}

export function showLoadError(pluginId: string, err: unknown): void {
  const msg = err instanceof Error ? err.message : String(err);
  console.error(`[obsidian-shim] plugin "${pluginId}" failed:`, err);
  new Notice(`Plugin "${pluginId}" failed: ${msg}`);
}
