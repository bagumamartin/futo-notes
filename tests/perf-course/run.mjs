#!/usr/bin/env node
/**
 * Desktop performance obstacle course.
 *
 * A prescribed, deterministic sequence of stress legs run against the real
 * Tauri debug app on a generated 5000-note vault. Everything is measured,
 * results are appended locally, and a run is compared against the last run on
 * the same machine — so performance becomes a hill to climb.
 *
 * Usage:
 *   node tests/perf-course/run.mjs [--reps 1] [--seed 1] [--notes 5000] [--keep-vault]
 *
 * See tests/perf-course/README.md for what each leg measures and how to read
 * the output.
 */

import { rmSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

import { ensureDesktopDebugBinary } from '../lib/desktop-binary.mjs';
import { COURSE_VAULT, COURSE_VERSION, LEG_ORDER } from './courseContract.mjs';
import {
  appendHistoryEntry,
  buildRunSummary,
  createRunFingerprint,
  findComparableHistoryEntry,
  formatComparisonTable,
  readHistoryEntries,
  writeRunResults,
} from './courseResults.mjs';
import { cloneCourseVault, ensurePristineCourseVault } from './courseVault.mjs';
import { runColdStartLeg } from './legs/coldStart.mjs';
import { runJotFirstCharacterLeg } from './legs/jotFirstCharacter.mjs';
import { runListScrollLeg } from './legs/listScroll.mjs';
import { runNoteSwitchingLeg } from './legs/noteSwitching.mjs';
import { runOpenMonsterLeg } from './legs/openMonster.mjs';
import { runSearchEngineLeg } from './legs/searchEngine.mjs';
import { runSearchUiLeg } from './legs/searchUi.mjs';
import { runTypingMonsterLeg } from './legs/typingMonster.mjs';
import { runTypingUnderSearchLoadLeg } from './legs/typingUnderSearchLoad.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');

// The perf seam is newer than __testSync: a dist built with test hooks before
// it existed contains __testSync but no __perfCourse, and would launch happily
// while measuring nothing. Requiring both markers forces the rebuild.
const REQUIRED_DIST_MARKERS = ['__testSync', '__perfCourse'];

// Only processes this run spawned, so a `just tauri-dev` (or another
// worktree's harness) is never touched.
const spawnedClients = new Set();

async function main() {
  const options = parseCliOptions();
  console.log(
    `Desktop perf obstacle course v${COURSE_VERSION} — ` +
      `seed ${options.seed}, ${options.notes} notes, ${options.reps} repetition(s)\n`,
  );

  ensureDesktopDebugBinary(REPO_ROOT, { distMarkers: REQUIRED_DIST_MARKERS });
  const { vaultDir, manifest } = ensurePristineCourseVault({
    repoRoot: REPO_ROOT,
    seed: options.seed,
    noteCount: options.notes,
  });
  console.log(`Vault: ${manifest.totalNotes} notes at ${vaultDir}\n`);

  const startedAtIso = new Date().toISOString();
  const repetitions = [];
  for (let index = 0; index < options.reps; index += 1) {
    console.log(`── repetition ${index + 1}/${options.reps} ──`);
    repetitions.push(await runRepetition({ index, manifest, vaultDir, options }));
  }

  return reportRun({ startedAtIso, options, manifest, repetitions });
}

/**
 * One repetition: a throwaway clone of the pristine vault, a fresh instance
 * (fresh data dir, so the search index is cold), every leg in the prescribed
 * order, then the instance is killed.
 */
async function runRepetition({ index, manifest, vaultDir, options }) {
  const notesDir = cloneCourseVault(vaultDir);
  const legs = [];
  let client = null;
  try {
    const coldStart = await runColdStartLeg({
      instanceName: `perf-course-${index + 1}`,
      repoRoot: REPO_ROOT,
      notesDir,
    });
    client = coldStart.client;
    spawnedClients.add(client);
    legs.push(reportLeg(coldStart.leg));
    legs.push(reportLeg(await runJotFirstCharacterLeg(client, coldStart.launchStartedAt)));

    legs.push(reportLeg(await runOpenMonsterLeg(client, manifest)));
    const typingMonster = reportLeg(await runTypingMonsterLeg(client));
    legs.push(typingMonster);
    legs.push(reportLeg(await runNoteSwitchingLeg(client, manifest)));
    legs.push(reportLeg(await runListScrollLeg(client)));
    legs.push(reportLeg(await runSearchEngineLeg(client, manifest)));
    legs.push(reportLeg(await runSearchUiLeg(client)));
    legs.push(
      reportLeg(await runTypingUnderSearchLoadLeg(client, manifest, typingMonster.metrics)),
    );

    assertPrescribedOrder(legs);
    return { index: index + 1, notesDir, legs };
  } finally {
    if (client) {
      client.stop();
      spawnedClients.delete(client);
    }
    if (options.keepVault) console.log(`  kept repetition vault at ${notesDir}`);
    else rmSync(resolve(notesDir, '..'), { recursive: true, force: true });
  }
}

