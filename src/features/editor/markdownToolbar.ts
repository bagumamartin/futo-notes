import { EditorView } from '@codemirror/view';
import type { EditorState } from '@codemirror/state';
import { indentLess, indentMore } from '@codemirror/commands';
import { syntaxTree } from '@codemirror/language';
import { getFS } from '$lib/platform';
import { registerLocalImageUrl } from './liveMarkdownTransform';
import { toggleLink } from './editorUX/linkCommand';

interface MarkdownSyntax {
  prefix: string;
  suffix: string;
  nodeName: string;
}

interface WrappedSyntaxRange {
  outerFrom: number;
  outerTo: number;
  innerFrom: number;
  innerTo: number;
}

const BOLD: MarkdownSyntax = { prefix: '**', suffix: '**', nodeName: 'StrongEmphasis' };
const ITALIC: MarkdownSyntax = { prefix: '*', suffix: '*', nodeName: 'Emphasis' };
const STRIKETHROUGH: MarkdownSyntax = { prefix: '~~', suffix: '~~', nodeName: 'Strikethrough' };

function splitSelectionWhitespace(text: string): { leading: number; trailing: number } {
  const leading = text.match(/^\s*/)?.[0].length ?? 0;
  const trailing = text.match(/\s*$/)?.[0].length ?? 0;
  return { leading, trailing };
}

function findOpeningMarkerOnLine(
  view: EditorView,
  cursorPos: number,
  prefix: string,
): number | null {
  const line = view.state.doc.lineAt(cursorPos);
  const lineTextBeforeCursor = view.state.sliceDoc(line.from, cursorPos);
  const idx = lineTextBeforeCursor.lastIndexOf(prefix);
  if (idx === -1) return null;
  return line.from + idx;
}

function findWrappedSyntaxRange(
  view: EditorView,
  from: number,
  to: number,
  { prefix, suffix, nodeName }: MarkdownSyntax,
): WrappedSyntaxRange | null {
  const tree = syntaxTree(view.state);
  let found: WrappedSyntaxRange | null = null;

  tree.iterate({
    from: Math.max(0, from - prefix.length),
    to: Math.min(view.state.doc.length, to + suffix.length),
    enter: (node) => {
      if (found || node.name !== nodeName) return;

      const outerFrom = node.from;
      const outerTo = node.to;
      const innerFrom = outerFrom + prefix.length;
      const innerTo = outerTo - suffix.length;
      if (innerFrom >= innerTo) return;

      const selectionMatches =
        (from === innerFrom && to === innerTo) ||
        (from === outerFrom && to === outerTo) ||
        (from === outerFrom && to === innerTo) ||
        (from === innerFrom && to === outerTo);

      if (selectionMatches) {
        found = { outerFrom, outerTo, innerFrom, innerTo };
      }
    },
  });

  return found;
}

function isStandaloneMarker(state: EditorState, from: number, to: number, marker: string): boolean {
  if (state.sliceDoc(from, to) !== marker) return false;

  if (marker.length === 1) {
    const before = from > 0 ? state.sliceDoc(from - 1, from) : '';
    const after = to < state.doc.length ? state.sliceDoc(to, to + 1) : '';
    if (before === marker || after === marker) return false;
  }

  return true;
}

function findMarkerWrappedSelectionFallback(
  view: EditorView,
  from: number,
  to: number,
  { prefix, suffix }: MarkdownSyntax,
): WrappedSyntaxRange | null {
  const { state } = view;

  if (
    isStandaloneMarker(state, from, from + prefix.length, prefix) &&
    isStandaloneMarker(state, to - suffix.length, to, suffix) &&
    from + prefix.length < to - suffix.length
  ) {
    return {
      outerFrom: from,
      outerTo: to,
      innerFrom: from + prefix.length,
      innerTo: to - suffix.length,
    };
  }

  const prefixStart = from - prefix.length;
  const suffixEnd = to + suffix.length;
  if (
    prefixStart >= 0 &&
    suffixEnd <= state.doc.length &&
    isStandaloneMarker(state, prefixStart, from, prefix) &&
    isStandaloneMarker(state, to, suffixEnd, suffix)
  ) {
    return {
      outerFrom: prefixStart,
      outerTo: suffixEnd,
      innerFrom: from,
      innerTo: to,
    };
  }

  return null;
}

