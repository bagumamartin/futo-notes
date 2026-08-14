// In-page capability for the corpus TYPING harness (tests/corpus/typing/).
//
// DEV-only, installed alongside `window.__driver` from MarkdownEditor.svelte.
// It exists because the harness's hot loop must not cross the CDP boundary:
// typing a 4,000-character note one transaction at a time and comparing
// decoration sets every 32 keystrokes is ~1.2 M round trips per run if driven
// from Node, and about 4,000 if driven from here.
//
// THE ORACLE
// ----------
// After N keystrokes the live view's decoration set must equal the decoration
// set of a FRESH view over the identical text and selection. Any difference is
// stale incremental state — a decoration that should have been invalidated and
// was not, or one that should have been produced and was not.
//
// The fresh side is a second, mounted-but-offscreen `EditorView` built from the
// SAME extension array the live editor was built from (handed in by
// MarkdownEditor.svelte, so there is no second definition of "the editor").
// A scratch view rather than `setDoc`-ing the live view, because setDoc would
// reset exactly the accumulated incremental state we are trying to test — after
// one comparison the live view would no longer be the view that typed the doc.
//
// FOCUS
// -----
// Reveal decorations depend on `view.hasFocus`, and the scratch view can never
// hold DOM focus without stealing it from the live one. So `EditorView`'s
// `hasFocus` getter is patched to report `true` for any view mounted inside the
// scratch host, and the harness asserts the LIVE view really is focused before
// each comparison. CM6 never focuses or writes a DOM selection off the back of
// `hasFocus` (it gates those on `root.activeElement`), so the patch changes what
// the decoration builders see and nothing else.

