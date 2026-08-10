// Leg 2 — launch to first visible character.
//
// Continue from the same fresh process as cold-start, invoke the app's real
// Cmd/Ctrl+N shortcut, type through CodeMirror's contenteditable input path,
// and stop only after the character is present in a visible editor on two
// animation frames. The page reports an epoch timestamp at that endpoint so
// WebSocket response latency is not included.

import { drainPerfEvents, runBoundedScript } from '../perfCourseProbe.mjs';

export const JOT_FIRST_CHARACTER_LEG_NAME = 'jot-first-character';

const FIRST_CHARACTER = 'x';

export async function runJotFirstCharacterLeg(client, launchStartedAt) {
  const result = await runBoundedScript(
    client,
    `(async () => {
      const scriptStartedAtEpochMs = performance.timeOrigin + performance.now();
      const primaryModifier = /Mac|iPhone|iPad/i.test(navigator.userAgent)
        ? { metaKey: true }
        : { ctrlKey: true };
      const newNoteRoute = new Promise((resolve, reject) => {
        const timeout = setTimeout(() => {
          window.removeEventListener('hashchange', handleHashChange);
          reject(new Error('new-note shortcut did not route within 10s'));
        }, 10_000);
        function handleHashChange() {
          if (location.hash !== '#/note/new') return;
          clearTimeout(timeout);
          window.removeEventListener('hashchange', handleHashChange);
          resolve(performance.timeOrigin + performance.now());
        }
        window.addEventListener('hashchange', handleHashChange);
        handleHashChange();
      });
      window.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'n',
        bubbles: true,
        cancelable: true,
        ...primaryModifier,
      }));
      const shortcutDispatchedAtEpochMs = performance.timeOrigin + performance.now();
      const routeReadyAtEpochMs = await newNoteRoute;
      const content = document.querySelector('.cm-content');
      const readyRect = content instanceof HTMLElement ? content.getBoundingClientRect() : null;
      if (!(content instanceof HTMLElement) || !readyRect || readyRect.width <= 0 || readyRect.height <= 0) {
        throw new Error('new-note shortcut did not mount a visible .cm-content');
      }
      const editorVisibleAtEpochMs = performance.timeOrigin + performance.now();
      const editorReadyAtEpochMs = performance.timeOrigin + performance.now();

      content.focus();
      document.execCommand('insertText', false, ${JSON.stringify(FIRST_CHARACTER)});
      const characterInsertedAtEpochMs = performance.timeOrigin + performance.now();
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

      const renderedText = content.textContent ?? '';
      const rect = content.getBoundingClientRect();
      const style = getComputedStyle(content);
      const visiblyPainted = document.visibilityState === 'visible'
        && style.display !== 'none'
        && style.visibility !== 'hidden'
        && Number(style.opacity) > 0
        && rect.width > 0
        && rect.height > 0
        && rect.bottom > 0
        && rect.top < innerHeight
        && renderedText.includes(${JSON.stringify(FIRST_CHARACTER)});
      if (!visiblyPainted) {
        throw new Error('first character did not reach a visible editor');
      }

      return {
        scriptStartedAtEpochMs,
        shortcutDispatchedAtEpochMs,
        editorVisibleAtEpochMs,
        routeReadyAtEpochMs,
        editorReadyAtEpochMs,
        characterInsertedAtEpochMs,
        paintedAtEpochMs: performance.timeOrigin + performance.now(),
        route: location.hash,
        renderedText,
        editorRect: { top: rect.top, bottom: rect.bottom, width: rect.width, height: rect.height },
        visibilityState: document.visibilityState,
      };
    })()`,
    JOT_FIRST_CHARACTER_LEG_NAME,
    { timeoutMs: 15_000 },
  );

  const launchToFirstCharacterMs = result.paintedAtEpochMs - launchStartedAt;
  if (!Number.isFinite(launchToFirstCharacterMs) || launchToFirstCharacterMs < 0) {
    throw new Error(
      `${JOT_FIRST_CHARACTER_LEG_NAME}: invalid launch-to-paint duration ${launchToFirstCharacterMs}`,
    );
  }
  const events = await drainPerfEvents(client);
  const hydrationProjected = events.find(
    (event) => event.name === 'startup:initNotes: hydration projected',
  );

  // The measurement ends above. Persist the draft afterward so the following
  // navigation-heavy legs start from a settled note session rather than
  // racing the new-note save pipeline.
  const cleanupStartedAt = Date.now();
  await client.flushSave();
  const postPaintFlushMs = Date.now() - cleanupStartedAt;

  return {
    name: JOT_FIRST_CHARACTER_LEG_NAME,
    headline: {
      label: 'launch → first visible char',
      value: launchToFirstCharacterMs,
      unit: 'ms',
    },
    metrics: {
      launchToFirstCharacterMs,
      launchToShortcutMs: result.shortcutDispatchedAtEpochMs - launchStartedAt,
      shortcutToEditorReadyMs: result.editorReadyAtEpochMs - result.shortcutDispatchedAtEpochMs,
      shortcutToEditorVisibleMs: result.editorVisibleAtEpochMs - result.shortcutDispatchedAtEpochMs,
      shortcutToRouteReadyMs: result.routeReadyAtEpochMs - result.shortcutDispatchedAtEpochMs,
      editorReadyToInsertedMs: result.characterInsertedAtEpochMs - result.editorReadyAtEpochMs,
      insertedToPaintedMs: result.paintedAtEpochMs - result.characterInsertedAtEpochMs,
      ...(hydrationProjected ? { notesHydratedMs: hydrationProjected.durationMs } : {}),
      paintedAtEpochMs: result.paintedAtEpochMs,
      postPaintFlushMs,
    },
    samples: result,
    events,
  };
}
