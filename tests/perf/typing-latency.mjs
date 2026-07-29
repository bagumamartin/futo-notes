#!/usr/bin/env node

import { performance } from 'node:perf_hooks';
import { parseArgs } from 'node:util';

import { formatMilliseconds, parsePositiveInteger, runProbe, summarizeDurations } from './lib.mjs';

const PROBE_NAME = 'typing-latency';
const LARGE_NOTE_PROBE_NAME = 'typing-latency-large';
const DEFAULT_KEYSTROKES = 120;
const DEFAULT_CADENCE_MS = 70;
const EDITOR_READY_TIMEOUT_MS = 10_000;
const INITIAL_BATCH_SIZE = 10;
const SLOW_BATCH_MS = 2_500;
// Dispatch should fit one 60fps frame; p95 allows limited scheduling variance.
const BUDGETS = [
  { metric: 'dispatch.medianMs', budget: 16.7 },
  { metric: 'dispatch.p95Ms', budget: 25 },
];
const INSERT_CHARACTERS = 'abcdefghijklmnopqrstuvwxyz';
const USAGE =
  'typing-latency.mjs --port <N> | --log-file <path> ' +
  '[--note <note-id>] [--keystrokes <N>] [--cadence-ms <N>] [--check]';

const { values: args } = parseArgs({
  options: {
    port: { type: 'string' },
    'log-file': { type: 'string' },
    note: { type: 'string' },
    keystrokes: { type: 'string', default: String(DEFAULT_KEYSTROKES) },
    'cadence-ms': { type: 'string', default: String(DEFAULT_CADENCE_MS) },
    check: { type: 'boolean', default: false },
  },
});