import { EditorSelection, EditorState, type Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';

import type { DecoratedRange } from './protocol';
import { extractDecorations } from './futoNotes';
import {
  compareDecorations,
  withinViewport,
  type DecorationComparison,
} from '../../tests/corpus/typing/decorationDiff';

export interface CorpusComparison extends DecorationComparison {
  /** Doc range both views had rendered — the only range a comparison can speak for. */
  viewport: { from: number; to: number };
  liveViewport: { from: number; to: number };
  freshViewport: { from: number; to: number };
  docLength: number;
  /** False means the live editor lost focus; the comparison is void, not a failure. */
  liveFocused: boolean;
  /** Populated only when `equal` is false — full detail for the report. */
  live?: DecoratedRange[];
  fresh?: DecoratedRange[];
}

export interface CorpusDriver {
  /** Empty the document and put the cursor at 0. */
  reset(): Promise<void>;
  /** Type `text` one character per transaction, as `input.type` user events. */
  type(text: string): Promise<void>;
  /** Number of characters typed since the last `reset()`. */
  typed(): number;
  doc(): string;
  /**
   * Move the caret without changing the document — the transaction shape an
   * arrow key produces. Reveal decorations are recomputed off selection
   * changes, so this is how the harness reaches the invalidation paths that
   * forward-only typing never touches.
   */
  select(position: string): Promise<void>;
  /** Replace the state with a freshly created one (the `openNote` shape). */
  openFresh(json: string): Promise<void>;
  /**
   * @param optionsJson optional `{"selectionOverride": n}` — build the fresh
   * view with the cursor at `n` instead of the live cursor. Only the harness's
   * boot-time self-test uses it: a deliberately different selection MUST make
   * the comparison unequal, which is the standing proof that a green corpus run
   * means "no divergence" rather than "the oracle is blind" (M11).
   */
  compare(optionsJson?: string): Promise<CorpusComparison>;
}

const SCRATCH_HOST_ID = '__futo_corpus_scratch_host';

let scratchHost: HTMLElement | null = null;
let hasFocusPatched = false;

/**
 * Make `hasFocus` true for views mounted inside the scratch host. The patch
 * lands on the prototype because the decoration builders read `hasFocus` inside
 * the `EditorView` constructor (CM6 appends `view.dom` to the parent BEFORE it
 * instantiates view plugins, so the containment test is already valid there).
 */
function patchScratchFocus(): void {
  if (hasFocusPatched) return;
  const original = Object.getOwnPropertyDescriptor(EditorView.prototype, 'hasFocus');
  if (!original?.get) return;
  const originalGet = original.get;
  Object.defineProperty(EditorView.prototype, 'hasFocus', {
    configurable: true,
    get(this: EditorView) {
      if (scratchHost && this.dom && scratchHost.contains(this.dom)) return true;
      return originalGet.call(this);
    },
  });
  hasFocusPatched = true;
}

function ensureScratchHost(live: EditorView): HTMLElement {
  if (scratchHost?.isConnected) return scratchHost;
  const host = document.createElement('div');
  host.id = SCRATCH_HOST_ID;
  // Offscreen but laid out: `display:none`/`visibility:hidden` would make every
  // measurement zero and change which lines CM6 believes are in the viewport.
  host.style.cssText = [
    'position:absolute',
    'top:0',
    'left:-100000px',
    'overflow:auto',
    'contain:size layout',
  ].join(';');
  document.body.appendChild(host);
  scratchHost = host;
  sizeScratchHost(live);
  patchScratchFocus();
  return host;
}

function sizeScratchHost(live: EditorView): void {
  if (!scratchHost) return;
  // Same width so line wrapping matches, same height so the viewport heuristic
  // sees the same amount of space. Mismatches here show up as viewport drift,
  // which the comparison filters out — but a filtered comparison covers less.
  const width = live.scrollDOM.clientWidth || live.dom.clientWidth || 800;
  const height = live.scrollDOM.clientHeight || live.dom.clientHeight || 800;
  scratchHost.style.width = `${width}px`;
  scratchHost.style.height = `${height}px`;
}

function viewportOf(view: EditorView): { from: number; to: number } {
  return { from: view.viewport.from, to: view.viewport.to };
}

export function installCorpusDriver(view: EditorView, extensions: Extension): void {
  let typed = 0;

  const driver: CorpusDriver = {
    async reset() {
      // A select-all-and-delete, which is a real user action — deliberately NOT
      // a `setState`, so the view keeps the incremental state it accumulated on
      // the previous document. That widens what the oracle can catch, at the
      // cost of making a finding depend on its lane's history: re-run a single
      // document in isolation with `--doc <content_hash prefix>` to tell the
      // two apart.
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: '' },
        selection: EditorSelection.cursor(0),
      });
      view.focus();
      typed = 0;
    },

    async type(text) {
      for (const ch of text) {
        const main = view.state.selection.main;
        view.dispatch({
          changes: { from: main.from, to: main.to, insert: ch },
          selection: EditorSelection.cursor(main.from + ch.length),
          userEvent: 'input.type',
          scrollIntoView: false,
        });
        typed += 1;
      }
    },

    typed: () => typed,
    doc: () => view.state.doc.toString(),

    /**
     * Replace the whole editor state with a FRESHLY CREATED one, the way
     * `openNote` does — `EditorState.create`, not a transaction. State fields
     * that seed themselves in `create()` start over here, which is the
     * difference a repro recording needs to show.
     *
     * @param json `{"doc": "...", "at": <caret offset>}`
     */
    async openFresh(json) {
      const { doc, at } = JSON.parse(json ?? '{}') as { doc: string; at: number };
      const state = EditorState.create({
        doc,
        extensions,
        selection: EditorSelection.cursor(Math.max(0, Math.min(at, doc.length))),
      });
      view.setState(state);
    },

    async select(position) {
      const pos = Math.max(0, Math.min(Number(position) || 0, view.state.doc.length));
      view.dispatch({
        selection: EditorSelection.cursor(pos),
        userEvent: 'select',
        scrollIntoView: false,
      });
    },

    async compare(optionsJson?: string) {
      const overrides = optionsJson
        ? (JSON.parse(optionsJson) as { selectionOverride?: number })
        : {};
      const liveFocused = view.hasFocus;
      const doc = view.state.doc.toString();
      const main = view.state.selection.main;
      const anchor = overrides.selectionOverride ?? main.anchor;
      const head = overrides.selectionOverride ?? main.head;

      const host = ensureScratchHost(view);
      sizeScratchHost(view);

      const fresh = new EditorView({
        state: EditorState.create({
          doc,
          extensions,
          selection: EditorSelection.single(anchor, head),
        }),
        parent: host,
      });
      try {
        // Settle the fresh view synchronously: without a measure pass its
        // viewport is an estimate from unmeasured line heights, and the live
        // view (which has been measured by the browser between checkpoints)
        // would be compared against a different rendered range.
        (fresh as unknown as { measure(flush?: boolean): void }).measure(false);

        const liveViewport = viewportOf(view);
        const freshViewport = viewportOf(fresh);
        const from = Math.max(liveViewport.from, freshViewport.from);
        const to = Math.min(liveViewport.to, freshViewport.to);

        const liveDecorations = withinViewport(extractDecorations(view), from, to);
        const freshDecorations = withinViewport(extractDecorations(fresh), from, to);
        const comparison = compareDecorations(liveDecorations, freshDecorations);

        return {
          ...comparison,
          viewport: { from, to },
          liveViewport,
          freshViewport,
          docLength: doc.length,
          liveFocused,
          ...(comparison.equal ? {} : { live: liveDecorations, fresh: freshDecorations }),
        };
      } finally {
        fresh.destroy();
      }
    },
  };

  (window as unknown as { __corpusDriver?: CorpusDriver }).__corpusDriver = driver;
}
