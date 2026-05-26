/**
 * @vitest-environment jsdom
 *
 * End-to-end shim test: loads a real, Obsidian-compatible plugin module
 * built the way Rollup/Esbuild produce Obsidian plugins (CommonJS
 * `module.exports = class extends Plugin { ... }`) and verifies:
 *   1. The `obsidian` module shim is reachable via `require('obsidian')`
 *   2. `Plugin.onload()` runs without error
 *   3. `Notice` invocations land in FUTO's toast system
 *   4. `addCommand` registers commands into the runtime registry
 *   5. The registered command is invokable via `runPluginCommand`
 *   6. `isDesktopOnly: true` is rejected
 *   7. `_teardown()` unregisters everything cleanly
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';

const { toastSpy } = vi.hoisted(() => ({ toastSpy: vi.fn() }));

vi.mock('../toast', () => ({
  showGlobalToast: toastSpy,
  onToast: () => () => {},
}));

import { loadPlugin, parseManifest, unloadPlugin } from './loader';
import { getPluginCommands, runPluginCommand } from './pluginCommands.svelte';

beforeEach(() => {
  toastSpy.mockClear();
});

const SAMPLE_MAIN_JS = `
const obsidian = require('obsidian');

class HelloPlugin extends obsidian.Plugin {
  async onload() {
    new obsidian.Notice('hello from plugin');
    this.addCommand({
      id: 'greet',
      name: 'Say hello',
      callback: () => new obsidian.Notice('greetings'),
    });
    this._loaded = true;
  }
  async onunload() {
    this._loaded = false;
  }
}

module.exports = HelloPlugin;
`;

describe('Obsidian plugin loader', () => {
  it('rejects desktop-only manifests', () => {
    expect(() => parseManifest(JSON.stringify({
      id: 'desk', name: 'Desk', version: '1.0.0', isDesktopOnly: true,
    }))).toThrow(/desktop-only/);
  });

  it('parses a valid mobile-compatible manifest', () => {
    const m = parseManifest(JSON.stringify({
      id: 'hello', name: 'Hello', version: '1.2.3', isDesktopOnly: false,
    }));
    expect(m.id).toBe('hello');
    expect(m.isDesktopOnly).toBe(false);
  });

  it('loads a plugin, runs onload, surfaces Notice via showGlobalToast', async () => {
    const manifest = parseManifest(JSON.stringify({
      id: 'hello', name: 'Hello', version: '1.0.0', isDesktopOnly: false,
    }));
    const loaded = await loadPlugin({ manifest, mainJs: SAMPLE_MAIN_JS });
    expect(loaded.manifest.id).toBe('hello');
    expect(toastSpy).toHaveBeenCalledWith('hello from plugin');
    // The plugin set a probe; reach into the instance to confirm onload ran.
    expect((loaded.instance as unknown as { _loaded: boolean })._loaded).toBe(true);

    const cmds = getPluginCommands();
    const greet = cmds.find((c) => c.pluginId === 'hello' && c.id === 'greet');
    expect(greet?.name).toBe('Say hello');

    // Invoke the command — should fire another Notice.
    runPluginCommand('hello:greet');
    await new Promise((r) => setTimeout(r, 0));
    expect(toastSpy).toHaveBeenCalledWith('greetings');

    // Tear down — command should disappear from the registry.
    await unloadPlugin(loaded);
    expect(getPluginCommands().some((c) => c.pluginId === 'hello')).toBe(false);
    expect((loaded.instance as unknown as { _loaded: boolean })._loaded).toBe(false);
  });

  it('blocks require() of anything other than "obsidian"', async () => {
    const bad = `
      const _ = require('fs');
      class X extends require('obsidian').Plugin { async onload() {} }
      module.exports = X;
    `;
    const manifest = parseManifest(JSON.stringify({
      id: 'bad', name: 'Bad', version: '1.0.0',
    }));
    await expect(loadPlugin({ manifest, mainJs: bad })).rejects.toThrow(/require\("fs"\) is not available/);
  });

  it('handles default-export Rollup style (module.exports.default = class …)', async () => {
    const main = `
      const obsidian = require('obsidian');
      class P extends obsidian.Plugin { async onload() { this._ok = true; } }
      module.exports.default = P;
    `;
    const manifest = parseManifest(JSON.stringify({
      id: 'rollup-style', name: 'Rollup', version: '1.0.0',
    }));
    const loaded = await loadPlugin({ manifest, mainJs: main });
    expect((loaded.instance as unknown as { _ok: boolean })._ok).toBe(true);
    await unloadPlugin(loaded);
  });
});
