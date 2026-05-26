import { mount } from 'svelte';
import { installGlobalHandlers } from '$lib/crashHandler';
import App from './App.svelte';
import './styles/app.css';
// Bridge Obsidian theme CSS variables into FUTO's. Must be imported AFTER
// app.css so the var redefinitions override the defaults.
import './lib/obsidian-shim/bridge.css';

installGlobalHandlers();

if (import.meta.env.DEV) {
  document.title = 'FUTO Notes (dev)';
  // Dev-only Tauri global. Production sets withGlobalTauri:false so plugin
  // code (loaded later via the Obsidian shim) cannot reach Tauri directly.
  // Keep CDP/MCP tooling working in dev by re-exposing the APIs the
  // tauri-plugin-mcp-bridge depends on (`event.emit/listen` for execute_js
  // results, `core.invoke` for direct command calls).
  void Promise.all([
    import('@tauri-apps/api/core'),
    import('@tauri-apps/api/event'),
  ]).then(([core, event]) => {
    (window as unknown as { __TAURI__: Record<string, unknown> }).__TAURI__ = {
      core: { invoke: core.invoke },
      event: { emit: event.emit, listen: event.listen, once: event.once },
    };
  });
}

const app = mount(App, {
  target: document.getElementById('app')!
});

export default app;
