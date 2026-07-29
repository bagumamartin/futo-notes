#!/usr/bin/env node

import { parseArgs } from 'node:util';

import {
  countDroppedFrames,
  formatMilliseconds,
  parsePositiveInteger,
  runProbe,
  summarizeDurations,
} from './lib.mjs';

const PROBE_NAME = 'sidebar-frame-times';
const DEFAULT_CYCLES = 6;
const SAMPLE_WINDOW_MS = 400;
const IDLE_SAMPLE_WINDOW_MS = 1_000;
const SIDEBAR_READY_TIMEOUT_MS = 10_000;
// A measured interval keeps full-framerate budgets correct at 60fps and high refresh rates.
const MAX_FRAME_INTERVALS = 2;
const DROPPED_FRAME_COUNT_BUDGET = 0;
const USAGE = 'sidebar-frame-times.mjs --port <N> | --log-file <path> [--cycles <N>] [--check]';

const { values: args } = parseArgs({
  options: {
    port: { type: 'string' },
    'log-file': { type: 'string' },
    cycles: { type: 'string', default: String(DEFAULT_CYCLES) },
    check: { type: 'boolean', default: false },
  },
});

await runProbe({
  name: PROBE_NAME,
  failureLabel: 'Sidebar frame-time',
  usage: USAGE,
  args,
  budgets: getBudgets,
  measure: async (ws, { executeJson, sleep }) => {
    const cycles = parsePositiveInteger(args.cycles, '--cycles');
    await waitForSidebarControls(ws, executeJson, sleep);

    console.log(`Measuring the idle display refresh interval for ${IDLE_SAMPLE_WINDOW_MS}ms...`);
    const idleFrameDeltas = await measureIdleFrameDeltas(ws, executeJson);
    const refreshIntervalMs = summarizeDurations(idleFrameDeltas).medianMs;
    if (idleFrameDeltas.length < 20 || refreshIntervalMs < 4 || refreshIntervalMs > 50) {
      throw new Error(
        `Idle rAF sampling was not credible: ${idleFrameDeltas.length} frames at ` +
          `${formatMilliseconds(refreshIntervalMs)}; keep the app visible and active`,
      );
    }

    await normalizeSidebarOpen(ws, executeJson, sleep);
    const closingDeltas = [];
    const openingDeltas = [];

    console.log(`Sampling ${cycles} full sidebar close/open cycles...`);
    for (let cycle = 1; cycle <= cycles; cycle += 1) {
      closingDeltas.push(...(await toggleAndMeasure(ws, true, cycle, executeJson)));
      openingDeltas.push(...(await toggleAndMeasure(ws, false, cycle, executeJson)));
      await sleep(50);
    }

    return {
      probe: PROBE_NAME,
      measuredAt: new Date().toISOString(),
      config: {
        cycles,
        sampleWindowMs: SAMPLE_WINDOW_MS,
        idleSampleWindowMs: IDLE_SAMPLE_WINDOW_MS,
      },
      display: {
        refreshIntervalMs,
        estimatedRefreshHz: Math.round((1_000 / refreshIntervalMs) * 100) / 100,
        idleFrameCount: idleFrameDeltas.length,
      },
      directions: {
        closing: summarizeDirection(closingDeltas, cycles, refreshIntervalMs),
        opening: summarizeDirection(openingDeltas, cycles, refreshIntervalMs),
      },
    };
  },
  printMeasurement: printSummary,
});

function getBudgets(measurement) {
  const maxFrameTimeBudgetMs = measurement.display.refreshIntervalMs * MAX_FRAME_INTERVALS;
  return [
    {
      metric: 'directions.closing.droppedFrameCount',
      budget: DROPPED_FRAME_COUNT_BUDGET,
    },
    { metric: 'directions.closing.maxMs', budget: maxFrameTimeBudgetMs },
    {
      metric: 'directions.opening.droppedFrameCount',
      budget: DROPPED_FRAME_COUNT_BUDGET,
    },
    { metric: 'directions.opening.maxMs', budget: maxFrameTimeBudgetMs },
  ];
}

async function waitForSidebarControls(ws, executeJson, sleep) {
  const startedAt = Date.now();
  let result;
  while (Date.now() - startedAt < SIDEBAR_READY_TIMEOUT_MS) {
    result = await executeJson(
      ws,
      `(() => JSON.stringify({
        hasShell: Boolean(document.querySelector('.notes-shell.desktop-layout')),
        hasToggle: Boolean(document.querySelector('.sidebar-toggle-btn'))
      }))()`,
      'sidebar control lookup',
    );
    if (result.hasShell && result.hasToggle) return;
    await sleep(200);
  }

  throw new Error(
    `Desktop sidebar controls did not become ready within ${SIDEBAR_READY_TIMEOUT_MS}ms ` +
      `(shell=${result?.hasShell}, toggle=${result?.hasToggle})`,
  );
}

