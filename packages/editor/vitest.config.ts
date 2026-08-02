import { defineConfig } from 'vitest/config';
import path from 'path';

export default defineConfig({
  test: {
    globals: true,
    include: ['src/**/*.test.ts'],
    // The note rules are wasm and must be instantiated before any test calls
    // one — see src/wasm/index.ts.
    setupFiles: [path.resolve(__dirname, '../../tests/setup/initNoteRules.ts')],
    // See vitest.config.ts (root) for why this is capped only under CI.
    maxWorkers: process.env.CI ? 4 : undefined,
  },
  resolve: {
    alias: {
      // The setup file imports the package by name; point it at these sources.
      '@futo-notes/editor': path.resolve(__dirname, './src'),
    },
  },
});
