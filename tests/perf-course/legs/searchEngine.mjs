// Leg 6 — the search engine itself.
//
// Times `__testSearch.search()`, the real store boundary, on three planted
// tokens of very different selectivity, bypassing the popup's debounce and
// rendering so the number is the engine's.

import { drainPerfEvents, runBoundedScript } from '../perfCourseProbe.mjs';
import { summarizeDurations } from '../perfSamples.mjs';

export const SEARCH_ENGINE_LEG_NAME = 'search-engine';

const QUERIES_PER_TOKEN = 5;
// src/lib/localNoteStore.ts caps a search at 50 hits, so a token planted in
// 2000 notes can only ever come back with 50.
const SEARCH_RESULT_LIMIT = 50;
// A cold Tantivy index answers with zero hits until the background indexer
// finishes; waiting for the rare token to resolve keeps that from being
// mistaken for a search regression.
const INDEX_WARMUP_TIMEOUT_MS = 180_000;
const INDEX_WARMUP_POLL_MS = 1_000;

export async function runSearchEngineLeg(client, manifest) {
  const plantedTokens = manifest.plantedTokens ?? {};
  const tokens = Object.keys(plantedTokens);
  if (tokens.length === 0) {
    throw new Error(`${SEARCH_ENGINE_LEG_NAME}: the course manifest plants no search tokens`);
  }
  const rareToken = tokens.reduce((rarest, token) =>
    plantedTokens[token] < plantedTokens[rarest] ? token : rarest,
  );
  const indexWarmupMs = await waitForSearchIndex(client, rareToken, plantedTokens[rareToken]);

  const perToken = {};
  const implausible = [];
  for (const token of tokens) {
    const durationsMs = [];
    const counts = [];
    for (let query = 0; query < QUERIES_PER_TOKEN; query += 1) {
      const result = await runQuery(client, token);
      durationsMs.push(result.durationMs);
      counts.push(result.count);
    }
    const expectedCount = Math.min(plantedTokens[token], SEARCH_RESULT_LIMIT);
    const observedCount = counts[counts.length - 1];
    perToken[token] = {
      ...summarizeDurations(durationsMs),
      durationsMs,
      counts,
      plantedInNotes: plantedTokens[token],
      expectedCount,
      observedCount,
    };
    // A token that answers with a wildly different number of notes than the
    // vault planted means the run measured a broken or half-built index; a
    // fast wrong answer is not a passing leg.
    if (observedCount < Math.ceil(expectedCount * 0.8) || observedCount > expectedCount) {
      implausible.push(`${token}: expected ~${expectedCount} results, got ${observedCount}`);
    }
  }
  if (implausible.length > 0) {
    throw new Error(
      `${SEARCH_ENGINE_LEG_NAME}: implausible result counts — ${implausible.join('; ')}`,
    );
  }

  const allDurationsMs = Object.values(perToken).flatMap((token) => token.durationsMs);
  return {
    name: SEARCH_ENGINE_LEG_NAME,
    headline: {
      label: `"${rareToken}" p50`,
      value: perToken[rareToken].p50Ms,
      unit: 'ms',
    },
    metrics: {
      indexWarmupMs,
      overallP50Ms: summarizeDurations(allDurationsMs).p50Ms,
      ...Object.fromEntries(
        Object.entries(perToken).map(([token, stats]) => [`${token}P50Ms`, stats.p50Ms]),
      ),
    },
    samples: { perToken },
    events: await drainPerfEvents(client),
  };
}

async function runQuery(client, token) {
  return runBoundedScript(
    client,
    `(async () => {
      const startedAt = performance.now();
      const results = await window.__testSearch.search(${JSON.stringify(token)});
      return {
        durationMs: performance.now() - startedAt,
        count: Array.isArray(results) ? results.length : -1,
      };
    })()`,
    `search ${token}`,
  );
}

async function waitForSearchIndex(client, token, plantedCount) {
  const startedAt = Date.now();
  const wanted = Math.min(plantedCount, SEARCH_RESULT_LIMIT);
  while (Date.now() - startedAt < INDEX_WARMUP_TIMEOUT_MS) {
    const { count } = await runQuery(client, token);
    if (count >= wanted) return Date.now() - startedAt;
    await new Promise((resolve) => setTimeout(resolve, INDEX_WARMUP_POLL_MS));
  }
  throw new Error(
    `${SEARCH_ENGINE_LEG_NAME}: the search index never returned the ${wanted} planted "${token}" ` +
      `notes within ${INDEX_WARMUP_TIMEOUT_MS}ms`,
  );
}
