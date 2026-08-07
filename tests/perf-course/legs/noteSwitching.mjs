// Leg 4 — switching between notes.
//
// Three rounds over the same ten medium notes. Round 1 is every note's first
// open in this instance; rounds 2 and 3 are the steady state, so the pair of
// medians shows what warming actually buys.

import { openNoteAndMeasure } from '../perfCourseProbe.mjs';
import { summarizeDurations } from '../perfSamples.mjs';

export const NOTE_SWITCHING_LEG_NAME = 'note-switching';

const ROUNDS = 3;
const NOTES_PER_ROUND = 10;
const OPEN_TIMEOUT_MS = 20_000;

export async function runNoteSwitchingLeg(client, manifest) {
  const noteIds = (manifest.tabSwitchNotes ?? []).slice(0, NOTES_PER_ROUND);
  if (noteIds.length < NOTES_PER_ROUND) {
    throw new Error(
      `${NOTE_SWITCHING_LEG_NAME}: the manifest lists ${noteIds.length} tab-switch notes, need ${NOTES_PER_ROUND}`,
    );
  }

  const firstOpenMs = [];
  const steadyStateMs = [];
  const events = [];
  for (let round = 0; round < ROUNDS; round += 1) {
    for (const noteId of noteIds) {
      const open = await openNoteAndMeasure(client, noteId, { timeoutMs: OPEN_TIMEOUT_MS });
      events.push(...open.events);
      if (round === 0) firstOpenMs.push(open.noteOpen.durationMs);
      else steadyStateMs.push(open.noteOpen.durationMs);
    }
  }

  const first = summarizeDurations(firstOpenMs);
  const steady = summarizeDurations(steadyStateMs);
  return {
    name: NOTE_SWITCHING_LEG_NAME,
    headline: { label: 'steady-state open p50', value: steady.p50Ms, unit: 'ms' },
    metrics: {
      firstOpenP50Ms: first.p50Ms,
      firstOpenP95Ms: first.p95Ms,
      steadyStateP50Ms: steady.p50Ms,
      steadyStateP95Ms: steady.p95Ms,
      steadyStateMaxMs: steady.maxMs,
    },
    samples: { firstOpenMs, steadyStateMs },
    events,
  };
}