await runProbe({
  name: PROBE_NAME,
  failureLabel: 'Typing-latency',
  usage: USAGE,
  args,
  budgets: BUDGETS,
  measure: async (ws, { executeJson, sleep }) => {
    const noteId = parseNoteId();
    const probeName = noteId === undefined ? PROBE_NAME : LARGE_NOTE_PROBE_NAME;
    const keystrokes = parsePositiveInteger(args.keystrokes, '--keystrokes');
    const cadenceMs = parsePositiveInteger(args['cadence-ms'], '--cadence-ms');

    const seededNoteId = noteId === undefined ? generateSeededNoteId() : null;
    await sleep(500);
    await prepareEditor(ws, noteId, seededNoteId, executeJson, sleep);
    const initialState = await getEditorState(ws, executeJson);
    if (noteId === undefined && initialState.editorContent !== '') {
      throw new Error(
        `Typing probe requires an empty editor, got ${initialState.editorContent.length} characters`,
      );
    }
    // A missing --note id opens as an empty deferred note that looks ready;
    // measuring it would mislabel empty-editor numbers as the large-note run
    // (and an autosave could create the note). Empty notes belong to default mode.
    if (noteId !== undefined && initialState.editorContent === '') {
      throw new Error(
        `--note ${JSON.stringify(noteId)} opened empty — missing from the vault or an empty note; ` +
          'refusing to measure it as a large-note run',
      );
    }

    await executeJson(
      ws,
      `(() => {
        window.__typingProbeGeneration = (window.__typingProbeGeneration ?? 0) + 1;
        return JSON.stringify(window.__typingProbeGeneration);
      })()`,
      'probe generation start',
    );
    console.log(
      `Dispatching ${keystrokes} single-character inserts at a ${cadenceMs}ms cadence...`,
    );
    const originalContent = initialState.editorContent;
    let measured = false;
    try {
      const latencySamples = [];
      const dispatchSamples = [];
      let expectedContent = '';
      const initialDocumentLength = initialState.editorContent.length;

      // Preflight one keystroke to size the first batch: adaptive halving only
      // reacts to COMPLETED batches, so a heavy regression (e.g. 850ms/keystroke)
      // would blow the bridge's hard 5s timeout on the first 10-key batch and
      // report a timeout instead of measurements.
      const preflight = await dispatchBatchAndMeasure(ws, executeJson, 0, 1, keystrokes, cadenceMs);
      if (!Array.isArray(preflight) || preflight.length !== 1) {
        throw new Error('Preflight keystroke returned no sample');
      }
      assertKeystrokeSample(preflight[0]);
      latencySamples.push(preflight[0].latencyMs);
      dispatchSamples.push(preflight[0].dispatchMs);
      expectedContent += preflight[0].character;
      const perKeystrokeMs = preflight[0].latencyMs + cadenceMs;
      let batchSize = Math.max(
        1,
        Math.min(INITIAL_BATCH_SIZE, Math.floor(SLOW_BATCH_MS / perKeystrokeMs)),
      );

      for (let index = 1; index < keystrokes;) {
        const currentBatchSize = Math.min(batchSize, keystrokes - index);
        const batchStartedAt = performance.now();
        const samples = await dispatchBatchAndMeasure(
          ws,
          executeJson,
          index,
          currentBatchSize,
          keystrokes,
          cadenceMs,
        );
        const batchWallTimeMs = performance.now() - batchStartedAt;
        if (!Array.isArray(samples) || samples.length !== currentBatchSize) {
          throw new Error(
            `Keystrokes ${index + 1}-${index + currentBatchSize} returned ` +
              `${Array.isArray(samples) ? samples.length : 'no'} samples`,
          );
        }

        for (const sample of samples) {
          assertKeystrokeSample(sample);
          latencySamples.push(sample.latencyMs);
          dispatchSamples.push(sample.dispatchMs);
          expectedContent += sample.character;
        }
        index += currentBatchSize;

        // Keep later calls below the bridge's hard timeout when a regression makes batches slow.
        if (batchWallTimeMs > SLOW_BATCH_MS) batchSize = Math.max(1, Math.floor(batchSize / 2));
      }

      const finalState = await getEditorState(ws, executeJson);
      if (
        noteId !== undefined &&
        finalState.editorContent.length !== initialDocumentLength + keystrokes
      ) {
        throw new Error(
          `Existing note grew by ${finalState.editorContent.length - initialDocumentLength} ` +
            `characters instead of ${keystrokes}`,
        );
      }
      if (noteId === undefined && finalState.editorContent !== expectedContent) {
        throw new Error(
          `Editor outcome mismatch: expected the ${keystrokes}-character insertion sequence, ` +
            `got ${JSON.stringify(finalState.editorContent.slice(0, 160))}`,
        );
      }

      const measurement = {
        probe: probeName,
        measuredAt: new Date().toISOString(),
        config: {
          keystrokes,
          cadenceMs,
          paintBoundary: 'double-requestAnimationFrame',
          ...(noteId === undefined ? {} : { noteId }),
        },
        latency: summarizeDurations(latencySamples),
        dispatch: summarizeDurations(dispatchSamples),
        finalDocumentLength: finalState.editorContent.length,
      };
      measured = true;
      return measurement;
    } finally {
      // Restore first (also flushes pending saves so no timer can recreate the
      // note), then delete the run's own seeded note — scripts clean up every
      // demo note they create. --note mode never deletes: not ours.
      const restoreError = await restoreEditorContent(ws, originalContent, executeJson);
      const cleanupError =
        seededNoteId === null ? null : await deleteSeededNote(ws, seededNoteId, executeJson);
      const integrityError = restoreError ?? cleanupError;
      // A failed restore/cleanup leaves probe data in the vault — that must
      // fail the probe, but never mask an error the measurement already threw.
      if (integrityError && measured) {
        throw new Error(`Probe vault cleanup failed: ${integrityError}`);
      }
      if (integrityError) {
        console.error(`Warning: vault cleanup also failed: ${integrityError}`);
      }
    }
  },
  printMeasurement: printSummary,
});

