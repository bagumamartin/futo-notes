// Leg 3 — typing at the end of the monster note.
//
// The worst realistic per-keystroke case: a ~2MB document, caret at the end,
// 100 consecutive single-character inserts. Editor responsiveness is the one
// thing AGENTS.md calls sacred (M5), so this is the leg that would catch a
// regression in it.

import { drainPerfEvents, prepareFrameMeasurementWindow } from '../perfCourseProbe.mjs';
import { summarizeDurations } from '../perfSamples.mjs';
import {
  assertTypingRunIsReal,
  measureTypingLatency,
  placeCursorAtDocumentEnd,
} from './measureTypingLatency.mjs';

export const TYPING_MONSTER_LEG_NAME = 'typing-monster';

export const TYPING_MONSTER_KEYSTROKES = 100;

export async function runTypingMonsterLeg(client) {
  await prepareFrameMeasurementWindow(client);
  const cursor = await placeCursorAtDocumentEnd(client);
  const run = await measureTypingLatency(
    client,
    TYPING_MONSTER_KEYSTROKES,
    TYPING_MONSTER_LEG_NAME,
  );
  assertTypingRunIsReal(run, TYPING_MONSTER_KEYSTROKES, TYPING_MONSTER_LEG_NAME);

  const summary = summarizeDurations(run.deltasMs);
  return {
    name: TYPING_MONSTER_LEG_NAME,
    headline: { label: 'keystroke p50', value: summary.p50Ms, unit: 'ms' },
    metrics: {
      keystrokeP50Ms: summary.p50Ms,
      keystrokeP95Ms: summary.p95Ms,
      keystrokeMaxMs: summary.maxMs,
      docLengthChars: run.lengthAfter,
      cursorStrategy: cursor.strategy,
    },
    samples: { keystrokeMs: run.deltasMs },
    events: await drainPerfEvents(client),
  };
}
