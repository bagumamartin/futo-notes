#!/usr/bin/env node
/**
 * Bounded one-off/nightly QA orchestrator.
 *
 * Test execution is deterministic and versioned. OpenRouter models receive
 * synthetic, clipped evidence only and independently judge its outcome; they
 * never choose or execute shell commands.
 */
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { MODEL_PLAN, DEFAULT_BUDGET_USD, ensureBudget, selectMissions } from './policy.mjs';
import { readOpenRouterKey, requestJudgment } from './openrouter.mjs';
import { compactReviewEvidence } from './evidence.mjs';
import { deriveFindings } from './findings.mjs';
import { fileFindings, readGitLabToken } from './gitlab.mjs';

const repoRoot = resolve(dirname(new URL(import.meta.url).pathname), '../..');
const { values } = parseArgs({
  options: {
    base: { type: 'string', default: 'HEAD~1' },
    'budget-usd': { type: 'string', default: String(DEFAULT_BUDGET_USD) },
    'output-dir': { type: 'string' },
    'android-serial': { type: 'string' },
    baseline: { type: 'boolean', default: false },
  },
});

const budgetUsd = Number(values['budget-usd']);
if (!Number.isFinite(budgetUsd) || budgetUsd <= 0) {
  throw new Error('--budget-usd must be a positive number');
}
ensureBudget({ budgetUsd });

const runId = new Date().toISOString().replace(/[:.]/g, '-');
const outputDir = resolve(
  values['output-dir'] || join(homedir(), '.local', 'state', 'futo-notes-nightly', 'runs', runId),
);
mkdirSync(outputDir, { recursive: true });

function clipped(value, limit = 16_000) {
  const text = typeof value === 'string' ? value : JSON.stringify(value, null, 2);
  return text.length <= limit ? text : `${text.slice(0, limit)}\n…[truncated]`;
}

function run(command, args, { env = {}, allowFailure = false } = {}) {
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 20 * 1024 * 1024,
    env: { ...process.env, ...env },
  });
  const output = `${result.stdout || ''}${result.stderr || ''}`;
  if (result.error) throw result.error;
  if (!allowFailure && result.status !== 0) {
    throw new Error(`${command} ${args.join(' ')} failed:\n${clipped(output, 4_000)}`);
  }
  return { command: [command, ...args], exitCode: result.status ?? 1, output };
}

function changedFiles(base) {
  const diff = run('git', ['diff', '--name-only', base, 'HEAD'], { allowFailure: true });
  return diff.exitCode === 0 ? diff.output.split('\n').filter(Boolean) : [];
}

function serverChangedFiles(base) {
  const serverRepo = join(homedir(), 'Developer', 'futo-notes-server');
  if (!existsSync(join(serverRepo, '.git'))) return [];
  const diff = spawnSync('git', ['-C', serverRepo, 'diff', '--name-only', base, 'HEAD'], {
    encoding: 'utf8',
  });
  return diff.status === 0 ? (diff.stdout || '').split('\n').filter(Boolean) : [];
}

function claimAndroid() {
  if (values['android-serial']) return values['android-serial'];
  // Nightly Android uses the same isolated pool as interactive QA, but requests
  // an offscreen software-rendered AVD so a user timer does not need a display.
  const display = discoverDesktopEnvironment();
  const claim = run('just', ['qa-claim', 'android'], {
    env: { ...display, FUTO_NOTES_QA_HEADLESS: '1' },
  });
  const match = claim.output.match(/export ANDROID_SERIAL=([^\s]+)/);
  if (!match) throw new Error(`qa-claim did not return ANDROID_SERIAL:\n${claim.output}`);
  return match[1];
}

function discoverDesktopEnvironment() {
  if (process.env.DISPLAY && process.env.XAUTHORITY) return {};
  const processes = run('ps', ['-u', process.env.USER || '', '-o', 'args='], {
    allowFailure: true,
  });
  const match = processes.output.match(/Xwayland\s+:(\d+).*?\s-auth\s+(\S+)/);
  if (!match) return null;
  return { DISPLAY: `:${match[1]}`, XAUTHORITY: match[2], GDK_BACKEND: 'x11' };
}

function readOptionalSource(relativePath, limit = 4_000) {
  const file = join(repoRoot, relativePath);
  return existsSync(file) ? clipped(readFileSync(file, 'utf8'), limit) : null;
}

function buildEvidence({ files, serverFiles, missions, steps }) {
  const android = steps.find((step) => step.name === 'android-quick-capture');
  return {
    runId,
    changedFiles: files,
    serverChangedFiles: serverFiles,
    missions,
    deterministicSteps: steps.map(({ name, status, exitCode, output }) => ({
      name,
      status,
      exitCode,
      output: clipped(output, 8_000),
    })),
    androidResult: android?.result ?? null,
    relevantSource: {
      atomicWrite: readOptionalSource('crates/futo-notes-core/src/files/atomic_write.rs'),
      androidStorage: readOptionalSource(
        'apps/android/app/src/main/java/com/futo/notes/NotesStorage.kt',
      ),
      androidStore: readOptionalSource(
        'apps/android/app/src/main/java/com/futo/notes/NotesStore.kt',
      ),
    },
  };
}