/** The course is only comparable run to run while the legs stay prescribed. */
function assertPrescribedOrder(legs) {
  const executed = legs.map((leg) => leg.name).join(',');
  if (executed !== LEG_ORDER.join(',')) {
    throw new Error(
      `the course ran [${executed}] but courseContract.mjs prescribes [${LEG_ORDER.join(',')}] — ` +
        'bump COURSE_VERSION if the change is intended',
    );
  }
}

function reportLeg(leg) {
  if (leg.skipped) return leg;
  const metrics = Object.entries(leg.metrics)
    .map(([key, value]) => `${key}=${typeof value === 'number' ? value.toFixed(1) : value}`)
    .join('  ');
  console.log(`  ${leg.name}: ${metrics}`);
  return leg;
}

function reportRun({ startedAtIso, options, manifest, repetitions }) {
  const fingerprint = createRunFingerprint(REPO_ROOT);
  const summary = buildRunSummary(repetitions);
  const historyEntry = {
    startedAtIso,
    ...fingerprint,
    seed: options.seed,
    noteCount: options.notes,
    reps: options.reps,
    legs: summary,
  };

  const resultsPath = writeRunResults(REPO_ROOT, {
    startedAtIso,
    ...fingerprint,
    vault: { seed: options.seed, noteCount: options.notes, manifest },
    summary,
    repetitions,
  });
  const previous = findComparableHistoryEntry(readHistoryEntries(REPO_ROOT), historyEntry);
  const historyPath = appendHistoryEntry(REPO_ROOT, historyEntry);

  console.log(`\n── summary (median of ${options.reps} repetition(s)) ──`);
  for (const [name, leg] of Object.entries(summary)) {
    const value = leg.skipped ? `SKIPPED — ${leg.skipped}` : `${leg.value.toFixed(1)} ${leg.unit}`;
    console.log(`  ${name.padEnd(26)} ${(leg.label ?? '—').padEnd(24)} ${value}`);
  }
  console.log(`\nResults: ${resultsPath}\nHistory: ${historyPath}`);

  if (previous) console.log(`\n${formatComparisonTable(previous, historyEntry)}`);
  else console.log('\nNo comparable earlier run on this machine — this run is the baseline.');

  // A recorded skip is a documented gap in coverage, not a failed course: the
  // legs that did run produced real numbers, so the run is still a data point.
  const skipped = Object.entries(summary).filter(([, leg]) => leg.skipped);
  if (skipped.length > 0) {
    console.log('\nSkipped legs (recorded in the results JSON):');
    for (const [name, leg] of skipped) console.log(`  ${name}: ${leg.skipped}`);
  }
  return 0;
}

function parseCliOptions() {
  const { values } = parseArgs({
    options: {
      reps: { type: 'string', default: '1' },
      seed: { type: 'string', default: String(COURSE_VAULT.seed) },
      notes: { type: 'string', default: String(COURSE_VAULT.noteCount) },
      'keep-vault': { type: 'boolean', default: false },
    },
  });
  const options = {
    reps: Number(values.reps),
    seed: Number(values.seed),
    notes: Number(values.notes),
    keepVault: values['keep-vault'],
  };
  for (const key of ['reps', 'seed', 'notes']) {
    if (!Number.isInteger(options[key]) || options[key] < 1) {
      throw new Error(`--${key} must be a positive integer, got "${values[key]}"`);
    }
  }
  return options;
}

function stopSpawnedClients() {
  for (const client of spawnedClients) {
    try {
      client.stop();
    } catch {
      /* already gone */
    }
  }
  spawnedClients.clear();
}

process.on('exit', stopSpawnedClients);
process.on('SIGINT', () => process.exit(130));
process.on('SIGTERM', () => process.exit(143));

main().then(
  (exitCode) => process.exit(exitCode),
  (error) => {
    console.error(`\nperf course FAILED: ${error.stack || error.message}`);
    process.exit(1);
  },
);
