import {
  cursorCharLeft,
  cursorCharRight,
  cursorLineDown,
  cursorLineUp,
  selectCharLeft,
  selectCharRight,
} from '@codemirror/commands';
import { EditorSelection, Prec } from '@codemirror/state';
import { keymap, type EditorView } from '@codemirror/view';
import { alwaysHideMarkdownSyntax } from './liveMarkdownTransform';

interface CursorCoords {
  lineNumber: number;
  top: number;
  left: number;
}

function cursorCoords(view: EditorView): CursorCoords | null {
  const head = view.state.selection.main.head;
  const line = view.state.doc.lineAt(head);
  const coords = view.coordsAtPos(head);
  if (!coords) return null;
  return { lineNumber: line.number, top: coords.top, left: coords.left };
}

function closestPositionOnAdjacentVisualRow(
  view: EditorView,
  lineNumber: number,
  fromTop: number,
  fromLeft: number,
  direction: 'up' | 'down',
): number | null {
  const line = view.state.doc.line(lineNumber);
  const rows = new Map<number, Array<{ pos: number; left: number }>>();
  const rowTops = new Map<number, number>();

  for (let pos = line.from; pos <= line.to; pos += 1) {
    const coords = view.coordsAtPos(pos);
    if (!coords) continue;
    const key = Math.round(coords.top);
    rowTops.set(key, coords.top);
    const row = rows.get(key);
    if (row) row.push({ pos, left: coords.left });
    else rows.set(key, [{ pos, left: coords.left }]);
  }

  let targetKey: number | null = null;
  let targetTop: number | null = null;
  for (const [key, top] of rowTops) {
    const isCandidate = direction === 'up' ? top < fromTop - 0.5 : top > fromTop + 0.5;
    if (!isCandidate) continue;
    if (
      targetTop === null ||
      (direction === 'up' ? top > targetTop : top < targetTop)
    ) {
      targetTop = top;
      targetKey = key;
    }
  }

  if (targetKey === null) return null;
  const candidates = rows.get(targetKey);
  if (!candidates?.length) return null;
  let best = candidates[0];
  let bestDistance = Math.abs(best.left - fromLeft);
  for (const candidate of candidates.slice(1)) {
    const distance = Math.abs(candidate.left - fromLeft);
    if (distance < bestDistance) {
      best = candidate;
      bestDistance = distance;
    }
  }
  return best.pos;
}

function moveAcrossEmptyLine(view: EditorView, direction: 'up' | 'down'): boolean {
  const { state } = view;
  const range = state.selection.main;
  if (!range.empty) return false;

  const line = state.doc.lineAt(range.head);
  if (line.text.length !== 0 || range.head !== line.from) return false;

  if (direction === 'up') {
    if (line.number <= 1) return false;
    const prevLine = state.doc.line(line.number - 1);
    view.dispatch({ selection: EditorSelection.cursor(prevLine.from) });
    return true;
  }

  if (line.number >= state.doc.lines) return false;
  const nextLine = state.doc.line(line.number + 1);
  view.dispatch({ selection: EditorSelection.cursor(nextLine.from) });
  return true;
}

function moveByVisualLine(view: EditorView, direction: 'up' | 'down'): boolean {
  const before = cursorCoords(view);
  const moved = direction === 'up' ? cursorLineUp(view) : cursorLineDown(view);
  if (!moved || !before) return moved;

  const after = cursorCoords(view);
  if (!after || after.lineNumber !== before.lineNumber) return true;
  const madeVerticalProgress =
    direction === 'up' ? after.top < before.top - 0.5 : after.top > before.top + 0.5;
  if (madeVerticalProgress) return true;

  const target = closestPositionOnAdjacentVisualRow(
    view,
    before.lineNumber,
    before.top,
    before.left,
    direction,
  );
  if (target !== null && target !== view.state.selection.main.head) {
    view.dispatch({ selection: EditorSelection.cursor(target) });
  }
  return true;
}

function visibleOffsetAt(view: EditorView, position: number): number | null {
  try {
    const dom = view.domAtPos(position);
    const range = document.createRange();
    range.selectNodeContents(view.contentDOM);
    range.setEnd(dom.node, dom.offset);
    return range.toString().length;
  } catch {
    return null;
  }
}

/**
 * In the always-hidden experiment, Markdown delimiters are atomic source
 * ranges but still create two source positions at one rendered caret
 * location. Tiptap has only the rendered position, so one ArrowLeft/Right
 * always advances one visible character. Keep invoking CM's bidi-aware
 * character motion until the rendered caret actually moves.
 */
