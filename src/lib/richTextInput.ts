import { syntaxTree } from '@codemirror/language';
import { EditorSelection, Prec, StateEffect, StateField } from '@codemirror/state';
import { EditorView, keymap } from '@codemirror/view';
import { alwaysHideMarkdownSyntax, liveMarkdownRefresh } from './liveMarkdownTransform';
import { richClipboardHtmlToMarkdown } from './richTextClipboard';

interface InlineSyntaxBoundary {
  kind: 'strong' | 'emphasis' | 'strike' | 'code' | 'link';
  from: number;
  to: number;
  contentFrom: number;
  contentTo: number;
  open: string;
  close: string;
  href?: string;
}

type PendingInlineMark = 'strong' | 'emphasis' | 'strike';

const INLINE_MARKERS: Record<PendingInlineMark, string> = {
  strong: '**',
  emphasis: '*',
  strike: '~~',
};

const togglePendingInlineMark = StateEffect.define<PendingInlineMark>();
const clearPendingInlineMarks = StateEffect.define<null>();

const pendingInlineMarks = StateField.define<ReadonlySet<PendingInlineMark>>({
  create: () => new Set(),
  update(value, transaction) {
    let next = value;
    if (transaction.docChanged || transaction.selection) next = new Set();
    for (const effect of transaction.effects) {
      if (effect.is(clearPendingInlineMarks)) {
        next = new Set();
      } else if (effect.is(togglePendingInlineMark)) {
        const toggled = new Set(next);
        if (toggled.has(effect.value)) toggled.delete(effect.value);
        else toggled.add(effect.value);
        next = toggled;
      }
    }
    return next;
  },
});

export interface RichTextEditPlan {
  from: number;
  to: number;
  insert: string;
  anchor: number;
}