function unwrapSyntaxRange(view: EditorView, range: WrappedSyntaxRange): void {
  const { state } = view;
  const { anchor, head } = state.selection.main;
  const openLen = range.innerFrom - range.outerFrom;
  const closeLen = range.outerTo - range.innerTo;

  const mapPos = (pos: number): number => {
    if (pos <= range.outerFrom) return pos;
    if (pos <= range.innerFrom) return range.outerFrom;
    if (pos <= range.innerTo) return pos - openLen;
    if (pos <= range.outerTo) return range.innerTo - openLen;
    return pos - openLen - closeLen;
  };

  view.dispatch({
    changes: [
      { from: range.outerFrom, to: range.innerFrom, insert: '' },
      { from: range.innerTo, to: range.outerTo, insert: '' },
    ],
    selection: { anchor: mapPos(anchor), head: mapPos(head) },
  });
}

function toggleSyntax(view: EditorView, syntax: MarkdownSyntax): void {
  const { prefix, suffix } = syntax;
  const { state } = view;
  const { from, to } = state.selection.main;

  if (from === to) {
    const afterText = state.sliceDoc(from, from + suffix.length);

    if (afterText === suffix) {
      const beforeText = state.sliceDoc(Math.max(0, from - prefix.length), from);

      if (beforeText === prefix) {
        view.dispatch({
          changes: { from: from - prefix.length, to: from + suffix.length, insert: '' },
          selection: { anchor: from - prefix.length },
        });
      } else {
        const openPos = findOpeningMarkerOnLine(view, from, prefix);
        if (openPos !== null) {
          const contentStart = openPos + prefix.length;
          const innerText = state.sliceDoc(contentStart, from);
          const trailingWs = innerText.match(/\s+$/)?.[0] ?? '';
          if (trailingWs.length > 0) {
            const trimmedInner = innerText.slice(0, innerText.length - trailingWs.length);
            const replacement = `${prefix}${trimmedInner}${suffix}${trailingWs}`;
            view.dispatch({
              changes: {
                from: openPos,
                to: from + suffix.length,
                insert: replacement,
              },
              selection: {
                anchor:
                  openPos + prefix.length + trimmedInner.length + suffix.length + trailingWs.length,
              },
            });
            view.focus();
            return;
          }
        }

        view.dispatch({ selection: { anchor: from + suffix.length } });
      }
      view.focus();
      return;
    }

    view.dispatch({
      changes: { from, insert: prefix + suffix },
      selection: { anchor: from + prefix.length },
    });
    view.focus();
    return;
  }

  const selectedText = state.sliceDoc(from, to);
  const { leading, trailing } = splitSelectionWhitespace(selectedText);
  const coreFrom = from + leading;
  const coreTo = to - trailing;

  if (coreFrom >= coreTo) {
    view.dispatch({
      changes: [
        { from, insert: prefix },
        { from: to, insert: suffix },
      ],
      selection: { anchor: from + prefix.length, head: to + prefix.length },
    });
    view.focus();
    return;
  }

  const wrappedRange =
    findWrappedSyntaxRange(view, coreFrom, coreTo, syntax) ??
    findMarkerWrappedSelectionFallback(view, coreFrom, coreTo, syntax);

  if (wrappedRange) {
    unwrapSyntaxRange(view, wrappedRange);
  } else {
    view.dispatch({
      changes: [
        { from: coreFrom, insert: prefix },
        { from: coreTo, insert: suffix },
      ],
      selection: { anchor: coreFrom + prefix.length, head: coreTo + prefix.length },
    });
  }

  view.focus();
}

export function toggleBold(view: EditorView): void {
  toggleSyntax(view, BOLD);
}

export function toggleItalic(view: EditorView): void {
  toggleSyntax(view, ITALIC);
}

export function toggleStrikethrough(view: EditorView): void {
  toggleSyntax(view, STRIKETHROUGH);
}

