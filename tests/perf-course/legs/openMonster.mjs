// Leg 2 — opening the monster note.
//
// Alternate a medium note with the ~2MB `monster` note five times, so each
// monster open is a genuine open (a different note was loaded in between) and
// the samples cover both the cold first open and warmer repeats.

import { openNoteAndMeasure } from '../perfCourseProbe.mjs';
import { summarizeDurations } from '../perfSamples.mjs';

export const OPEN_MONSTER_LEG_NAME = 'open-monster';

const REPETITIONS = 5;
const MEDIUM_OPEN_TIMEOUT_MS = 20_000;
// Deliberately generous: a monster open that takes 15s is a finding worth
// recording as a number, not a timeout that aborts the rest of the course.
const MONSTER_OPEN_TIMEOUT_MS = 60_000;

export async function runOpenMonsterLeg(client, manifest) {
  const mediumIds = manifest.tabSwitchNotes ?? [];
  const monsterId = manifest.specials?.monster;
  if (mediumIds.length === 0 || !monsterId) {
    throw new Error(
      `${OPEN_MONSTER_LEG_NAME}: the course manifest has no tabSwitchNotes or no monster special`,
    );
  }

  const monsterOpenMs = [];
  const mediumOpenMs = [];
  const events = [];
  for (let repetition = 0; repetition < REPETITIONS; repetition += 1) {
    const medium = await openNoteAndMeasure(client, mediumIds[repetition % mediumIds.length], {
      timeoutMs: MEDIUM_OPEN_TIMEOUT_MS,
    });
    mediumOpenMs.push(medium.noteOpen.durationMs);
    events.push(...medium.events);

    const monster = await openNoteAndMeasure(client, monsterId, {
      timeoutMs: MONSTER_OPEN_TIMEOUT_MS,
    });
    monsterOpenMs.push(monster.noteOpen.durationMs);
    events.push(...monster.events);
  }

  const monster = summarizeDurations(monsterOpenMs);
  return {
    name: OPEN_MONSTER_LEG_NAME,
    headline: { label: 'monster open p50', value: monster.p50Ms, unit: 'ms' },
    metrics: {
      monsterMinMs: monster.minMs,
      monsterP50Ms: monster.p50Ms,
      monsterMaxMs: monster.maxMs,
      mediumP50Ms: summarizeDurations(mediumOpenMs).p50Ms,
    },
    samples: { monsterOpenMs, mediumOpenMs },
    events,
  };
}
