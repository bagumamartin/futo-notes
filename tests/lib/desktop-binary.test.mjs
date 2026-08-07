import { afterEach, describe, expect, it } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

import { findMissingDistMarker } from './desktop-binary.mjs';

const scratchDirs = [];

afterEach(() => {
  for (const dir of scratchDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

function createDist(chunks) {
  const repoRoot = mkdtempSync(join(tmpdir(), 'desktop-binary-test-'));
  scratchDirs.push(repoRoot);
  const assetsDir = join(repoRoot, 'dist', 'assets');
  mkdirSync(assetsDir, { recursive: true });
  for (const [name, contents] of Object.entries(chunks)) {
    writeFileSync(join(assetsDir, name), contents);
  }
  return repoRoot;
}

describe('findMissingDistMarker', () => {
  it('finds required hooks when Vite splits them across JavaScript chunks', () => {
    const repoRoot = createDist({
      'index-main.js': 'window.__testSync = {}',
      'feature-perf.js': 'window.__perfCourse = {}',
      'index-language.js': 'export const grammar = true',
    });

    expect(findMissingDistMarker(repoRoot, ['__testSync', '__perfCourse'])).toBeNull();
  });

  it('reports the first marker absent from every JavaScript chunk', () => {
    const repoRoot = createDist({
      'index-main.js': 'window.__testSync = {}',
      'styles.css': '__perfCourse',
    });

    expect(findMissingDistMarker(repoRoot, ['__testSync', '__perfCourse'])).toBe('__perfCourse');
  });
});