function parseNoteId() {
  if (args.note === undefined) return undefined;
  if (args.note.length === 0) throw new Error('--note must not be empty');
  return args.note;
}

function generateSeededNoteId() {
  // Random per run: a fixed name could collide with (and via seed-bind +
  // autosave, overwrite) a real note carrying that title in the vault.
  return `typing perf probe ${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

async function prepareEditor(ws, noteId, seededNoteId, executeJson, sleep) {
  const route = noteId === undefined ? '#/note/new' : `#/note/${encodeURIComponent(noteId)}`;
  await executeJson(
    ws,
    `(() => {
      window.location.hash = ${JSON.stringify(route)};
      return JSON.stringify({ route: window.location.hash });
    })()`,
    'editor navigation',
  );

  const startedAt = Date.now();
  while (Date.now() - startedAt < EDITOR_READY_TIMEOUT_MS) {
    const readiness = await getEditorReadiness(ws, noteId, 'editor readiness check', executeJson);
    if (
      readiness.hasHook &&
      readiness.canType &&
      readiness.hasEditor &&
      readiness.hasRequestedNote
    ) {
      break;
    }
    await sleep(200);
  }

  const readiness = await getEditorReadiness(
    ws,
    noteId,
    'final editor readiness check',
    executeJson,
  );
  if (
    !readiness.hasHook ||
    !readiness.canType ||
    !readiness.hasEditor ||
    !readiness.hasRequestedNote
  ) {
    throw new Error(
      `Editor did not become ready within ${EDITOR_READY_TIMEOUT_MS}ms ` +
        `(hook=${readiness.hasHook}, typeInEditor=${readiness.canType}, ` +
        `editor=${readiness.hasEditor}, requestedNote=${readiness.hasRequestedNote})`,
    );
  }

  if (noteId !== undefined) {
    await executeJson(
      ws,
      `(async () => {
        await new Promise((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(resolve))
        );
        return JSON.stringify(window.__notesShellTest.getState());
      })()`,
      'existing editor setup',
    );
    return;
  }

  await executeJson(
    ws,
    `(async () => {
      window.__notesShellTest.seedOpenNote(${JSON.stringify(seededNoteId)}, '');
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve))
      );
      const state = window.__notesShellTest.getState();
      return JSON.stringify({
        editorContent: state.editorContent,
        hasEditor: Boolean(document.querySelector('.cm-editor'))
      });
    })()`,
    'empty editor setup',
  );
}

async function getEditorReadiness(ws, noteId, operation, executeJson) {
  const expectedTitle =
    noteId === undefined ? undefined : noteId.slice(noteId.lastIndexOf('/') + 1);
  return executeJson(
    ws,
    `(() => {
      const hook = window.__notesShellTest;
      const state = hook?.getState?.();
      return JSON.stringify({
        hasHook: Boolean(hook),
        canType: typeof hook?.typeInEditor === 'function',
        hasEditor: Boolean(document.querySelector('.cm-editor')),
        hasRequestedNote: ${
          noteId === undefined
            ? 'true'
            : `state?.originalId === ${JSON.stringify(noteId)} && ` +
              `state?.title === ${JSON.stringify(expectedTitle)}`
        }
      });
    })()`,
    operation,
  );
}

