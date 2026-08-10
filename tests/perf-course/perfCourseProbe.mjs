// Bridge-level helpers every leg of the obstacle course uses.
//
// The MCP bridge hard-caps a single execute_js at 5s, so anything that can run
// longer (a typing loop, a scroll animation, a search) has to be kicked off
// into a window slot and polled. TauriTestClient already implements exactly
// that (`_executeMutation`), so the course reuses it rather than growing a
// second slot protocol.

import { sleep } from '../lib/mcp-client.mjs';

/** Generous default for scripts that animate or type for several seconds. */
const DEFAULT_SCRIPT_TIMEOUT_MS = 180_000;

/**
 * Wait for the perf readout hook. The shared launcher's waitForTestHooks only
 * promises `__testSync`/`__notesShellTest`; `__perfCourse` is a separate
 * contract installed in the same pass, so the course waits for it here instead
 * of widening a launcher promise every other harness depends on.
 */
export async function waitForPerfCourseHook(client, timeoutMs = 60_000) {
  await client.waitForCondition(
    `typeof window.__perfCourse === 'object'`,
    timeoutMs,
    'window.__perfCourse',
  );
}

/**
 * Give frame-based legs a visible webview. Repeated bare-binary launches can
 * leave a macOS window occluded: the app is responsive to bridge calls, but
 * WebKit suspends requestAnimationFrame and every paint measurement wedges.
 */
export async function prepareFrameMeasurementWindow(client, timeoutMs = 10_000) {
  await client.executeQuickIdempotentMutation(
    `(async () => {
      const currentWindow = window.__TAURI__.window.getCurrentWindow();
      await currentWindow.show();
      await currentWindow.unminimize();
      await currentWindow.setFocus();
      return true;
    })()`,
    'focus perf-course window',
  );
  await client.waitForCondition(
    `document.visibilityState === 'visible'`,
    timeoutMs,
    'visible perf-course window',
  );
}

/** Drain and clear the app's buffered perf events. */
export async function drainPerfEvents(client) {
  const events = await client.readWebview('window.__perfCourse.drain()', 'perf drain');
  return Array.isArray(events) ? events : [];
}

/** Run a possibly long-running expression through the client's async slot. */
export function runBoundedScript(client, expression, label, { timeoutMs } = {}) {
  return client._executeMutation(expression, label, {
    timeoutMs: timeoutMs ?? DEFAULT_SCRIPT_TIMEOUT_MS,
  });
}

/**
 * Wait until the webview's main thread can turn two animation frames around
 * promptly, and report how long that took.
 *
 * A leg that measures rendering has to start from a settled app, and the legs
 * before it deliberately leave work behind (a 2MB save, a BM25 reindex). This
 * makes that recovery a measured number instead of an invisible contaminant —
 * and fails red if the app never recovers, since that is a finding too.
 */
export async function waitForResponsiveMainThread(
  client,
  { settledFrameMs = 250, timeoutMs = 180_000, label } = {},
) {
  const startedAt = Date.now();
  while (Date.now() - startedAt < timeoutMs) {
    const frameMs = await runBoundedScript(
      client,
      `(async () => {
        const begunAt = performance.now();
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        return performance.now() - begunAt;
      })()`,
      'main-thread responsiveness probe',
      { timeoutMs },
    );
    if (frameMs <= settledFrameMs) return Date.now() - startedAt;
  }
  throw new Error(
    `${label}: the main thread never turned two frames around within ${settledFrameMs}ms ` +
      `after ${timeoutMs}ms — the app has not recovered from the previous leg`,
  );
}

/**
 * Poll-drain perf events until one matches `predicate`.
 *
 * Draining is both the measurement and the readiness signal: the span the app
 * records when a note has painted is exactly the thing the leg is waiting for.
 * Bounded on purpose — work that never completes must fail its leg loudly
 * rather than hang the course.
 */
export async function pollDrainUntil(client, predicate, { timeoutMs, label }) {
  const events = [];
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    events.push(...(await drainPerfEvents(client)));
    const match = events.find(predicate);
    if (match) return { match, events };
    await sleep(100);
  }
  throw new Error(
    `${label} did not arrive within ${timeoutMs}ms (drained ${events.length} events)`,
  );
}

/**
 * Navigate to a note and return its own `note-open` span.
 *
 * The buffer is drained before navigating so an in-flight span from a previous
 * open can never be mistaken for this one's.
 */
export async function openNoteAndMeasure(client, noteId, { timeoutMs }) {
  const priorEvents = await drainPerfEvents(client);
  const requestedAt = Date.now();
  await client._executeMutation(
    `window.location.hash = '#/note/${encodeURIComponent(noteId)}'`,
    `openNote ${noteId}`,
  );
  const { match, events } = await pollDrainUntil(
    client,
    (event) => event.name === 'note-open' && event.detail === noteId,
    { timeoutMs, label: `note-open for "${noteId}"` },
  );
  return {
    noteOpen: match,
    wallMs: Date.now() - requestedAt,
    events: [...priorEvents, ...events],
  };
}
