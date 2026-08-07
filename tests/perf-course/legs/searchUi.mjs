// Leg 7 — the search popup, driven the way a user drives it.
//
// Leg 6 times the engine; this one times what the user waits for: the popup's
// 100ms debounce, the query, and rendering the result rows. The popup is
// component-local state with no test hook, so it is opened with the real
// Cmd/Ctrl+P accelerator and typed into with value + input events.
//
// Best effort by design: if this build's popup cannot be driven that way the
// leg records a loud, explicit skip rather than pretending to have measured
// something.

import { sleep } from '../../lib/mcp-client.mjs';
import { drainPerfEvents, runBoundedScript } from '../perfCourseProbe.mjs';
import { summarizeDurations } from '../perfSamples.mjs';

export const SEARCH_UI_LEG_NAME = 'search-ui';

const TYPED_QUERY = 'checklist';
// Longer than SearchPopup's 100ms debounce, so every keystroke gets its own
// query rather than being coalesced into the next one.
const KEYSTROKE_INTERVAL_MS = 150;
const POPUP_OPEN_TIMEOUT_MS = 5_000;
const FINAL_QUERY_TIMEOUT_MS = 15_000;
const POPUP_CLOSE_TIMEOUT_MS = 5_000;

export async function runSearchUiLeg(client) {
  const opened = await openSearchPopup(client);
  if (!opened.present) {
    return skippedLeg(
      `the Cmd/Ctrl+P accelerator did not open the search popup within ${POPUP_OPEN_TIMEOUT_MS}ms`,
    );
  }

  const events = [];
  let queryEvents;
  try {
    const typed = await typeQueryIntoPopup(client, events);
    if (!typed.valueReflected) {
      return skippedLeg(
        `the popup input did not accept synthetic value + input events (read back "${typed.readBackValue}")`,
      );
    }
    queryEvents = await collectQueryEvents(client, events);
  } finally {
    await closeSearchPopup(client);
  }

  if (queryEvents.length === 0) {
    throw new Error(
      `${SEARCH_UI_LEG_NAME}: the popup accepted "${TYPED_QUERY}" but emitted no search:query spans — ` +
        'the UI search path ran nothing, or every query was superseded before it resolved',
    );
  }

  const latencies = summarizeDurations(queryEvents.map((event) => event.durationMs));
  return {
    name: SEARCH_UI_LEG_NAME,
    headline: { label: 'UI query p50', value: latencies.p50Ms, unit: 'ms' },
    metrics: {
      queryCount: queryEvents.length,
      queryP50Ms: latencies.p50Ms,
      queryP95Ms: latencies.p95Ms,
      queryMaxMs: latencies.maxMs,
    },
    samples: {
      queries: queryEvents.map((event) => ({ detail: event.detail, durationMs: event.durationMs })),
    },
    events,
  };
}

function skippedLeg(reason) {
  console.log(`  SKIPPED (${reason})`);
  return {
    name: SEARCH_UI_LEG_NAME,
    skipped: { reason },
    headline: null,
    metrics: {},
    samples: {},
    events: [],
  };
}

async function openSearchPopup(client) {
  // registerNotesShellShortcuts listens on window with addEventListener, so a
  // synthetic keydown reaches it. Both modifiers are set because the handler
  // picks meta on macOS and ctrl elsewhere.
  await client.readWebview(
    `(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'p', bubbles: true, cancelable: true, metaKey: true, ctrlKey: true,
      }));
      return 'dispatched';
    })()`,
    'open search popup',
  );
  const deadline = Date.now() + POPUP_OPEN_TIMEOUT_MS;
  while (Date.now() < deadline) {
    const present = await client.readWebview(
      `Boolean(document.querySelector('.search-input'))`,
      'search input present',
    );
    if (present) return { present: true };
    await sleep(200);
  }
  return { present: false };
}

async function typeQueryIntoPopup(client, events) {
  let readBackValue = '';
  for (let index = 0; index < TYPED_QUERY.length; index += 1) {
    readBackValue = await runBoundedScript(
      client,
      `(() => {
        const input = document.querySelector('.search-input');
        if (!input) throw new Error('the search popup closed mid-query');
        input.focus();
        input.value = ${JSON.stringify(TYPED_QUERY)}.slice(0, ${index + 1});
        input.dispatchEvent(new Event('input', { bubbles: true }));
        return input.value;
      })()`,
      `search-ui keystroke ${index + 1}`,
    );
    await sleep(KEYSTROKE_INTERVAL_MS);
    events.push(...(await drainPerfEvents(client)));
  }
  return { valueReflected: readBackValue === TYPED_QUERY, readBackValue };
}

async function collectQueryEvents(client, events) {
  // The last keystroke's query is still in flight when typing stops; wait for
  // it rather than dropping the one measurement of a fully typed query.
  const deadline = Date.now() + FINAL_QUERY_TIMEOUT_MS;
  while (Date.now() < deadline) {
    events.push(...(await drainPerfEvents(client)));
    if (
      events.some((event) => event.name === 'search:query' && event.detail?.startsWith(TYPED_QUERY))
    ) {
      break;
    }
    await sleep(200);
  }
  return events.filter((event) => event.name === 'search:query');
}

async function closeSearchPopup(client) {
  await client.readWebview(
    `(() => {
      const input = document.querySelector('.search-input');
      if (!input) return 'already closed';
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
      return 'escaped';
    })()`,
    'close search popup',
  );
  const deadline = Date.now() + POPUP_CLOSE_TIMEOUT_MS;
  while (Date.now() < deadline) {
    const present = await client.readWebview(
      `Boolean(document.querySelector('.search-input'))`,
      'search input present',
    );
    if (!present) return;
    // Escape is handled on the panel; clicking the overlay is the other
    // documented way out and costs nothing to try.
    await client.readWebview(
      `(() => { document.querySelector('.search-overlay')?.click(); return 'clicked'; })()`,
      'click search overlay',
    );
    await sleep(200);
  }
  throw new Error(
    `${SEARCH_UI_LEG_NAME}: the search popup stayed open after Escape and an overlay click — ` +
      'later legs cannot reach the editor',
  );
}
