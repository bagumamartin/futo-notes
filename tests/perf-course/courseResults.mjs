// Results, history, and the run-to-run comparison table.
//
// Results stay on the machine that produced them (perf-results/ is gitignored)
// because a debug-build number is only meaningful against another number from
// the same machine and the same course version.

import { spawnSync } from 'node:child_process';
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { cpus, hostname, platform, release, totalmem } from 'node:os';
import { join } from 'node:path';
import { COURSE_VERSION } from './courseContract.mjs';
import { percentChange, percentile } from './perfSamples.mjs';

export const RESULTS_DIRNAME = 'perf-results';
export const HISTORY_FILENAME = 'history.jsonl';

/** Machine, toolchain, and build identity — the axes a comparison is only valid along. */
export function createRunFingerprint(repoRoot) {
  const cpuList = cpus();
  const binaryPath = join(repoRoot, 'target', 'debug', 'futo-notes-tauri');
  return {
    courseVersion: COURSE_VERSION,
    hostname: hostname(),
    osPlatform: platform(),
    osRelease: release(),
    cpuModel: cpuList[0]?.model ?? 'unknown',
    cpuCount: cpuList.length,
    totalMemoryBytes: totalmem(),
    nodeVersion: process.version,
    gitCommit: runGit(repoRoot, ['rev-parse', '--short', 'HEAD']) ?? 'unknown',
    gitDirty: runGit(repoRoot, ['status', '--porcelain']) !== '',
    binaryMtimeIso: existsSync(binaryPath) ? statSync(binaryPath).mtime.toISOString() : null,
  };
}

/**
 * Collapse the repetitions into one headline value per leg — the median across
 * repetitions, so a single unlucky repetition cannot move the recorded number.
 */
export function buildRunSummary(repetitions) {
  const summary = {};
  for (const repetition of repetitions) {
    for (const leg of repetition.legs) {
      const entry = (summary[leg.name] ??= { label: null, unit: null, values: [] });
      if (leg.skipped) {
        entry.skipped = leg.skipped.reason;
        continue;
      }
      if (!leg.headline) continue;
      entry.label = leg.headline.label;
      entry.unit = leg.headline.unit;
      entry.values.push(leg.headline.value);
    }
  }
  return Object.fromEntries(
    Object.entries(summary).map(([name, entry]) => [
      name,
      entry.values.length > 0
        ? { label: entry.label, unit: entry.unit, value: percentile(entry.values, 0.5) }
        : { label: null, unit: null, value: null, skipped: entry.skipped ?? 'no headline metric' },
    ]),
  );
}

export function writeRunResults(repoRoot, runRecord) {
  const resultsDir = join(repoRoot, RESULTS_DIRNAME);
  mkdirSync(resultsDir, { recursive: true });
  const safeTimestamp = runRecord.startedAtIso.replace(/[:.]/g, '-');
  const resultsPath = join(resultsDir, `run-${safeTimestamp}.json`);
  writeFileSync(resultsPath, `${JSON.stringify(runRecord, null, 2)}\n`);
  return resultsPath;
}

export function appendHistoryEntry(repoRoot, entry) {
  const resultsDir = join(repoRoot, RESULTS_DIRNAME);
  mkdirSync(resultsDir, { recursive: true });
  const historyPath = join(resultsDir, HISTORY_FILENAME);
  appendFileSync(historyPath, `${JSON.stringify(entry)}\n`);
  return historyPath;
}

/** Read history, skipping any line a previous interrupted run left malformed. */
export function readHistoryEntries(repoRoot) {
  const historyPath = join(repoRoot, RESULTS_DIRNAME, HISTORY_FILENAME);
  if (!existsSync(historyPath)) return [];
  return readFileSync(historyPath, 'utf8')
    .split('\n')
    .filter((line) => line.trim() !== '')
    .flatMap((line) => {
      try {
        return [JSON.parse(line)];
      } catch {
        return [];
      }
    });
}

/**
 * The newest earlier entry this run can honestly be compared against: same
 * machine, same course version, same vault.
 */
export function findComparableHistoryEntry(entries, current) {
  const comparable = entries.filter(
    (entry) =>
      entry.hostname === current.hostname &&
      entry.courseVersion === current.courseVersion &&
      entry.seed === current.seed &&
      entry.noteCount === current.noteCount,
  );
  return comparable.length > 0 ? comparable[comparable.length - 1] : null;
}

export function formatComparisonTable(previous, current) {
  const rows = Object.entries(current.legs).map(([name, leg]) => {
    const before = previous.legs?.[name];
    return {
      leg: name,
      metric: leg.label ?? before?.label ?? '—',
      previous: formatValue(before?.value, before?.unit),
      current: leg.skipped ? `skipped: ${leg.skipped}` : formatValue(leg.value, leg.unit),
      delta: formatDelta(percentChange(before?.value, leg.value)),
    };
  });

  const header = {
    leg: 'leg',
    metric: 'metric',
    previous: 'previous',
    current: 'current',
    delta: 'Δ',
  };
  const columns = ['leg', 'metric', 'previous', 'current', 'delta'];
  const widths = Object.fromEntries(
    columns.map((column) => [
      column,
      Math.max(...[header, ...rows].map((row) => String(row[column]).length)),
    ]),
  );
  const renderRow = (row) =>
    columns
      .map((column) => String(row[column]).padEnd(widths[column]))
      .join('  ')
      .trimEnd();

  return [
    `Comparison vs ${previous.startedAtIso} (${previous.gitCommit}${previous.gitDirty ? '-dirty' : ''})`,
    renderRow(header),
    columns.map((column) => '-'.repeat(widths[column])).join('  '),
    ...rows.map(renderRow),
  ].join('\n');
}

function formatValue(value, unit) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  return `${value.toFixed(1)}${unit ? ` ${unit}` : ''}`;
}

function formatDelta(change) {
  if (change === null) return '—';
  return `${change >= 0 ? '+' : ''}${change.toFixed(1)}%`;
}

function runGit(repoRoot, argv) {
  const result = spawnSync('git', argv, { cwd: repoRoot, encoding: 'utf8' });
  if (result.status !== 0) return null;
  return result.stdout.trim();
}
