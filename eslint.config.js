import eslint from '@eslint/js';
import tseslint from 'typescript-eslint';

export default tseslint.config(
  eslint.configs.recommended,
  ...tseslint.configs.recommended,
  {
    ignores: [
      'dist/*',
      'node_modules/*',
      'src/**/__fixtures__/**',
    ],
  },
  {
    rules: {
      '@typescript-eslint/no-explicit-any': 'off',
      '@typescript-eslint/no-unused-vars': ['error', { argsIgnorePattern: '^_' }],
      'max-lines': ['warn', { max: 750, skipBlankLines: true, skipComments: true }],
      'max-lines-per-function': ['warn', { max: 150, skipBlankLines: true, skipComments: true }],
    },
  },
  {
    files: ['src/**/*.test.ts', 'src/**/__mocks__/**', 'src/**/__test__/**'],
    rules: {
      '@typescript-eslint/no-unused-vars': 'off',
    },
  },
  {
    // Trust boundary for the Obsidian plugin shim. The shim is the one-way
    // valve between untrusted plugin code and FUTO's privileged APIs; it must
    // never re-export Tauri primitives directly. See src/lib/obsidian-shim/README.md
    // and /Users/justin/.claude/plans/ok-sketch-out-a-recursive-raven.md.
    files: ['src/lib/obsidian-shim/**/*.ts'],
    rules: {
      'no-restricted-imports': ['error', {
        patterns: [{
          group: ['@tauri-apps/*'],
          message: 'obsidian-shim must not import Tauri APIs directly. Route through a FUTO-owned helper in src/lib/.',
        }],
      }],
    },
  },
);
