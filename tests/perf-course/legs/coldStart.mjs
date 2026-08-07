// Leg 1 — cold start.
//
// Launch a fresh instance against a full 5000-note vault and a fresh data dir
// (so the search index is cold too), and measure how long the app takes to
// reach a usable state.

import { startDesktopTauriInstance } from '../../lib/tauri-instance.mjs';
import {
  drainPerfEvents,
  prepareFrameMeasurementWindow,
  waitForPerfCourseHook,
} from '../perfCourseProbe.mjs';

export const COLD_START_LEG_NAME = 'cold-start';

/**
 * Launch the instance and measure its startup. Returns the live client, which
 * the caller owns and must stop — every later leg runs against it.
 */
export async function runColdStartLeg({ instanceName, repoRoot, notesDir }) {
  const launchStartedAt = Date.now();
  const client = await startDesktopTauriInstance(instanceName, repoRoot, { notesDir });
  const testHooksReadyMs = Date.now() - launchStartedAt;
  await waitForPerfCourseHook(client);
  const perfCourseReadyMs = Date.now() - launchStartedAt;

  const events = await drainPerfEvents(client);
  const notesLoaded = events.find((event) => event.name === 'startup:notes-loaded');
  if (!notesLoaded) {
    client.stop();
    throw new Error(
      `${COLD_START_LEG_NAME}: the app emitted no startup:notes-loaded event. ` +
        'Either the vault never finished loading or the build predates the perf seam.',
    );
  }
  await prepareFrameMeasurementWindow(client);

  return {
    client,
    leg: {
      name: COLD_START_LEG_NAME,
      // startup:notes-loaded carries performance.now() at the moment the note
      // list was populated — ms since the page started, measured in-page, so
      // it is the one startup number free of harness polling granularity.
      headline: { label: 'notes loaded', value: notesLoaded.durationMs, unit: 'ms' },
      metrics: {
        notesLoadedMs: notesLoaded.durationMs,
        testHooksReadyMs,
        perfCourseReadyMs,
      },
      samples: { startupEvent: notesLoaded },
      // The launcher discovers the bridge port and probes for hooks on 2s
      // polls, so the two wall-clock numbers are quantized to ~2s and are
      // only useful as a coarse "did launch get much worse" signal.
      notes: 'wall-clock launch numbers are quantized to the launcher’s 2s polling interval',
      events,
    },
  };
}