async function measureIdleFrameDeltas(ws, executeJson) {
  return executeJson(
    ws,
    `(async () => {
      const deltas = [];
      const startedAt = performance.now();
      let previousFrame;
      await new Promise((resolve) => {
        const sample = (now) => {
          if (previousFrame !== undefined) deltas.push(now - previousFrame);
          previousFrame = now;
          if (now - startedAt >= ${IDLE_SAMPLE_WINDOW_MS}) resolve();
          else requestAnimationFrame(sample);
        };
        requestAnimationFrame(sample);
      });
      return JSON.stringify(deltas);
    })()`,
    'idle rAF sampling',
  );
}

async function normalizeSidebarOpen(ws, executeJson, sleep) {
  const result = await executeJson(
    ws,
    `(async () => {
      const shell = document.querySelector('.notes-shell.desktop-layout');
      const toggle = document.querySelector('.sidebar-toggle-btn');
      if (!shell || !toggle) throw new Error('sidebar controls disappeared');
      const wasCollapsed = shell.classList.contains('sidebar-collapsed');
      if (!wasCollapsed) return JSON.stringify({ wasCollapsed, isCollapsed: false });

      toggle.click();
      const deadline = performance.now() + 750;
      while (shell.classList.contains('sidebar-collapsed') && performance.now() < deadline) {
        await new Promise(requestAnimationFrame);
      }
      return JSON.stringify({
        wasCollapsed,
        isCollapsed: shell.classList.contains('sidebar-collapsed')
      });
    })()`,
    'sidebar normalization',
  );

  if (result.isCollapsed) {
    throw new Error(
      'Programmatic .click() on .sidebar-toggle-btn did not open the sidebar during setup',
    );
  }
  if (result.wasCollapsed) await sleep(SAMPLE_WINDOW_MS);
}

async function toggleAndMeasure(ws, expectedCollapsed, cycle, executeJson) {
  const direction = expectedCollapsed ? 'closing' : 'opening';
  const result = await executeJson(
    ws,
    `(async () => {
      const shell = document.querySelector('.notes-shell.desktop-layout');
      const toggle = document.querySelector('.sidebar-toggle-btn');
      if (!shell || !toggle) throw new Error('sidebar controls disappeared');

      const beforeCollapsed = shell.classList.contains('sidebar-collapsed');
      const deltas = [];
      const startedAt = performance.now();
      let previousFrame;
      const sampling = new Promise((resolve) => {
        const sample = (now) => {
          if (previousFrame !== undefined) deltas.push(now - previousFrame);
          previousFrame = now;
          if (now - startedAt >= ${SAMPLE_WINDOW_MS}) resolve();
          else requestAnimationFrame(sample);
        };
        requestAnimationFrame(sample);
      });

      toggle.click();
      const deadline = performance.now() + 750;
      while (
        shell.classList.contains('sidebar-collapsed') !== ${expectedCollapsed} &&
        performance.now() < deadline
      ) {
        await new Promise(requestAnimationFrame);
      }
      const afterCollapsed = shell.classList.contains('sidebar-collapsed');
      await sampling;
      return JSON.stringify({ beforeCollapsed, afterCollapsed, deltas });
    })()`,
    `${direction} cycle ${cycle}`,
  );

  if (result.beforeCollapsed === expectedCollapsed) {
    throw new Error(
      `Sidebar ${direction} cycle ${cycle} started in the wrong state; ` +
        `sidebar-collapsed was already ${expectedCollapsed}`,
    );
  }
  if (result.afterCollapsed !== expectedCollapsed) {
    throw new Error(
      `Programmatic .click() on .sidebar-toggle-btn did not toggle .sidebar-collapsed ` +
        `during ${direction} cycle ${cycle}`,
    );
  }
  if (!Array.isArray(result.deltas) || result.deltas.length === 0) {
    throw new Error(`No animation frames were sampled during ${direction} cycle ${cycle}`);
  }
  return result.deltas;
}

function summarizeDirection(frameDeltas, transitionCount, refreshIntervalMs) {
  return {
    transitionCount,
    ...summarizeDurations(frameDeltas),
    droppedFrameCount: countDroppedFrames(frameDeltas, refreshIntervalMs),
  };
}

function printSummary(result) {
  console.log(
    `Display refresh: ${formatMilliseconds(result.display.refreshIntervalMs)} ` +
      `(~${result.display.estimatedRefreshHz}Hz)`,
  );
  for (const [direction, summary] of Object.entries(result.directions)) {
    console.log(
      `${direction}: median ${formatMilliseconds(summary.medianMs)}, ` +
        `p95 ${formatMilliseconds(summary.p95Ms)}, max ${formatMilliseconds(summary.maxMs)}, ` +
        `${summary.droppedFrameCount} dropped frames`,
    );
  }
}
