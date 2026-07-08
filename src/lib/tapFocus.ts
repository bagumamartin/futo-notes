import type { Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';

interface TapPoint {
  clientX: number;
  clientY: number;
  target: EventTarget | null;
}

export interface TapFocusOptions {
  enabled: boolean;
  resolveTapPosition: (point: TapPoint, view: EditorView) => number | null;
}

function pointFromTouchList(touches: TouchList): TapPoint | null {
  const touch = touches[0];
  return touch ? { clientX: touch.clientX, clientY: touch.clientY, target: touch.target } : null;
}

function distance(a: TapPoint, b: TapPoint): number {
  return Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
}

function focusWithoutScroll(view: EditorView): void {
  try {
    view.contentDOM.focus({ preventScroll: true });
  } catch {
    view.contentDOM.focus();
  }
  if (!view.hasFocus) {
    view.contentDOM.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
  }
}

/**
 * Places the caret at the tapped position when the editor is UNFOCUSED.
 * On refocus of a contenteditable, both WebKit and Blink restore the
 * selection saved at blur instead of honoring the tap — the caret snaps
 * back to wherever it was when the keyboard was dismissed. Resolve the tap
 * on `touchend` (a real tap only), focus with `preventScroll`, then set the
 * CM selection AFTER focus so the browser's restore cannot override it.
 * iOS/WebKit ONLY: Android WebView does not raise the IME for a JS focus
 * when the native tap was preventDefault-ed — there, the native tap path
 * must run (focus + IME) and the click-time caret correction handles the
 * restored selection instead. Taps while already focused fall through to
 * the normal path. See docs/learnings/ios-keyboard-editor-jump.md.
 */
export function tapFocus(options: TapFocusOptions): Extension[] {
  if (!options.enabled) return [];

  let start: TapPoint | null = null;
  let moved = false;

  return [
    EditorView.domEventHandlers({
      touchstart: (event) => {
        start = event.touches.length === 1 ? pointFromTouchList(event.touches) : null;
        moved = false;
        return false;
      },
      touchmove: (event) => {
        if (!start) return false;
        const current = pointFromTouchList(event.touches);
        if (current && distance(start, current) > 8) moved = true;
        return false;
      },
      touchend: (event, view) => {
        const end = pointFromTouchList(event.changedTouches);
        const isTap = start && end && !moved && distance(start, end) <= 8;
        start = null;
        moved = false;
        if (!isTap || view.hasFocus) return false;

        const pos = options.resolveTapPosition(end, view);
        if (pos === null) return false;

        event.preventDefault();
        focusWithoutScroll(view);
        // Focus can cause the browser (WebKit and Blink alike) to install its
        // own contenteditable selection — typically the one saved at blur.
        // Set the CM selection after focus so it cannot be overridden.
        view.dispatch({ selection: { anchor: pos }, scrollIntoView: false });
        return true;
      },
    }),
  ];
}
