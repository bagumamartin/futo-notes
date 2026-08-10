// Leg 8 — typing while search hammers the engine.
//
// Same keystroke measurement as leg 3, but with a background query firing
// every 150ms. AGENTS.md M5 says background work must never delay typing, so
// the number that matters here is the delta against leg 3: if search load
// moves the keystroke percentiles, that rule is being broken.

import { openNoteAndMeasure, drainPerfEvents, runBoundedScript } from '../perfCourseProbe.mjs';
import { percentChange, summarizeDurations } from '../perfSamples.mjs';
import {
  assertTypingRunIsReal,
  measureTypingLatency,
  placeCursorAtDocumentEnd,
} from './measureTypingLatency.mjs';

export const TYPING_UNDER_SEARCH_LOAD_LEG_NAME = 'typing-under-search-load';

const KEYSTROKES = 60;
const BACKGROUND_QUERY = 'checklist';
const BACKGROUND_QUERY_INTERVAL_MS = 150;
const MONSTER_OPEN_TIMEOUT_MS = 60_000;
const LOAD_HANDLE = 'window.__perfCourseSearchLoad';

export async function runTypingUnderSearchLoadLeg(client, manifest, quietTypingMetrics) {
  const monsterId = manifest.specials?.monster;
  if (!monsterId) {
    throw new Error(`${TYPING_UNDER_SEARCH_LOAD_LEG_NAME}: the manifest has no monster special`);
  }
  // Earlier legs navigated away from the monster note; reopen it so both
  // typing legs measure the same document.
  const reopen = await openNoteAndMeasure(client, monsterId, {
    timeoutMs: MONSTER_OPEN_TIMEOUT_MS,
  });
  const cursor = await placeCursorAtDocumentEnd(client);

  await startBackgroundSearchLoad(client);
  let run;
  try {
    run = await measureTypingLatency(client, KEYSTROKES, TYPING_UNDER_SEARCH_LOAD_LEG_NAME);
  } finally {
    await stopBackgroundSearchLoad(client);
  }
  assertTypingRunIsReal(run, KEYSTROKES, TYPING_UNDER_SEARCH_LOAD_LEG_NAME);

  const summary = summarizeDurations(run.deltasMs);
  return {
    name: TYPING_UNDER_SEARCH_LOAD_LEG_NAME,
    headline: { label: 'keystroke p50 under load', value: summary.p50Ms, unit: 'ms' },
    metrics: {
      keystrokeP50Ms: summary.p50Ms,
      keystrokeP95Ms: summary.p95Ms,
      keystrokeMaxMs: summary.maxMs,
      p50PercentVsQuietTyping: percentChange(quietTypingMetrics?.keystrokeP50Ms, summary.p50Ms),
      p95PercentVsQuietTyping: percentChange(quietTypingMetrics?.keystrokeP95Ms, summary.p95Ms),
      cursorStrategy: cursor.strategy,
    },
    samples: { keystrokeMs: run.deltasMs },
    events: [...reopen.events, ...(await drainPerfEvents(client))],
  };
}

function startBackgroundSearchLoad(client) {
  return runBoundedScript(
    client,
    `(() => {
      if (${LOAD_HANDLE}) clearInterval(${LOAD_HANDLE});
      ${LOAD_HANDLE} = setInterval(() => {
        window.__testSearch.search(${JSON.stringify(BACKGROUND_QUERY)});
      }, ${BACKGROUND_QUERY_INTERVAL_MS});
      return 'started';
    })()`,
    'startBackgroundSearchLoad',
  );
}

function stopBackgroundSearchLoad(client) {
  return runBoundedScript(
    client,
    `(() => {
      if (${LOAD_HANDLE}) clearInterval(${LOAD_HANDLE});
      ${LOAD_HANDLE} = undefined;
      return 'stopped';
    })()`,
    'stopBackgroundSearchLoad',
  );
}
