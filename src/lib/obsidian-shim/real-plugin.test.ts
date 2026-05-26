/**
 * @vitest-environment jsdom
 *
 * Loads a real Obsidian community plugin (Homepage v4.4.2 — #19 most-downloaded,
 * 1.1M+ downloads, declares isDesktopOnly:false) through the FUTO shim and
 * verifies it survives the install + onload pipeline.
 *
 * This is the headline integration test for the plugin compatibility goal.
 * If this passes, the shim works for at least one real top-25 Obsidian plugin
 * on first-load — proving the require('obsidian') resolution, CommonJS unwrap,
 * Plugin base class, App + Vault + Workspace + window.app integration are
 * shaped correctly enough to host plugins compiled with Obsidian's official
 * rollup template.
 */
import { describe, it, expect, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const { toastSpy } = vi.hoisted(() => ({ toastSpy: vi.fn() }));
vi.mock('../toast', () => ({ showGlobalToast: toastSpy, onToast: () => () => {} }));

import { loadPlugin, parseManifest, unloadPlugin } from './loader';
import { getPluginCommands } from './pluginCommands.svelte';

const FIXTURES = join(__dirname, '__fixtures__');

describe('Real Obsidian plugin: Homepage', () => {
  it('loads, runs onload, registers commands, and tears down', async () => {
    const manifestText = readFileSync(join(FIXTURES, 'homepage-manifest.json'), 'utf8');
    const mainJs = readFileSync(join(FIXTURES, 'homepage-main.js'), 'utf8');

    const manifest = parseManifest(manifestText);
    expect(manifest.id).toBe('homepage');
    expect(manifest.isDesktopOnly).toBeFalsy();

    // The real plugin's onload may register commands, ribbon entries (which the
    // shim re-routes to the command palette), and a settings tab. Plus it'll
    // call workspace.onLayoutReady to do the actual "open homepage on launch"
    // step. None of that should throw.
    const loaded = await loadPlugin({ manifest, mainJs });
    expect(loaded.manifest.id).toBe('homepage');

    // The plugin's onload completed without an error from our perspective —
    // the load succeeded. Inspect what it actually registered:
    const cmds = getPluginCommands().filter((c) => c.pluginId === 'homepage');
    expect(cmds.length).toBeGreaterThan(0);
    // Homepage advertises at least an "open homepage" style command. Don't
    // pin the exact name (versions change wording); assert any command exists.
    console.log('[real-plugin.test] Homepage registered commands:', cmds.map((c) => c.name));

    // Tear down. Should not throw and should remove the registered commands.
    await unloadPlugin(loaded);
    expect(getPluginCommands().filter((c) => c.pluginId === 'homepage')).toHaveLength(0);
  });
});
