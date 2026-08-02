import { defineConfig, type Plugin } from 'vite';
import tailwindcss from '@tailwindcss/vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import path from 'path';

// The CodeMirror packages the editor imports statically. Everything else under
// `@codemirror`/`@lezer` is a code-fence grammar reached only via
// `@codemirror/language-data`'s dynamic imports.
const CODEMIRROR_CORE = [
  '@codemirror/state',
  '@codemirror/view',
  '@codemirror/language/',
  '@codemirror/commands',
  '@codemirror/autocomplete',
  '@codemirror/search',
  '@codemirror/lang-markdown',
  '@lezer/common',
  '@lezer/highlight',
  '@lezer/lr',
  '@lezer/markdown',
];

/**
 * Ship the note-rules wasm module as a real asset instead of base64.
 *
 * `packages/editor/src/wasm/index.ts` gets the module from one import,
 * `./moduleSource`, whose default inlines it as base64. That is mandatory for
 * the single-file native editor bundle (vite.editor.config.ts — there is no
 * second file to fetch) and it is what lets vitest and `tsx` load the rules
 * with no bundler wasm plugin. Here there IS a `dist/assets/`, so this swaps
 * in the sibling that hands `init()` a URL: the browser fetches the module and
 * `WebAssembly.instantiateStreaming` compiles it as it arrives, instead of the
 * bundle carrying it 33% larger and decoding it on the main thread.
 *
 * A resolver rather than a `resolve.alias` entry, because `./moduleSource` is
 * a relative specifier and only the import inside that one file should move.
 */
function wasmRulesAsAsset(): Plugin {
  const loader = path.resolve(__dirname, './packages/editor/src/wasm/index.ts');
  const asset = path.resolve(__dirname, './packages/editor/src/wasm/moduleSource.asset.ts');
  return {
    name: 'futo-wasm-rules-as-asset',
    enforce: 'pre',
    resolveId(source, importer) {
      if (source === './moduleSource' && importer === loader) return asset;
      return null;
    },
  };
}

export default defineConfig({
  plugins: [tailwindcss(), svelte(), wasmRulesAsAsset()],
  root: '.',
  base: './',
  build: {
    target: 'ES2020',
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
    // CodeMirror's editor core is isolated as its own chunk. Keep the warning
    // threshold above that known chunk so new unexpected growth still shows up
    // in the asset table without noisy CI warnings.
    chunkSizeWarningLimit: 700,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('@codemirror') || id.includes('codemirror') || id.includes('@lezer')) {
            // Only the editor core is eager. `@codemirror/language-data`
            // reaches all ~128 code-fence grammars through its own `import()`
            // calls, so returning undefined lets Rollup give each one its own
            // chunk, fetched when a fence of that language first appears.
            //
            // Do NOT collapse those into one named chunk: `lang-markdown`
            // statically imports `lang-html` (which pulls css + javascript),
            // so a single grammar chunk contains statically-reachable modules
            // and Rollup correctly makes the whole thing eager again — putting
            // all 128 grammars back on the cold-start path. Measured: naming
            // them costs 1,027,178 raw / 357,724 gzip of extra startup work.
            return CODEMIRROR_CORE.some((pkg) => id.includes(pkg)) ? 'codemirror' : undefined;
          }
          if (id.includes('node_modules/svelte')) {
            return 'svelte';
          }
          if (id.includes('@tauri-apps')) {
            return 'tauri-vendor';
          }
        },
      },
    },
  },
  resolve: {
    alias: {
      $lib: path.resolve(__dirname, './src/lib'),
      $app: path.resolve(__dirname, './src/app'),
      $features: path.resolve(__dirname, './src/features'),
      $shared: path.resolve(__dirname, './src/shared'),
      '@': path.resolve(__dirname, './'),
      '/src': path.resolve(__dirname, './src'),
      '@futo-notes/editor': path.resolve(__dirname, './packages/editor/src'),
    },
  },
  server: {
    port: 5173,
    strictPort: false,
    // Dev only. The Tauri WebKitGTK webview heuristically disk-caches module
    // responses across app restarts. After a dev-server restart the cached
    // parent-component JS executes without a server hit and imports its
    // `?svelte&type=style&lang.css` virtual module BEFORE the fresh server
    // has compiled the component — vite-plugin-svelte then has no compiled
    // style, vite falls back to the raw .svelte file, and Tailwind's CSS
    // transform errors on the <script> block ("Invalid declaration"). Serving
    // everything no-store forces the webview to re-fetch parents first, so
    // the compile cache is always populated in dependency order.
    headers: { 'Cache-Control': 'no-store' },
  },
});
