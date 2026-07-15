import assert from 'node:assert/strict';
import { test } from 'node:test';
import { viteCommandArgs } from './server';

test('passes Vite options directly through pnpm exec', () => {
  assert.deepEqual(viteCommandArgs(5353), [
    'exec',
    'vite',
    '--host',
    '127.0.0.1',
    '--port',
    '5353',
    '--strictPort',
  ]);
});
