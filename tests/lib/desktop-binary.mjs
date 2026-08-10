/**
 * Debug-binary freshness guard for the harnesses that launch the real desktop
 * app (cross-platform sync, the perf obstacle course).
 *
 * Both harnesses are meant to be run ad-hoc — the user invokes them regardless
 * of whether the app is open, the server is up, or an emulator is running. The
 * artifacts are verified/rebuilt here so a stale production build cannot
 * silently break test-hook detection.
 */

import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';

const HARNESS_INPUT_DIRECTORIES = [
  'src',
  'packages/editor/src',
  'crates',
  'apps/tauri/src-tauri/src',
  'apps/tauri/src-tauri/capabilities',
  'dist',
];

const HARNESS_INPUT_FILES = [
  'Cargo.toml',
  'Cargo.lock',
  'package.json',
  'pnpm-lock.yaml',
  'tsconfig.json',
  'vite.config.ts',
  'apps/tauri/src-tauri/Cargo.toml',
  'apps/tauri/src-tauri/build.rs',
  'apps/tauri/src-tauri/tauri.conf.json',
  'apps/tauri/src-tauri/tauri.dev.conf.json',
  'apps/tauri/src-tauri/tauri.macos.conf.json',
  'apps/tauri/src-tauri/tauri.windows.conf.json',
];

/**
 * Ensure `target/debug/futo-notes-tauri` exists, embeds a dist/ built with the
 * required test hooks, and was produced by this guard rather than by a
 * `cargo tauri dev` run.
 *
 * `distMarkers` are strings that must all appear in the bundled dist/ JS. Each
 * harness passes the hooks it actually needs: a dist built before a new hook
 * existed still contains the older markers, so listing only `__testSync` would
 * let a bundle without the newer hook through (the dist analog of AGENTS.md M9,
 * stale FFI bindings).
 */
export function ensureDesktopDebugBinary(repoRoot, { distMarkers = ['__testSync'] } = {}) {
  const binPath = join(repoRoot, 'target', 'debug', 'futo-notes-tauri');
  if (!existsSync(binPath)) {
    console.log('Desktop debug binary missing — building with test hooks…');
    rebuildDesktopBinary(repoRoot);
    return;
  }
  // If dist/ lacks a required hook marker, the last `cargo tauri build` (or any
  // `npm run build`) produced a bundle without it. Rebuild — the Rust codegen
  // embeds whatever dist/ currently contains.
  const distJsFiles = findDistJsFiles(repoRoot);
  const missingMarker = findMissingMarker(distJsFiles, distMarkers);
  if (distJsFiles.length === 0 || missingMarker) {
    const reason =
      distJsFiles.length > 0
        ? `dist/ was built without ${missingMarker}`
        : 'dist/ has no built bundle';
    console.log(`${reason} — rebuilding desktop binary…`);
    rebuildDesktopBinary(repoRoot);
    return;
  }
  // Provenance check: `cargo tauri dev` (and plain `cargo build`) write the
  // SAME target/debug/futo-notes-tauri path, but bake a dev config into it —
  // a dev-server devUrl and a per-worktree identifier. Launched by a harness,
  // such a binary loads its UI from a live vite dev server and shares the
  // WebKit data container with any running dev instance, which silently
  // corrupts scenarios (empty notes dirs, no-op syncs). Rebuild whenever the
  // binary on disk is not the one rebuildDesktopBinary() last produced.
  const stamp = join(repoRoot, 'target', 'debug', '.harness-binary-stamp');
  const binMtime = String(statSync(binPath).mtimeMs);
  if (!existsSync(stamp) || readFileSync(stamp, 'utf8').trim() !== binMtime) {
    console.log(
      'Desktop binary was rebuilt outside the harness (likely `cargo tauri dev`) — rebuilding with harness config…',
    );
    rebuildDesktopBinary(repoRoot);
    return;
  }
  const newerInput = findNewerHarnessInput(repoRoot, Number(binMtime));
  if (newerInput) {
    console.log(
      `${relative(repoRoot, newerInput)} is newer than the desktop harness binary — rebuilding…`,
    );
    rebuildDesktopBinary(repoRoot, { clean: false });
  }
}

function rebuildDesktopBinary(repoRoot, { clean = true } = {}) {
  // Provenance/hook failures need cargo clean -p so a Tauri crate cached from
  // a build without VITE_INCLUDE_TEST_HOOKS cannot re-link a hooks-free
  // binary. Ordinary source freshness uses Cargo's dependency graph instead,
  // avoiding a 1.4 GiB clean on every performance iteration.
  if (clean) {
    runOrThrow('cargo', ['clean', '-p', 'futo-notes-tauri'], {
      cwd: join(repoRoot, 'apps', 'tauri'),
    });
  }
  runOrThrow('cargo', ['tauri', 'build', '--debug', '--no-bundle'], {
    cwd: join(repoRoot, 'apps', 'tauri'),
    env: { ...process.env, VITE_INCLUDE_TEST_HOOKS: 'true' },
  });
  const binPath = join(repoRoot, 'target', 'debug', 'futo-notes-tauri');
  writeFileSync(
    join(repoRoot, 'target', 'debug', '.harness-binary-stamp'),
    String(statSync(binPath).mtimeMs),
  );
}

function findDistJsFiles(repoRoot) {
  const assetsDir = join(repoRoot, 'dist', 'assets');
  if (!existsSync(assetsDir)) return [];
  return readdirSync(assetsDir)
    .filter((name) => name.endsWith('.js'))
    .map((name) => join(assetsDir, name));
}

function findMissingMarker(distJsFiles, markers) {
  return markers.find((marker) => !distJsFiles.some((path) => fileContains(path, marker))) ?? null;
}

export function findMissingDistMarker(repoRoot, markers) {
  return findMissingMarker(findDistJsFiles(repoRoot), markers);
}

export function findNewerHarnessInput(repoRoot, binaryMtimeMs) {
  for (const relativePath of HARNESS_INPUT_FILES) {
    const path = join(repoRoot, relativePath);
    if (existsSync(path) && statSync(path).mtimeMs > binaryMtimeMs) return path;
  }
  for (const relativePath of HARNESS_INPUT_DIRECTORIES) {
    const newer = findNewerFile(join(repoRoot, relativePath), binaryMtimeMs);
    if (newer) return newer;
  }
  return null;
}

function findNewerFile(directory, binaryMtimeMs) {
  if (!existsSync(directory)) return null;
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      const newer = findNewerFile(path, binaryMtimeMs);
      if (newer) return newer;
    } else if (entry.isFile() && statSync(path).mtimeMs > binaryMtimeMs) {
      return path;
    }
  }
  return null;
}

function fileContains(path, needle) {
  try {
    return readFileSync(path, 'utf8').includes(needle);
  } catch {
    return false;
  }
}

function runOrThrow(cmd, argv, opts) {
  const res = spawnSync(cmd, argv, { stdio: 'inherit', ...opts });
  if (res.status !== 0) {
    throw new Error(`${cmd} ${argv.join(' ')} failed with exit ${res.status}`);
  }
}