function moveByVisibleCharacter(
  view: EditorView,
  direction: 'left' | 'right',
  extend = false,
): boolean {
  if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
  if (!extend && !view.state.selection.main.empty) return false;

  const move = extend
    ? (direction === 'left' ? selectCharLeft : selectCharRight)
    : (direction === 'left' ? cursorCharLeft : cursorCharRight);
  const startedEmpty = view.state.selection.main.empty;
  const beforeOffset = visibleOffsetAt(view, view.state.selection.main.head);
  let previousPosition = view.state.selection.main.head;
  if (!move(view)) return false;

  for (let attempts = 0; attempts < view.state.doc.length; attempts += 1) {
    const position = view.state.selection.main.head;
    if (position === previousPosition) break;
    const afterOffset = visibleOffsetAt(view, position);
    if (beforeOffset === null || afterOffset === null || beforeOffset !== afterOffset) break;

    // A rich-text selection cannot include invisible delimiters. When a
    // Shift+Arrow gesture starts at a formatting edge, rebase its anchor on
    // the far side of the hidden atomic range before selecting the first
    // visible character. Replacing that selection then preserves Markdown.
    if (extend && startedEmpty) {
      view.dispatch({ selection: EditorSelection.cursor(position) });
    }
    previousPosition = position;
    if (!move(view)) break;
  }
  return true;
}

function moveRichTextVertically(
  view: EditorView,
  direction: 'up' | 'down',
  extend = false,
): boolean {
  if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
  const range = view.state.selection.main;
  if (!extend && !range.empty) return false;
  const before = view.coordsAtPos(range.head);
  if (!before) return false;

  const currentLine = view.state.doc.lineAt(range.head);
  const lines = [currentLine];
  let lineNumber = currentLine.number + (direction === 'up' ? -1 : 1);
  while (lineNumber >= 1 && lineNumber <= view.state.doc.lines) {
    const line = view.state.doc.line(lineNumber);
    // Blank Markdown lines encode block spacing, not editable TipTap rows.
    if (line.text.length > 0) {
      lines.push(line);
      break;
    }
    lineNumber += direction === 'up' ? -1 : 1;
  }

  let targetTop: number | null = null;
  let targetBottom: number | null = null;
  for (const line of lines) {
    for (let position = line.from; position <= line.to; position += 1) {
      const coords = view.coordsAtPos(position);
      if (!coords) continue;
      const isCandidate = direction === 'up'
        ? coords.top < before.top - 0.5
        : coords.top > before.top + 0.5;
      if (!isCandidate) continue;
      if (
        targetTop === null ||
        (direction === 'up' ? coords.top > targetTop : coords.top < targetTop)
      ) {
        targetTop = coords.top;
        targetBottom = coords.bottom;
      }
    }
  }
  if (targetTop === null || targetBottom === null) return false;

  const target = view.posAtCoords({
    x: before.left,
    y: targetTop + (targetBottom - targetTop) / 2,
  });
  if (target === null) return false;
  view.dispatch({
    selection: extend
      ? EditorSelection.range(range.anchor, target)
      : EditorSelection.cursor(target),
    scrollIntoView: true,
  });
  return true;
}

export const cursorMotionKeymap = Prec.highest(keymap.of([
  {
    // Chromium follows the macOS convention where Home scrolls rather than
    // moving a contenteditable caret. TipTap therefore leaves the selection
    // untouched; CM's cross-platform default moves it to line start.
    key: 'Home',
    run: (view) => (
      view.state.facet(alwaysHideMarkdownSyntax) &&
      typeof navigator !== 'undefined' &&
      /Mac/.test(navigator.platform)
    ),
  },
  {
    key: 'ArrowLeft',
    run: (view) => moveByVisibleCharacter(view, 'left'),
    shift: (view) => moveByVisibleCharacter(view, 'left', true),
  },
  {
    key: 'ArrowRight',
    run: (view) => moveByVisibleCharacter(view, 'right'),
    shift: (view) => moveByVisibleCharacter(view, 'right', true),
  },
  {
    key: 'ArrowUp',
    run: (view) => moveRichTextVertically(view, 'up') || moveAcrossEmptyLine(view, 'up') || moveByVisualLine(view, 'up'),
    shift: (view) => moveRichTextVertically(view, 'up', true),
  },
  {
    key: 'ArrowDown',
    run: (view) => moveRichTextVertically(view, 'down') || moveAcrossEmptyLine(view, 'down') || moveByVisualLine(view, 'down'),
    shift: (view) => moveRichTextVertically(view, 'down', true),
  },
]));