async function judgeEvidence(evidence) {
  const keyPath = join(homedir(), '.config', 'futo-notes-qa', 'openrouter.env');
  const apiKey = await readOpenRouterKey(keyPath);
  const judgments = [];
  let reservedUsd = 0;
  let actualUsd = 0;
  const prompt = clipped(compactReviewEvidence(evidence), 12_000);

  for (const model of MODEL_PLAN) {
    if (reservedUsd + model.reservationUsd > budgetUsd) {
      judgments.push({ model: model.id, status: 'skipped-budget' });
      continue;
    }
    reservedUsd += model.reservationUsd;
    try {
      const response = await requestJudgment({ apiKey, model, evidence: prompt });
      actualUsd += response.costUsd;
      judgments.push({
        model: model.id,
        label: model.label,
        role: model.role,
        status: 'completed',
        costUsd: response.costUsd,
        provider: response.provider,
        finishReason: response.finishReason,
        judgment: response.parsed,
      });
    } catch (error) {
      judgments.push({
        model: model.id,
        label: model.label,
        role: model.role,
        status: 'error',
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }
  return { budgetUsd, reservedUsd, actualUsd, judgments };
}

async function main() {
  const files = changedFiles(values.base);
  const serverFiles = serverChangedFiles(values.base);
  const missions = selectMissions(files, {
    baseline: values.baseline,
    serverChanged: serverFiles.length > 0,
  });
  const steps = [];

  if (missions.includes('android-native-unit')) {
    const unit = run('just', ['test-android-native'], { allowFailure: true });
    steps.push({
      name: 'android-native-unit',
      status: unit.exitCode === 0 ? 'passed' : 'failed',
      ...unit,
    });
  }

  if (missions.includes('android-quick-capture')) {
    const serial = claimAndroid();
    const build = run('just', ['android-native'], {
      env: { ANDROID_SERIAL: serial },
      allowFailure: true,
    });
    steps.push({
      name: 'android-native-build-install-launch',
      status: build.exitCode === 0 ? 'passed' : 'failed',
      ...build,
    });
    if (build.exitCode === 0) {
      const output = join(outputDir, 'android-quick-capture.json');
      const smoke = run(
        'node',
        ['qa/nightly/android-smoke.mjs', '--serial', serial, '--output', output],
        {
          env: { ANDROID_SERIAL: serial },
          allowFailure: true,
        },
      );
      const result = existsSync(output) ? JSON.parse(readFileSync(output, 'utf8')) : null;
      steps.push({
        name: 'android-quick-capture',
        status: smoke.exitCode === 0 ? 'passed' : result?.verdict || 'failed',
        result,
        ...smoke,
      });
    }
  }

  if (missions.includes('web-p0-regressions')) {
    const p0 = run('just', ['test-e2e'], { allowFailure: true });
    steps.push({
      name: 'web-p0-regressions',
      status: p0.exitCode === 0 ? 'passed' : 'failed',
      ...p0,
    });
  }

  if (missions.includes('desktop-e2ee-safety')) {
    const display = discoverDesktopEnvironment();
    if (!display) {
      steps.push({
        name: 'desktop-e2ee-safety',
        status: 'blocked',
        exitCode: null,
        output:
          'No active Xwayland/X11 display found; desktop Tauri safety matrix cannot be exercised safely.',
      });
    } else {
      const sync = run('node', ['tests/cross-platform-sync.mjs', '--skip-slow'], {
        env: { ...display, CI: '1' },
        allowFailure: true,
      });
      steps.push({
        name: 'desktop-e2ee-safety',
        status: sync.exitCode === 0 ? 'passed' : 'failed',
        ...sync,
      });
    }
  }

  if (missions.includes('rust-workspace')) {
    const rust = run('just', ['test-rust-full'], { allowFailure: true });
    steps.push({
      name: 'rust-workspace',
      status: rust.exitCode === 0 ? 'passed' : 'failed',
      ...rust,
    });
  }

  const evidence = buildEvidence({ files, serverFiles, missions, steps });
  writeFileSync(join(outputDir, 'evidence.json'), JSON.stringify(evidence, null, 2) + '\n');
  const modelReview =
    missions.length > 0
      ? await judgeEvidence(evidence)
      : {
          budgetUsd,
          reservedUsd: 0,
          actualUsd: 0,
          judgments: [],
          status: 'skipped-no-relevant-changes',
        };
  writeFileSync(join(outputDir, 'model-review.json'), JSON.stringify(modelReview, null, 2) + '\n');

  const findingSummary = { runId, steps, modelReview };
  const findings = deriveFindings(findingSummary);
  writeFileSync(join(outputDir, 'findings.json'), JSON.stringify(findings, null, 2) + '\n');
  let issueFiling;
  try {
    const token = await readGitLabToken(join(homedir(), '.config', 'futo-notes-qa', 'gitlab.env'));
    issueFiling = await fileFindings({ findings, token });
  } catch (error) {
    issueFiling = {
      status: 'blocked-missing-token',
      results: [],
      error: error instanceof Error ? error.message : String(error),
    };
  }
  writeFileSync(join(outputDir, 'issue-filing.json'), JSON.stringify(issueFiling, null, 2) + '\n');

  const summary = {
    runId,
    outputDir,
    files,
    serverFiles,
    missions,
    steps,
    modelReview,
    findings,
    issueFiling,
  };
  writeFileSync(join(outputDir, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
  console.log(JSON.stringify(summary, null, 2));

  if (steps.some((step) => step.status === 'failed')) process.exitCode = 2;
  if (steps.some((step) => step.status === 'blocked')) process.exitCode = 3;
}

main().catch((error) => {
  console.error(error instanceof Error ? error.stack : error);
  process.exit(1);
});