const BULLET_RE = /^- /;
const ORDERED_RE = /^\d+\. /;
const TASK_RE = /^- \[([ x])\] /;
const HEADING_RE = /^(#{1,3}) /;
const QUOTE_RE = /^> /;

export function isListLine(text: string): boolean {
  const trimmed = text.trimStart();
  return BULLET_RE.test(trimmed) || ORDERED_RE.test(trimmed) || TASK_RE.test(trimmed);
}

function toggleLinePrefix(
  view: EditorView,
  prefix: string,
  isMatch: (lineText: string) => RegExpMatchArray | null,
  allPrefixPatterns: RegExp[] = [],
): void {
  const { state } = view;
  const { from, to } = state.selection.main;

  const startLine = state.doc.lineAt(from);
  const endLine = state.doc.lineAt(to);

  const changes: { from: number; to: number; insert: string }[] = [];
  let selDelta = 0; // cumulative offset for cursor

  for (let lineNum = startLine.number; lineNum <= endLine.number; lineNum++) {
    const line = state.doc.line(lineNum);
    const text = line.text;
    const match = isMatch(text);

    if (match) {
      changes.push({ from: line.from, to: line.from + match[0].length, insert: '' });
      if (lineNum === startLine.number) selDelta = -match[0].length;
    } else {
      let replaced = false;
      for (const pat of allPrefixPatterns) {
        const otherMatch = text.match(pat);
        if (otherMatch) {
          changes.push({ from: line.from, to: line.from + otherMatch[0].length, insert: prefix });
          if (lineNum === startLine.number) selDelta = prefix.length - otherMatch[0].length;
          replaced = true;
          break;
        }
      }
      if (!replaced) {
        changes.push({ from: line.from, to: line.from, insert: prefix });
        if (lineNum === startLine.number) selDelta = prefix.length;
      }
    }
  }

  const newAnchor = Math.max(startLine.from, from + selDelta);
  view.dispatch({ changes, selection: { anchor: newAnchor } });
  view.focus();
}

const ALL_LINE_PREFIXES = [BULLET_RE, ORDERED_RE, TASK_RE, HEADING_RE, QUOTE_RE];

export function toggleBulletList(view: EditorView): void {
  toggleLinePrefix(view, '- ', (t) => t.match(BULLET_RE), ALL_LINE_PREFIXES);
}

export function toggleOrderedList(view: EditorView): void {
  toggleLinePrefix(view, '1. ', (t) => t.match(ORDERED_RE), ALL_LINE_PREFIXES);
}

export function toggleTaskList(view: EditorView): void {
  toggleLinePrefix(view, '- [ ] ', (t) => t.match(TASK_RE), ALL_LINE_PREFIXES);
}

export function cycleHeading(view: EditorView): void {
  const { state } = view;
  const { from } = state.selection.main;
  const line = state.doc.lineAt(from);
  const text = line.text;
  const headingMatch = text.match(HEADING_RE);

  if (headingMatch) {
    const level = headingMatch[1].length;
    if (level < 3) {
      const newPrefix = '#'.repeat(level + 1) + ' ';
      const oldLen = headingMatch[0].length;
      view.dispatch({
        changes: { from: line.from, to: line.from + oldLen, insert: newPrefix },
        selection: { anchor: from + (newPrefix.length - oldLen) },
      });
    } else {
      view.dispatch({
        changes: { from: line.from, to: line.from + headingMatch[0].length, insert: '' },
        selection: { anchor: Math.max(line.from, from - headingMatch[0].length) },
      });
    }
  } else {
    for (const pat of ALL_LINE_PREFIXES) {
      const m = text.match(pat);
      if (m) {
        view.dispatch({
          changes: { from: line.from, to: line.from + m[0].length, insert: '# ' },
          selection: { anchor: Math.max(line.from, from + (2 - m[0].length)) },
        });
        view.focus();
        return;
      }
    }
    view.dispatch({
      changes: { from: line.from, to: line.from, insert: '# ' },
      selection: { anchor: from + 2 },
    });
  }
  view.focus();
}

export function toggleBlockquote(view: EditorView): void {
  toggleLinePrefix(view, '> ', (t) => t.match(QUOTE_RE), ALL_LINE_PREFIXES);
}

export async function insertImageFromFile(view: EditorView): Promise<void> {
  const sourcePath = await getFS().pickImage?.();
  if (!sourcePath) return;

  const fs = getFS();
  const filename = await fs.saveImage(sourcePath);
  const webUrl = await fs.getImageUrl(filename);
  registerLocalImageUrl(filename, webUrl);

  insertImageMarkdown(view, filename);
}

function insertImageMarkdown(view: EditorView, filename: string): void {
  const pos = view.state.selection.main.head;
  const insert = `![](${filename})\n`;
  view.dispatch({
    changes: { from: pos, insert },
    selection: { anchor: pos + insert.length },
  });
  view.focus();
}

export const TOOLBAR_EXEC: Record<string, (view: EditorView) => void> = {
  bold: toggleBold,
  italic: toggleItalic,
  strikethrough: toggleStrikethrough,
  link: (view) => toggleLink(view, () => ''),
  heading: cycleHeading,
  quote: toggleBlockquote,
  'bullet-list': toggleBulletList,
  'ordered-list': toggleOrderedList,
  'task-list': toggleTaskList,
  outdent: (view) => {
    indentLess(view);
  },
  indent: (view) => {
    indentMore(view);
  },
};
