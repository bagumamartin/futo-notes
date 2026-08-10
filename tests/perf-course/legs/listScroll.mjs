// Leg 5 — scrolling the note list.
//
// The sidebar renders every note row (no virtualization), so a 5000-note vault
// is where list-render cost shows up. The app's own rAF probe records the
// inter-frame deltas while the runner animates the scroll container from top
// to bottom and back.

import {
  drainPerfEvents,
  runBoundedScript,
  waitForResponsiveMainThread,
} from '../perfCourseProbe.mjs';
import { DROPPED_FRAME_THRESHOLD_MS, fractionAbove, summarizeDurations } from '../perfSamples.mjs';

export const LIST_SCROLL_LEG_NAME = 'list-scroll';

const SCROLL_CONTAINER_SELECTOR = '.folder-tree-scroll';
// A list that is not several screens tall would make the scroll a no-op, so
// the leg refuses to report a number rather than measuring nothing.
const MINIMUM_SCROLLABLE_RATIO = 3;
const SCROLL_DURATION_MS = 4_000;

export async function runListScrollLeg(client) {
  // The typing leg leaves a 2MB save and a reindex behind. Frame deltas
  // measured through that aftermath would be the save's, not the list's, so
  // wait for the main thread to come back and report how long it took.
  const settleAfterTypingMs = await waitForResponsiveMainThread(client, {
    label: LIST_SCROLL_LEG_NAME,
  });

  const container = await client.readWebview(
    `(() => {
      const el = document.querySelector(${JSON.stringify(SCROLL_CONTAINER_SELECTOR)});
      if (!el) return { present: false };
      return { present: true, scrollHeight: el.scrollHeight, clientHeight: el.clientHeight };
    })()`,
    'list scroll container',
  );
  if (!container?.present) {
    throw new Error(
      `${LIST_SCROLL_LEG_NAME}: no ${SCROLL_CONTAINER_SELECTOR} in the DOM — the note-list sidebar ` +
        'is not rendered, so list-scroll cost cannot be measured on this build',
    );
  }
  const ratio = container.scrollHeight / Math.max(container.clientHeight, 1);
  if (ratio < MINIMUM_SCROLLABLE_RATIO) {
    throw new Error(
      `${LIST_SCROLL_LEG_NAME}: the note list is only ${ratio.toFixed(1)}× its viewport ` +
        `(scrollHeight ${container.scrollHeight}, clientHeight ${container.clientHeight}) — ` +
        'the vault did not load, or the sidebar is showing a different view',
    );
  }

  await client.readWebview(
    `(() => { window.__perfCourse.startFrameProbe(); return 'started'; })()`,
    'startFrameProbe',
  );
  const scroll = await runBoundedScript(
    client,
    `(async () => {
      const el = document.querySelector(${JSON.stringify(SCROLL_CONTAINER_SELECTOR)});
      if (!el) throw new Error('the note-list scroll container disappeared mid-leg');
      const maxScrollTop = el.scrollHeight - el.clientHeight;
      const startedAt = performance.now();
      let steps = 0;
      await new Promise((resolve) => {
        function step(now) {
          const progress = Math.min((now - startedAt) / ${SCROLL_DURATION_MS}, 1);
          // Triangle sweep: top to bottom by the halfway point, back to top.
          const position = progress <= 0.5 ? progress * 2 : (1 - progress) * 2;
          el.scrollTop = Math.round(maxScrollTop * position);
          steps += 1;
          if (progress >= 1) resolve();
          else requestAnimationFrame(step);
        }
        requestAnimationFrame(step);
      });
      return { steps, maxScrollTop, elapsedMs: performance.now() - startedAt };
    })()`,
    'listScrollSweep',
  );
  const probe = await client.readWebview('window.__perfCourse.stopFrameProbe()', 'stopFrameProbe');

  const deltasMs = probe?.deltasMs ?? [];
  if (deltasMs.length === 0) {
    throw new Error(
      `${LIST_SCROLL_LEG_NAME}: the frame probe recorded no frames during a ${SCROLL_DURATION_MS}ms scroll`,
    );
  }

  const frames = summarizeDurations(deltasMs);
  return {
    name: LIST_SCROLL_LEG_NAME,
    headline: { label: 'frame p95', value: frames.p95Ms, unit: 'ms' },
    metrics: {
      settleAfterTypingMs,
      frameP50Ms: frames.p50Ms,
      frameP95Ms: frames.p95Ms,
      longestStallMs: frames.maxMs,
      droppedFramePercent: fractionAbove(deltasMs, DROPPED_FRAME_THRESHOLD_MS) * 100,
      frameCount: probe.frames,
      scrollSteps: scroll.steps,
      maxScrollTopPx: scroll.maxScrollTop,
      listScrollHeightPx: container.scrollHeight,
    },
    samples: { frameDeltasMs: deltasMs },
    events: await drainPerfEvents(client),
  };
}