function syntaxBoundary(
  view: EditorView,
  node: { name: string; from: number; to: number },
): InlineSyntaxBoundary | null {
  const source = view.state.doc.sliceString(node.from, node.to);
  let markerLength = 0;
  if (node.name === 'StrongEmphasis' || node.name === 'Strikethrough') markerLength = 2;
  else if (node.name === 'Emphasis') markerLength = 1;
  else if (node.name === 'InlineCode') markerLength = source.match(/^`+/)?.[0].length ?? 1;
  if (markerLength > 0) {
    if (source.length < markerLength * 2) return null;
    return {
      kind: node.name === 'StrongEmphasis'
        ? 'strong'
        : node.name === 'Emphasis'
          ? 'emphasis'
          : node.name === 'Strikethrough'
            ? 'strike'
            : 'code',
      from: node.from,
      to: node.to,
      contentFrom: node.from + markerLength,
      contentTo: node.to - markerLength,
      open: source.slice(0, markerLength),
      close: source.slice(-markerLength),
    };
  }

  if (node.name === 'Link') {
    const labelEnd = source.lastIndexOf('](');
    if (!source.startsWith('[') || labelEnd < 1) return null;
    return {
      kind: 'link',
      from: node.from,
      to: node.to,
      contentFrom: node.from + 1,
      contentTo: node.from + labelEnd,
      open: '[',
      close: source.slice(labelEnd),
      href: source.slice(labelEnd + 2, -1),
    };
  }

  return null;
}

function inlineSyntaxBoundaries(view: EditorView): InlineSyntaxBoundary[] {
  const boundaries: InlineSyntaxBoundary[] = [];
  syntaxTree(view.state).iterate({
    enter(node) {
      const boundary = syntaxBoundary(view, node);
      if (boundary) boundaries.push(boundary);
    },
  });
  return boundaries;
}

function pendingInlineMarkInsertionPlan(
  view: EditorView,
  data: string,
): RichTextEditPlan | null {
  const pending = view.state.field(pendingInlineMarks, false);
  if (!pending || pending.size === 0 || !view.state.selection.main.empty) return null;

  const position = view.state.selection.main.from;
  const boundaries = inlineSyntaxBoundaries(view);
  const active = [...pending]
    .map((kind) => ({
      kind,
      boundary: boundaries
        .filter((candidate) => (
          candidate.kind === kind &&
          position >= candidate.contentFrom &&
          position <= candidate.contentTo
        ))
        .sort((left, right) => (left.to - left.from) - (right.to - right.from))[0],
    }))
    .filter((entry): entry is { kind: PendingInlineMark; boundary: InlineSyntaxBoundary } => Boolean(entry.boundary))
    .sort((left, right) => (
      (left.boundary.to - left.boundary.from) - (right.boundary.to - right.boundary.from)
    ));
  const activeKinds = new Set(active.map(({ kind }) => kind));
  const inactive = [...pending].filter((kind) => !activeKinds.has(kind));

  // Active toggles close their surrounding mark for this new run. Inactive
  // toggles wrap the run. The original active marks reopen afterward so text
  // already on the right keeps its formatting.
  const before = [
    ...active.map(({ boundary }) => boundary.close),
    ...inactive.map((kind) => INLINE_MARKERS[kind]),
  ].join('');
  const after = [
    ...[...inactive].reverse().map((kind) => INLINE_MARKERS[kind]),
    ...[...active].reverse().map(({ boundary }) => boundary.open),
  ].join('');

  return {
    from: position,
    to: position,
    insert: `${before}${data}${after}`,
    anchor: position + before.length + data.length,
  };
}

function toggleStoredInlineMark(view: EditorView, kind: PendingInlineMark): boolean {
  if (
    !view.state.facet(alwaysHideMarkdownSyntax) ||
    !view.state.selection.main.empty
  ) {
    return false;
  }
  view.dispatch({ effects: togglePendingInlineMark.of(kind) });
  return true;
}

/**
 * Return closing delimiters that a visible replacement crosses after starting
 * inside formatted content. The source selection necessarily contains those
 * hidden bytes; a rich-text replacement must retain them after the insertion.
 */
export function closingSyntaxForSelection(view: EditorView, from: number, to: number): string {
  const closers: string[] = [];
  for (let node = syntaxTree(view.state).resolveInner(from, 1); node; node = node.parent) {
    const boundary = syntaxBoundary(view, node);
    if (
      boundary &&
      from > boundary.contentFrom &&
      from <= boundary.contentTo &&
      to > node.to
    ) {
      closers.push(boundary.close);
    }
    if (!node.parent) break;
  }
  return closers.join('');
}

/** Syntax required to close and reopen all inline constructs at a paragraph split. */
export function inlineSplitSyntaxAt(
  view: EditorView,
  position: number,
): { close: string; open: string } | null {
  const active = inlineSyntaxBoundaries(view)
    .filter((boundary) => position > boundary.contentFrom && position < boundary.contentTo)
    .sort((left, right) => (left.to - left.from) - (right.to - right.from));
  if (active.length === 0) return null;
  return {
    close: active.map((boundary) => boundary.close).join(''),
    open: [...active].reverse().map((boundary) => boundary.open).join(''),
  };
}

const graphemeSegmenter: {
  segment(input: string): Iterable<{ index: number; segment: string }>;
} = new (Intl as any).Segmenter(undefined, { granularity: 'grapheme' });

function previousGraphemeStart(text: string, position: number): number {
  let previous = position;
  for (const segment of graphemeSegmenter.segment(text.slice(0, position))) {
    previous = segment.index;
  }
  return previous;
}

function nextGraphemeEnd(text: string, position: number): number {
  const next = graphemeSegmenter.segment(text.slice(position))[Symbol.iterator]().next();
  return next.done ? position : position + next.value.index + next.value.segment.length;
}

function collapsedDeletionPlan(
  view: EditorView,
  direction: 'backward' | 'forward',
): RichTextEditPlan | null {
  const position = view.state.selection.main.from;
  const boundaries = inlineSyntaxBoundaries(view);
  const text = view.state.doc.toString();
  let visibleBoundary = position;

  if (direction === 'backward') {
    const line = view.state.doc.lineAt(position);
    const heading = line.text.match(/^(\s{0,3}#{1,6}[ \t]+)/);
    if (heading && position === line.from + heading[1].length && line.from === 0) {
      // At the start of the document TipTap cannot join the heading backward,
      // so Backspace is a no-op. Letting CM delete the atomic HeaderMark would
      // silently convert the block to a paragraph.
      return { from: position, to: position, insert: '', anchor: position };
    }
    for (;;) {
      const adjacent = boundaries.filter((boundary) => boundary.contentFrom === visibleBoundary);
      if (adjacent.length === 0) break;
      visibleBoundary = Math.min(...adjacent.map((boundary) => boundary.from));
    }
    if (visibleBoundary === position) return null;
    if (visibleBoundary === 0) return { from: position, to: position, insert: '', anchor: position };
    const from = previousGraphemeStart(text, visibleBoundary);
    return { from, to: visibleBoundary, insert: '', anchor: from };
  }

  for (;;) {
    const adjacent = boundaries.filter((boundary) => boundary.contentTo === visibleBoundary);
    if (adjacent.length === 0) break;
    visibleBoundary = Math.max(...adjacent.map((boundary) => boundary.to));
  }
  if (visibleBoundary === position) return null;
  if (visibleBoundary === text.length) return { from: position, to: position, insert: '', anchor: position };
  const to = nextGraphemeEnd(text, visibleBoundary);
  return { from: visibleBoundary, to, insert: '', anchor: position };
}

/**
 * Translate a browser beforeinput operation from rendered rich text back to a
 * Markdown-safe source edit. Null means CodeMirror's native edit is already
 * equivalent and should proceed unchanged.
 */
export function richTextEditPlan(
  view: EditorView,
  inputType: string,
  data: string,
): RichTextEditPlan | null {
  const selection = view.state.selection.main;
  const deleting =
    inputType === 'deleteContentBackward' ||
    inputType === 'deleteContentForward' ||
    inputType === 'deleteByCut';
  const pastingPlainText = inputType === 'insertFromPaste';
  const pastingHtml = inputType === 'insertFromHTML';
  const pasting = pastingPlainText || pastingHtml;
  const insertedData = pastingPlainText
    ? data.replace(/\r\n?/g, '\n').split('\n').join('\n\n')
    : data;

  if (selection.empty) {
    if (inputType === 'deleteByCut') return null;
    if (pastingHtml || (pastingPlainText && insertedData !== data)) {
      const split = inlineSplitSyntaxAt(view, selection.from);
      const insert = split
        ? insertedData.split('\n\n').join(`${split.close}\n\n${split.open}`)
        : insertedData;
      return {
        from: selection.from,
        to: selection.to,
        insert,
        anchor: selection.from + insert.length,
      };
    }
    if (!deleting) return null;
    return collapsedDeletionPlan(
      view,
      inputType === 'deleteContentBackward' ? 'backward' : 'forward',
    );
  }

  const boundaries = inlineSyntaxBoundaries(view);
  if (deleting || pasting) {
    const fullySelected = boundaries.filter(
      (boundary) => selection.from <= boundary.contentFrom && selection.to >= boundary.contentTo,
    );
    if (fullySelected.length > 0) {
      const from = Math.min(selection.from, ...fullySelected.map((boundary) => boundary.from));
      const to = Math.max(selection.to, ...fullySelected.map((boundary) => boundary.to));
      return { from, to, insert: insertedData, anchor: from + insertedData.length };
    }
  }

  const closers = boundaries
    .filter((boundary) => (
      selection.from > boundary.contentFrom &&
      selection.from < boundary.contentTo &&
      selection.to >= boundary.to
    ))
    .sort((left, right) => (left.to - left.from) - (right.to - right.from));
  const openers = boundaries
    .filter((boundary) => (
      selection.from <= boundary.from &&
      selection.to > boundary.contentFrom &&
      selection.to < boundary.contentTo
    ))
    .sort((left, right) => (right.to - right.from) - (left.to - left.from));

  if (closers.length === 0 && openers.length === 0) {
    if (pastingHtml || (pastingPlainText && insertedData !== data)) {
      return {
        from: selection.from,
        to: selection.to,
        insert: insertedData,
        anchor: selection.from + insertedData.length,
      };
    }
    if (inputType === 'deleteByCut') {
      return {
        from: selection.from,
        to: selection.to,
        insert: '',
        anchor: selection.from,
      };
    }
    return null;
  }
  const closingSyntax = closers.map((boundary) => boundary.close).join('');
  const openingSyntax = openers.map((boundary) => boundary.open).join('');
  return {
    from: selection.from,
    to: selection.to,
    insert: `${insertedData}${closingSyntax}${openingSyntax}`,
    // The inserted text inherits formatting active at the selection start,
    // but not formatting that begins only in the remaining text on the right.
    anchor: selection.from + insertedData.length + closingSyntax.length,
  };
}

export function richTextClipboardPayload(
  view: EditorView,
): { text: string; html: string } | null {
  const selection = view.state.selection.main;
  if (selection.empty) return null;
  const boundaries = inlineSyntaxBoundaries(view);
  const hiddenAt = (position: number): boolean => boundaries.some((boundary) => (
    (position >= boundary.from && position < boundary.contentFrom) ||
    (position >= boundary.contentTo && position < boundary.to)
  ));
  const activeAt = (position: number): InlineSyntaxBoundary[] => boundaries
    .filter((boundary) => position >= boundary.contentFrom && position < boundary.contentTo)
    .sort((left, right) => (left.to - left.from) - (right.to - right.from));
  const sameActive = (left: InlineSyntaxBoundary[], right: InlineSyntaxBoundary[]): boolean => (
    left.length === right.length && left.every((boundary, index) => boundary === right[index])
  );

  const inlineFragment = (from: number, to: number): { text: string; html: string } => {
    const runs: Array<{ text: string; active: InlineSyntaxBoundary[] }> = [];
    let position = from;
    while (position < to) {
      if (hiddenAt(position)) {
        position += 1;
        continue;
      }
      const active = activeAt(position);
      let end = position + 1;
      while (
        end < to &&
        !hiddenAt(end) &&
        sameActive(active, activeAt(end))
      ) {
        end += 1;
      }
      runs.push({ text: view.state.doc.sliceString(position, end), active });
      position = end;
    }

    const container = document.createElement('div');
    for (const run of runs) {
      let content: Node = document.createTextNode(run.text);
      for (const boundary of run.active) {
        let wrapper: HTMLElement;
        if (boundary.kind === 'strong') wrapper = document.createElement('strong');
        else if (boundary.kind === 'emphasis') wrapper = document.createElement('em');
        else if (boundary.kind === 'strike') wrapper = document.createElement('s');
        else if (boundary.kind === 'code') wrapper = document.createElement('code');
        else {
          const link = document.createElement('a');
          if (boundary.href) link.setAttribute('href', boundary.href);
          wrapper = link;
        }
        wrapper.append(content);
        content = wrapper;
      }
      container.append(content);
    }
    return {
      text: runs.map((run) => run.text).join(''),
      html: container.innerHTML,
    };
  };

  type ClipboardBlockKind =
    | 'paragraph' | 'blockquote' | 'bullet-list' | 'ordered-list'
    | 'heading-1' | 'heading-2' | 'heading-3'
    | 'heading-4' | 'heading-5' | 'heading-6';
  const blockLine = (text: string): { kind: ClipboardBlockKind; contentOffset: number } => {
    const heading = text.match(/^\s{0,3}(#{1,6})[ \t]+/);
    if (heading) {
      return {
        kind: `heading-${heading[1].length}` as ClipboardBlockKind,
        contentOffset: heading[0].length,
      };
    }
    const quote = text.match(/^\s{0,3}(?:>\s?)+/);
    if (quote) return { kind: 'blockquote', contentOffset: quote[0].length };
    const ordered = text.match(/^\s*\d+[.)][ \t]+/);
    if (ordered) return { kind: 'ordered-list', contentOffset: ordered[0].length };
    const bullet = text.match(/^\s*[-*+][ \t]+/);
    if (bullet) return { kind: 'bullet-list', contentOffset: bullet[0].length };
    return { kind: 'paragraph', contentOffset: 0 };
  };

  const firstLine = view.state.doc.lineAt(selection.from).number;
  const lastLine = view.state.doc.lineAt(selection.to).number;
  const blocks: Array<{ kind: ClipboardBlockKind; text: string; html: string }> = [];
  for (let lineNumber = firstLine; lineNumber <= lastLine; lineNumber += 1) {
    const line = view.state.doc.line(lineNumber);
    if (!line.text.trim()) continue;
    const block = blockLine(line.text);
    const from = Math.max(selection.from, line.from + block.contentOffset);
    const to = Math.min(selection.to, line.to);
    if (to <= from) continue;
    blocks.push({ kind: block.kind, ...inlineFragment(from, to) });
  }

  if (blocks.length === 0) return { text: '', html: '' };
  if (blocks.length === 1 && blocks[0].kind === 'paragraph') {
    return { text: blocks[0].text, html: blocks[0].html };
  }

  const html = document.createElement('div');
  let openList: HTMLUListElement | HTMLOListElement | null = null;
  let openQuote: HTMLElement | null = null;
  for (const block of blocks) {
    if (block.kind === 'bullet-list' || block.kind === 'ordered-list') {
      const tag = block.kind === 'bullet-list' ? 'UL' : 'OL';
      if (!openList || openList.tagName !== tag) {
        openList = document.createElement(block.kind === 'bullet-list' ? 'ul' : 'ol');
        html.append(openList);
      }
      openQuote = null;
      const item = document.createElement('li');
      item.innerHTML = block.html;
      openList.append(item);
      continue;
    }
    openList = null;
    if (block.kind === 'blockquote') {
      if (!openQuote) {
        openQuote = document.createElement('blockquote');
        html.append(openQuote);
      }
      const paragraph = document.createElement('p');
      paragraph.innerHTML = block.html;
      openQuote.append(paragraph);
      continue;
    }
    openQuote = null;
    const headingLevel = block.kind.match(/^heading-(\d)$/)?.[1];
    const element = document.createElement(
      headingLevel ? `h${headingLevel}` : 'p',
    );
    element.innerHTML = block.html;
    html.append(element);
  }
  return {
    text: blocks.map((block) => block.text).join('\n'),
    html: html.innerHTML,
  };
}

export function richTextCompositionStartPlan(view: EditorView): RichTextEditPlan | null {
  if (view.state.selection.main.empty) return null;
  const plan = richTextEditPlan(view, 'insertCompositionText', '');
  if (!plan) return null;
  // Delete the visible selection and restore any crossed syntax before the
  // browser creates its composition range. The IME then starts at the source
  // position where its text belongs, immediately before preserved syntax.
  return { ...plan, anchor: plan.from };
}

function applyRichTextPlan(view: EditorView, inputType: string, data: string): boolean {
  if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
  const plan = richTextEditPlan(view, inputType, data);
  if (!plan) return false;
  const deleting = inputType.startsWith('delete');
  view.dispatch({
    changes: { from: plan.from, to: plan.to, insert: plan.insert },
    selection: EditorSelection.cursor(plan.anchor),
    scrollIntoView: true,
    userEvent: deleting ? 'delete' : 'input.type',
  });
  return true;
}

function applyPendingInlineMarks(view: EditorView, data: string): boolean {
  const plan = pendingInlineMarkInsertionPlan(view, data);
  if (!plan) return false;
  view.dispatch({
    changes: { from: plan.from, to: plan.to, insert: plan.insert },
    selection: EditorSelection.cursor(plan.anchor),
    effects: clearPendingInlineMarks.of(null),
    scrollIntoView: true,
    userEvent: 'input.type',
  });
  return true;
}

const richTextFormattingKeymap = Prec.highest(keymap.of([
  {
    key: 'Mod-b',
    run: (view) => toggleStoredInlineMark(view, 'strong'),
  },
  {
    key: 'Mod-i',
    run: (view) => toggleStoredInlineMark(view, 'emphasis'),
  },
  {
    key: 'Mod-Shift-s',
    run: (view) => toggleStoredInlineMark(view, 'strike'),
  },
]));

const richTextDeletionKeymap = Prec.highest(keymap.of([
  {
    key: 'Backspace',
    run: (view) => applyRichTextPlan(view, 'deleteContentBackward', ''),
  },
  {
    key: 'Delete',
    run: (view) => applyRichTextPlan(view, 'deleteContentForward', ''),
  },
]));

const richTextBeforeInput = EditorView.domEventHandlers({
  copy(event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax) || !event.clipboardData) return false;
    const payload = richTextClipboardPayload(view);
    if (!payload) return false;
    event.clipboardData.setData('text/plain', payload.text);
    event.clipboardData.setData('text/html', payload.html);
    event.preventDefault();
    return true;
  },
  cut(event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax) || !event.clipboardData) return false;
    const payload = richTextClipboardPayload(view);
    if (!payload) return false;
    event.clipboardData.setData('text/plain', payload.text);
    event.clipboardData.setData('text/html', payload.html);
    event.preventDefault();
    applyRichTextPlan(view, 'deleteByCut', '');
    return true;
  },
  compositionstart(_event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
    const plan = richTextCompositionStartPlan(view);
    if (!plan) return false;
    view.dispatch({
      changes: { from: plan.from, to: plan.to, insert: plan.insert },
      selection: EditorSelection.cursor(plan.anchor),
      scrollIntoView: true,
      userEvent: 'input.type.compose',
    });
    // Do not consume the DOM event—the browser must continue establishing its
    // native composition at the collapsed, source-safe selection.
    return false;
  },
  compositionend(_event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
    // CodeMirror clears its composition flag after DOM compositionend
    // handlers return. Refresh on the next frame so delimiters introduced by
    // compositionstart receive real replacement decorations rather than only
    // inheriting mapped ranges from the pre-composition document.
    requestAnimationFrame(() => {
      if (view.dom.isConnected) view.dispatch({ effects: liveMarkdownRefresh.of(null) });
    });
    return false;
  },
  paste(event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax)) return false;
    const clipboard = event.clipboardData;
    if (!clipboard) return false;
    const html = clipboard.getData('text/html');
    if (html && !/<img\b/i.test(html)) {
      const markdown = richClipboardHtmlToMarkdown(html);
      if (markdown) {
        const handled = applyRichTextPlan(view, 'insertFromHTML', markdown);
        if (handled) event.preventDefault();
        return handled;
      }
    }
    const text = clipboard.getData('text/plain');
    if (text === undefined) return false;
    const handled = applyRichTextPlan(view, 'insertFromPaste', text);
    if (handled) event.preventDefault();
    return handled;
  },
  beforeinput(event, view) {
    if (!view.state.facet(alwaysHideMarkdownSyntax) || event.isComposing) return false;

    const supportedInsertion =
      (event.inputType === 'insertText' || event.inputType === 'insertFromPaste') &&
      event.data !== null;
    const supportedDeletion =
      event.inputType === 'deleteContentBackward' ||
      event.inputType === 'deleteContentForward';
    if (!supportedInsertion && !supportedDeletion) return false;

    const data = supportedInsertion ? event.data! : '';
    const handled = (
      event.inputType === 'insertText' && applyPendingInlineMarks(view, data)
    ) || applyRichTextPlan(view, event.inputType, data);
    if (handled) event.preventDefault();
    return handled;
  },
});

export const richTextInput = [
  pendingInlineMarks,
  richTextFormattingKeymap,
  richTextDeletionKeymap,
  richTextBeforeInput,
];
