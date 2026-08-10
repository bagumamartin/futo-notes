// Keystroke-latency measurement, shared by the two typing legs.
//
// Typing goes through `document.execCommand('insertText')` rather than a
// CodeMirror dispatch: it is the same contenteditable input path a real
// keystroke takes, so CM6's DOM observer, live-preview decoration rebuild, and
// save scheduling are all included in the measured latency.

import { runBoundedScript } from '../perfCourseProbe.mjs';

// Fixed phrase so both typing legs insert identical text, run to run.
const TYPED_PHRASE = 'the quick brown fox ';

// This build is a production `vite build` with test hooks, so `__cmGetView`
// (DEV-only) is normally absent. CodeMirror hangs its view tree off the
// `.cm-content` node, which gives a handle in any build — that is what
// EditorView.findFromDOM reads. The property was `cmView`/`rootView` up to
// @codemirror/view 6.42 and is `cmTile`/`root` from 6.43, so both are tried;
// the DOM-selection path is the last resort and is reported so a run can never
// quietly measure a cursor that landed somewhere unintended.
const FIND_EDITOR_VIEW = `(() => {
  const direct = typeof window.__cmGetView === 'function' ? window.__cmGetView() : null;
  if (direct) return { view: direct, strategy: 'cmGetView' };
  const content = document.querySelector('.cm-content');
  const tile = content && (content.cmTile || content.cmView);
  const root = tile && (tile.root || tile.rootView);
  if (root && root.view) return { view: root.view, strategy: 'contentTileRoot' };
  return { view: null, strategy: 'domSelection' };
})()`;

const AWAIT_TWO_FRAMES = `new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))`;

/**
 * Put the caret at the very end of the open note and report how that was
 * achieved plus the document length, which the typing run uses to prove text
 * was actually inserted.
 */
export function placeCursorAtDocumentEnd(client) {
  return runBoundedScript(
    client,
    `(async () => {
      const content = document.querySelector('.cm-content');
      if (!content) throw new Error('no .cm-content — the editor is not mounted');
      const found = ${FIND_EDITOR_VIEW};
      if (found.view) {
        found.view.focus();
        found.view.dispatch({
          selection: { anchor: found.view.state.doc.length },
          scrollIntoView: true,
        });
        await ${AWAIT_TWO_FRAMES};
        return { strategy: found.strategy, docLength: found.view.state.doc.length };
      }
      // Without an EditorView handle, only the rendered viewport can be
      // addressed: scroll the tail into view first so collapsing the DOM
      // selection to the last rendered line lands at the document end.
      const scroller = document.querySelector('.cm-scroller');
      if (!scroller) throw new Error('no .cm-scroller — the editor is not mounted');
      scroller.scrollTop = scroller.scrollHeight;
      await ${AWAIT_TWO_FRAMES};
      content.focus();
      const range = document.createRange();
      range.selectNodeContents(content);
      range.collapse(false);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      await ${AWAIT_TWO_FRAMES};
      return { strategy: 'domSelection', docLength: null };
    })()`,
    'placeCursorAtDocumentEnd',
  );
}

// Per-keystroke budget for the whole run. Deliberately far above any sane
// keystroke latency: a slow editor is the finding this leg exists to record,
// so the run must survive long enough to report the number instead of dying on
// its own budget. Only a genuinely wedged editor should hit this.
const TYPING_BUDGET_MS_PER_KEYSTROKE = 6_000;
const MINIMUM_TYPING_BUDGET_MS = 120_000;

/**
 * Insert `characterCount` characters one at a time, timing each from the
 * insert call to the second animation frame after it, and report the deltas
 * along with how much the document actually grew.
 */
export function measureTypingLatency(client, characterCount, label) {
  const timeoutMs = Math.max(
    MINIMUM_TYPING_BUDGET_MS,
    characterCount * TYPING_BUDGET_MS_PER_KEYSTROKE,
  );
  return runBoundedScript(
    client,
    `(async () => {
      const content = document.querySelector('.cm-content');
      if (!content) throw new Error('no .cm-content — the editor is not mounted');
      const found = ${FIND_EDITOR_VIEW};
      const lengthBefore = found.view ? found.view.state.doc.length : null;
      const renderedLengthBefore = content.textContent.length;
      content.focus();
      const phrase = ${JSON.stringify(TYPED_PHRASE)};
      const deltasMs = [];
      for (let i = 0; i < ${characterCount}; i += 1) {
        const startedAt = performance.now();
        document.execCommand('insertText', false, phrase[i % phrase.length]);
        await ${AWAIT_TWO_FRAMES};
        deltasMs.push(performance.now() - startedAt);
      }
      const lengthAfter = found.view ? found.view.state.doc.length : null;
      return {
        strategy: found.strategy,
        deltasMs,
        lengthBefore,
        lengthAfter,
        insertedChars: lengthBefore === null ? null : lengthAfter - lengthBefore,
        renderedLengthBefore,
        renderedLengthAfter: content.textContent.length,
      };
    })()`,
    label,
    { timeoutMs },
  );
}

/**
 * Fail loudly when the run produced no samples, or when a measurable document
 * did not grow: a `deltasMs` array full of bare frame times with nothing typed
 * would otherwise read as a very fast, entirely fictional result.
 */
export function assertTypingRunIsReal(run, characterCount, legName) {
  if (!run || !Array.isArray(run.deltasMs) || run.deltasMs.length === 0) {
    throw new Error(`${legName}: the typing run returned no keystroke samples`);
  }
  if (run.insertedChars !== null) {
    if (run.insertedChars !== characterCount) {
      throw new Error(
        `${legName}: ${characterCount} keystrokes changed the document by ${run.insertedChars} characters — ` +
          'execCommand insertText did not reach CodeMirror',
      );
    }
    return;
  }
  // Without an EditorView handle there is no document length to check, so fall
  // back to the rendered viewport: it must have grown by something, or nothing
  // was typed and every delta is just a bare frame time.
  if (run.renderedLengthAfter <= run.renderedLengthBefore) {
    throw new Error(
      `${legName}: ${characterCount} keystrokes left the rendered editor text unchanged ` +
        `(${run.renderedLengthBefore} characters) — execCommand insertText did not reach CodeMirror`,
    );
  }
}