async function dispatchBatchAndMeasure(
  ws,
  executeJson,
  startIndex,
  batchSize,
  totalKeystrokes,
  cadenceMs,
) {
  const characters = Array.from(
    { length: batchSize },
    (_, offset) => INSERT_CHARACTERS[(startIndex + offset) % INSERT_CHARACTERS.length],
  );
  return executeJson(
    ws,
    `(async () => {
      const hook = window.__notesShellTest;
      if (!hook || typeof hook.typeInEditor !== 'function') {
        throw new Error('window.__notesShellTest.typeInEditor is unavailable');
      }

      const characters = ${JSON.stringify(characters)};
      const samples = [];
      const generation = window.__typingProbeGeneration;
      for (let offset = 0; offset < characters.length; offset += 1) {
        // A batch whose bridge request timed out keeps running in the webview;
        // the generation bump from the restore step makes it stop typing.
        if (window.__typingProbeGeneration !== generation) {
          throw new Error('typing batch superseded (probe restored or restarted)');
        }
        const cadenceStartedAt = performance.now();
        const character = characters[offset];
        const beforeLength = hook.getState().editorContent.length;
        const dispatchStartedAt = performance.now();
        const content = hook.typeInEditor(character);
        const dispatchCompletedAt = performance.now();
        const paintedAt = await new Promise((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(resolve))
        );
        samples.push({
          index: ${startIndex} + offset,
          character,
          beforeLength,
          afterLength: content.length,
          dispatchMs: dispatchCompletedAt - dispatchStartedAt,
          latencyMs: paintedAt - dispatchStartedAt
        });

        const hasMoreKeystrokes = ${startIndex} + offset + 1 < ${totalKeystrokes};
        const remainingCadenceMs = ${cadenceMs} - (performance.now() - cadenceStartedAt);
        if (hasMoreKeystrokes && remainingCadenceMs > 0) {
          await new Promise((resolve) => setTimeout(resolve, remainingCadenceMs));
        }
      }
      return JSON.stringify(samples);
    })()`,
    `keystrokes ${startIndex + 1}-${startIndex + batchSize}`,
  );
}

function assertKeystrokeSample(sample) {
  if (sample.afterLength !== sample.beforeLength + 1) {
    throw new Error(
      `Keystroke ${sample.index + 1} did not insert exactly one character ` +
        `(before=${sample.beforeLength}, after=${sample.afterLength})`,
    );
  }
  if (!Number.isFinite(sample.latencyMs) || sample.latencyMs < 0) {
    throw new Error(`Keystroke ${sample.index + 1} returned invalid latency ${sample.latencyMs}`);
  }
}

async function getEditorState(ws, executeJson) {
  return executeJson(
    ws,
    `(() => {
      const hook = window.__notesShellTest;
      if (!hook) throw new Error('window.__notesShellTest is unavailable');
      return JSON.stringify(hook.getState());
    })()`,
    'editor state read',
  );
}

/** Returns null on verified success, else the failure description. */
async function deleteSeededNote(ws, seededNoteId, executeJson) {
  try {
    await executeJson(
      ws,
      `(async () => {
        const hook = window.__notesShellTest;
        if (!hook || typeof hook.deleteSeededNote !== 'function') {
          throw new Error('window.__notesShellTest.deleteSeededNote is unavailable');
        }
        window.location.hash = '#/';
        await hook.deleteSeededNote(${JSON.stringify(seededNoteId)});
        return JSON.stringify({ deleted: true });
      })()`,
      'seeded note cleanup',
    );
    return null;
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
}

/** Returns null on verified success, else the failure description. */
async function restoreEditorContent(ws, content, executeJson) {
  try {
    const result = await executeJson(
      ws,
      `(async () => {
        const hook = window.__notesShellTest;
        if (!hook || typeof hook.replaceEditorContent !== 'function') {
          throw new Error('window.__notesShellTest.replaceEditorContent is unavailable');
        }
        window.__typingProbeGeneration = (window.__typingProbeGeneration ?? 0) + 1;
        hook.replaceEditorContent(${JSON.stringify(content)});
        await hook.flushSave();
        return JSON.stringify({ restored: hook.getState().editorContent === ${JSON.stringify(content)} });
      })()`,
      'editor content restore',
    );
    return result.restored ? null : 'restored editor content does not match the snapshot';
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
}

function printSummary(result) {
  console.log(
    `Typing latency: median ${formatMilliseconds(result.latency.medianMs)}, ` +
      `p95 ${formatMilliseconds(result.latency.p95Ms)}, ` +
      `max ${formatMilliseconds(result.latency.maxMs)}`,
  );
}
