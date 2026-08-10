// Pristine-vault cache for the obstacle course.
//
// Generating 5000 notes takes long enough that regenerating it per repetition
// would dominate the run, so one pristine copy per (seed, noteCount) is cached
// under .perf-course-cache/ and every repetition gets its own throwaway clone.
// The app writes into the vault (autosave, index sidecars), so no repetition
// may ever run against the cached copy directly.

import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { planCourseVault, writeCourseVault } from './generateCourseVault.mjs';

export const VAULT_CACHE_DIRNAME = '.perf-course-cache';

/**
 * Return the cached pristine vault for `(seed, noteCount)`, generating it on
 * first use, together with its parsed course manifest.
 */
export function ensurePristineCourseVault({ repoRoot, seed, noteCount }) {
  const cacheRoot = join(repoRoot, VAULT_CACHE_DIRNAME);
  const vaultDir = join(cacheRoot, `vault-seed${seed}-n${noteCount}`);
  const manifestPath = join(vaultDir, 'course-manifest.json');

  if (!existsSync(manifestPath)) {
    console.log(`Generating pristine course vault (seed ${seed}, ${noteCount} notes)…`);
    mkdirSync(cacheRoot, { recursive: true });
    // Build into a staging directory and rename into place, so an interrupted
    // generation can never leave a half-written vault that a later run would
    // accept as cached.
    const stagingDir = mkdtempSync(join(cacheRoot, 'staging-'));
    try {
      writeCourseVault(planCourseVault(seed, noteCount), stagingDir);
      rmSync(vaultDir, { recursive: true, force: true });
      renameSync(stagingDir, vaultDir);
    } finally {
      rmSync(stagingDir, { recursive: true, force: true });
    }
  }

  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  return { vaultDir, manifest };
}

/**
 * Copy the pristine vault to a fresh throwaway directory and return its path.
 *
 * `-c` asks for an APFS copy-on-write clone: 29 MB clones in milliseconds and
 * shares blocks with the pristine copy until the app writes. `-p` preserves
 * the generator's fixed mtimes, which the app's `modified desc, id asc` note
 * order depends on. Non-APFS filesystems reject `-c`, so fall back to a real
 * recursive copy that still preserves times.
 */
export function cloneCourseVault(pristineVaultDir) {
  const destDir = join(mkdtempSync(join(tmpdir(), 'perf-course-rep-')), 'vault');
  const cloned = spawnSync('cp', ['-R', '-p', '-c', pristineVaultDir, destDir], {
    encoding: 'utf8',
  });
  if (cloned.status === 0) return destDir;

  const copied = spawnSync('cp', ['-R', '-p', pristineVaultDir, destDir], { encoding: 'utf8' });
  if (copied.status !== 0) {
    throw new Error(
      `failed to copy the course vault to ${destDir}: ${copied.stderr || cloned.stderr}`,
    );
  }
  return destDir;
}
