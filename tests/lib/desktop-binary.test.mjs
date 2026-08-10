import { afterEach, describe, expect, it } from 'vitest';
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

import { findMissingDistMarker, findNewerHarnessInput } from './desktop-binary.mjs';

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

describe('findNewerHarnessInput', () => {
  it('finds edited engine sources newer than the stamped binary', () => {
    const repoRoot = createDist({ 'index-main.js': 'window.__testSync = {}' });
    utimesSync(join(repoRoot, 'dist', 'assets', 'index-main.js'), new Date(500), new Date(500));
    const source = join(repoRoot, 'crates', 'futo-notes-model', 'src', 'note.rs');
    mkdirSync(join(source, '..'), { recursive: true });
    writeFileSync(source, 'pub fn changed() {}');
    utimesSync(source, new Date(2_000), new Date(2_000));

    expect(findNewerHarnessInput(repoRoot, 1_000)).toBe(source);
    expect(findNewerHarnessInput(repoRoot, 3_000)).toBeNull();
  });

  it('finds rebuilt frontend assets that have not been embedded yet', () => {
    const repoRoot = createDist({ 'index-main.js': 'window.__testSync = {}' });
    const asset = join(repoRoot, 'dist', 'assets', 'index-main.js');
    utimesSync(asset, new Date(2_000), new Date(2_000));

    expect(findNewerHarnessInput(repoRoot, 1_000)).toBe(asset);
  });
});
