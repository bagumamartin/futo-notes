import { connectWs, discoverPort, send, sleep } from '../lib/mcp-client.mjs';

const CONNECT_TIMEOUT_MS = 4_000;
const PORT_DISCOVERY_TIMEOUT_MS = 10_000;
const EXECUTE_JS_TIMEOUT_MS = 4_500;

export function parsePositiveInteger(value, name) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    throw new Error(`${name} must be a positive integer, got ${JSON.stringify(value)}`);
  }
  return parsed;
}

function parsePort(value) {
  const port = parsePositiveInteger(value, '--port');
  if (port > 65_535) throw new Error(`--port must be at most 65535, got ${port}`);
  return port;
}

function parseWebviewJson(data, operation) {
  const value = data?.result ?? data?.data ?? data;
  if (typeof value !== 'string') {
    throw new Error(`${operation} returned a non-string result`);
  }

  try {
    return JSON.parse(value);
  } catch (error) {
    throw new Error(`${operation} returned invalid JSON: ${error.message}`);
  }
}

/**
 * WKWebView pauses requestAnimationFrame while the window is occluded, which
 * deadlocks every frame-sampling script. Force the window visible, focused,
 * and always-on-top for the measurement; callers must pair this with
 * releaseWindowPin() so the app returns to normal stacking afterwards.
 */
async function ensureWindowVisible(ws) {
  const script = `(async () => {
    const current = window.__TAURI__.window.getCurrentWindow();
    await current.show();
    await current.unminimize();
    await current.setFocus();
    await current.setAlwaysOnTop(true);
    await new Promise((resolve) => setTimeout(resolve, 250));
    return JSON.stringify({ visibility: document.visibilityState });
  })()`;
  const data = await send(ws, 'execute_js', { script });
  const state = parseWebviewJson(data, 'ensureWindowVisible');
  if (state.visibility !== 'visible') {
    throw new Error(
      `App window is still ${state.visibility} after show/focus/always-on-top; ` +
        'frame sampling would deadlock',
    );
  }
}

async function releaseWindowPin(ws) {
  await send(ws, 'execute_js', {
    script: `window.__TAURI__.window.getCurrentWindow().setAlwaysOnTop(false).then(() => 'unpinned')`,
  });
}

export function summarizeDurations(values) {
  if (values.length === 0 || values.some((value) => !Number.isFinite(value) || value < 0)) {
    throw new Error('Cannot summarize missing or invalid duration samples');
  }

  const sorted = [...values].sort((left, right) => left - right);
  return {
    sampleCount: sorted.length,
    medianMs: round(quantile(sorted, 0.5)),
    p95Ms: round(quantile(sorted, 0.95)),
    maxMs: round(sorted.at(-1)),
  };
}

export function countDroppedFrames(frameDeltas, refreshIntervalMs) {
  return frameDeltas.reduce(
    (total, delta) => total + Math.max(0, Math.round(delta / refreshIntervalMs) - 1),
    0,
  );
}

export function evaluateBudgets(measurement, budgets) {
  if (!Array.isArray(budgets) || budgets.length === 0) {
    throw new Error('Performance probe must define at least one budget');
  }

  return budgets.map((entry) => {
    if (
      !entry ||
      typeof entry.metric !== 'string' ||
      entry.metric.length === 0 ||
      !Number.isFinite(entry.budget) ||
      entry.budget < 0
    ) {
      throw new Error(`Invalid performance budget ${JSON.stringify(entry)}`);
    }

    const value = getBudgetMetricValue(measurement, entry.metric);
    return {
      metric: entry.metric,
      value: round(value),
      budget: round(entry.budget),
      exceeded: value > entry.budget,
    };
  });
}

export function formatMilliseconds(value) {
  return `${value.toFixed(2)}ms`;
}

function printBudgetEvaluation(budgets) {
  const exceededCount = budgets.filter((entry) => entry.exceeded).length;
  console.log(`Performance budgets: ${exceededCount === 0 ? 'within' : 'exceeded'}`);
  for (const entry of budgets) {
    console.log(
      `  ${entry.metric}: ${entry.value} <= ${entry.budget} ` +
        `(${entry.exceeded ? 'exceeded' : 'within'})`,
    );
  }
}

export async function runProbe({
  name,
  failureLabel,
  usage,
  args,
  budgets,
  measure,
  printMeasurement,
}) {
  try {
    if (!args.port && !args['log-file']) {
      throw new Error(`Usage: ${usage}`);
    }

    const port = await resolvePort(args);
    console.log(`Connecting to the desktop MCP bridge on port ${port}...`);

    let ws;
    try {
      ws = await connectWs(port, CONNECT_TIMEOUT_MS);
    } catch (error) {
      throw new Error(`Failed to connect to the MCP bridge on port ${port}: ${error.message}`);
    }

    try {
      await ensureWindowVisible(ws);
      const measurement = await measure(ws, { executeJson, sleep });
      const budgetPolicy = typeof budgets === 'function' ? budgets(measurement) : budgets;
      const budgetEvaluation = evaluateBudgets(measurement, budgetPolicy);
      const result = { ...measurement, budgets: budgetEvaluation };
      printMeasurement(result);
      printBudgetEvaluation(budgetEvaluation);
      console.log(JSON.stringify(result, null, 2));

      if (args.check && budgetEvaluation.some((entry) => entry.exceeded)) process.exitCode = 1;
    } finally {
      await releaseWindowPin(ws).catch(() => {});
      ws.close();
    }
  } catch (error) {
    console.error(`${failureLabel} probe failed: ${error.message}`);
    console.log(JSON.stringify({ probe: name, status: 'failed', error: error.message }, null, 2));
    process.exitCode = 1;
  }
}

async function resolvePort(args) {
  if (args.port) return parsePort(args.port);
  console.log(`Discovering the MCP bridge port from ${args['log-file']}...`);
  return discoverPort(args['log-file'], PORT_DISCOVERY_TIMEOUT_MS);
}

async function executeJson(ws, script, operation) {
  const data = await send(ws, 'execute_js', { script }, { timeoutMs: EXECUTE_JS_TIMEOUT_MS });
  return parseWebviewJson(data, operation);
}

function getBudgetMetricValue(measurement, path) {
  const value = path.split('.').reduce((current, key) => current?.[key], measurement);
  if (!Number.isFinite(value) || value < 0) {
    throw new Error(`Measurement has no non-negative numeric metric at ${path}`);
  }
  return value;
}

function quantile(sorted, percentile) {
  const index = (sorted.length - 1) * percentile;
  const lowerIndex = Math.floor(index);
  const upperIndex = Math.ceil(index);
  const weight = index - lowerIndex;
  return sorted[lowerIndex] * (1 - weight) + sorted[upperIndex] * weight;
}

function round(value) {
  return Math.round(value * 1_000) / 1_000;
}
