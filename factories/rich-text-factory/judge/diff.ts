import type { DriverState, ElementKind } from '../../obsidian-factory/driver/protocol';
import type {
  RichTextInteractionState,
  RichTextGeometryObservation,
  RichTextSemantic,
  RichTextSemanticKind,
  RichTextState,
} from '../protocol';

export type RichTextDivergenceKind =
  | 'plain-text-drift'
  | 'semantic-only-in-futo-notes'
  | 'semantic-only-in-rich-text';

export interface RichTextDivergence {
  kind: RichTextDivergenceKind;
  detail: string;
}

export type RichTextInteractionDivergenceKind =
  | 'interaction-visible-text-drift'
  | 'interaction-selection-drift'
  | 'interaction-semantic-drift'
  | 'markdown-source-drift';

export interface RichTextInteractionDivergence {
  kind: RichTextInteractionDivergenceKind;
  detail: string;
}

export type RichTextGeometryDivergenceKind =
  | 'geometry-click-selection-drift'
  | 'geometry-click-row-drift'
  | 'geometry-drag-selection-drift'
  | 'geometry-drag-text-drift';

export interface RichTextGeometryDivergence {
  kind: RichTextGeometryDivergenceKind;
  detail: string;
}

function normalizeText(text: string): string {
  return (text.match(/[\p{L}\p{N}]+/gu) ?? []).join(' ').toLocaleLowerCase();
}

function listKindAt(state: DriverState, pos: number): 'bullet-list' | 'ordered-list' {
  const lineStart = state.doc.lastIndexOf('\n', Math.max(0, pos - 1)) + 1;
  const lineEnd = state.doc.indexOf('\n', pos);
  const line = state.doc.slice(lineStart, lineEnd === -1 ? undefined : lineEnd);
  return /^\s*\d+[.)]\s/.test(line) ? 'ordered-list' : 'bullet-list';
}

function sourceLineAt(state: DriverState, pos: number): string {
  const lineStart = state.doc.lastIndexOf('\n', Math.max(0, pos - 1)) + 1;
  const lineEnd = state.doc.indexOf('\n', pos);
  return state.doc.slice(lineStart, lineEnd === -1 ? undefined : lineEnd);
}

function semanticText(kind: ElementKind, state: DriverState, pos: number, fallback: string): string {
  if (kind === 'list-marker') {
    return sourceLineAt(state, pos).replace(/^\s*(?:[-+*]|\d+[.)])\s+/, '');
  }
  if (kind === 'list-task-text' || kind === 'list-task-checkbox') {
    return sourceLineAt(state, pos).replace(/^\s*(?:[-+*]|\d+[.)])\s+\[[ xX]\]\s*/, '');
  }
  return fallback;
}

function mapFutoKind(
  kind: ElementKind,
  state: DriverState,
  pos: number,
): RichTextSemanticKind | null {
  if (/^heading-text-[1-6]$/.test(kind)) return kind.replace('heading-text-', 'heading-') as RichTextSemanticKind;
  if (kind === 'bold-text') return 'bold';
  if (kind === 'italic-text') return 'italic';
  if (kind === 'strikethrough-text') return 'strikethrough';
  if (kind === 'code-inline') return 'inline-code';
  if (kind === 'code-block') return 'code-block';
  if (kind === 'link-text' || kind === 'autolink') return 'link';
  if (kind === 'quote-text') return 'blockquote';
  if (kind === 'list-task-text' || kind === 'list-task-checkbox') return 'task-item';
  if (kind === 'list-marker') return listKindAt(state, pos);
  if (kind === 'hr-widget') return 'horizontal-rule';
  if (kind === 'image-widget') return 'image';
  if (kind === 'table-widget') return 'table';
  return null;
}

function semanticKey(semantic: RichTextSemantic): string {
  return `${semantic.kind}:${normalizeText(semantic.text)}`;
}

export function futoSemanticKeys(state: DriverState): Set<string> {
  const semantics = new Set<string>();
  for (const decoration of state.decorations) {
    const kind = mapFutoKind(decoration.kind, state, decoration.from.pos);
    if (!kind) continue;
    semantics.add(semanticKey({
      kind,
      text: semanticText(decoration.kind, state, decoration.from.pos, decoration.text),
    }));
  }
  return semantics;
}

export function richSemanticKeys(state: RichTextState): Set<string> {
  return new Set(state.semantics.map(semanticKey));
}

export function diffRichTextStates(
  futoNotes: DriverState,
  richText: RichTextState,
): RichTextDivergence[] {
  const divergences: RichTextDivergence[] = [];
  const futoVisible = futoNotes.visibleText.replace(/^\s*\d+[.)]\s*/gm, '');
  if (normalizeText(futoVisible) !== normalizeText(richText.plainText)) {
    divergences.push({
      kind: 'plain-text-drift',
      detail: 'visible word content differs after punctuation and whitespace normalization',
    });
  }

  const futo = futoSemanticKeys(futoNotes);
  const rich = richSemanticKeys(richText);
  for (const key of [...futo].sort()) {
    if (!rich.has(key)) {
      divergences.push({ kind: 'semantic-only-in-futo-notes', detail: key });
    }
  }
  for (const key of [...rich].sort()) {
    if (!futo.has(key)) {
      divergences.push({ kind: 'semantic-only-in-rich-text', detail: key });
    }
  }
  return divergences;
}

function normalizedVisibleText(text: string): string {
  return text.replace(/\u00a0/g, ' ').replace(/[ \t]+\n/g, '\n').trimEnd();
}

export function diffRichTextInteractionStates(
  futoNotes: RichTextInteractionState,
  richText: RichTextInteractionState,
  expectedMarkdown: string,
): RichTextInteractionDivergence[] {
  const divergences: RichTextInteractionDivergence[] = [];
  if (normalizedVisibleText(futoNotes.visibleText) !== normalizedVisibleText(richText.visibleText)) {
    divergences.push({
      kind: 'interaction-visible-text-drift',
      detail: 'visible text differs after the same editing gesture',
    });
  }
  if (
    futoNotes.visibleSelection.anchor !== richText.visibleSelection.anchor ||
    futoNotes.visibleSelection.head !== richText.visibleSelection.head
  ) {
    divergences.push({
      kind: 'interaction-selection-drift',
      detail: `visible selection futo=${futoNotes.visibleSelection.anchor}:${futoNotes.visibleSelection.head} tiptap=${richText.visibleSelection.anchor}:${richText.visibleSelection.head}`,
    });
  }
  // A blockquote is emitted once per source line by the CM decoration layer
  // and once per container by TipTap. Visible text + expected Markdown lock
  // its content, so interaction semantics compare the container presence.
  const interactionSemanticKey = (key: string) => key.startsWith('blockquote:') ? 'blockquote' : key;
  const futoSemantics = [...new Set(futoNotes.semanticKeys.map(interactionSemanticKey))].sort();
  const richSemantics = [...new Set(richText.semanticKeys.map(interactionSemanticKey))].sort();
  if (
    futoSemantics.length !== richSemantics.length ||
    futoSemantics.some((key, index) => key !== richSemantics[index])
  ) {
    divergences.push({
      kind: 'interaction-semantic-drift',
      detail: `semantic state futo=${JSON.stringify(futoSemantics)} tiptap=${JSON.stringify(richSemantics)}`,
    });
  }
  if (futoNotes.markdown !== expectedMarkdown) {
    divergences.push({
      kind: 'markdown-source-drift',
      detail: `expected ${JSON.stringify(expectedMarkdown)} but received ${JSON.stringify(futoNotes.markdown)}`,
    });
  }
  return divergences;
}

export function diffRichTextGeometryObservations(
  futoNotes: RichTextGeometryObservation,
  richText: RichTextGeometryObservation,
): RichTextGeometryDivergence[] {
  const divergences: RichTextGeometryDivergence[] = [];
  const futoDelta = {
    anchor: futoNotes.actualSelection.anchor - futoNotes.expectedSelection.anchor,
    head: futoNotes.actualSelection.head - futoNotes.expectedSelection.head,
  };
  const richDelta = {
    anchor: richText.actualSelection.anchor - richText.expectedSelection.anchor,
    head: richText.actualSelection.head - richText.expectedSelection.head,
  };
  const futoHitsTarget = futoDelta.anchor === 0 && futoDelta.head === 0;
  if (!futoHitsTarget && (
    futoDelta.anchor !== richDelta.anchor ||
    futoDelta.head !== richDelta.head
  )) {
    divergences.push({
      kind: futoNotes.kind === 'click'
        ? 'geometry-click-selection-drift'
        : 'geometry-drag-selection-drift',
      detail:
        `visible selection futo=${futoNotes.actualSelection.anchor}:${futoNotes.actualSelection.head} ` +
        `tiptap=${richText.actualSelection.anchor}:${richText.actualSelection.head} ` +
        `target=${futoNotes.expectedSelection.anchor}:${futoNotes.expectedSelection.head} ` +
        `delta futo=${futoDelta.anchor}:${futoDelta.head} tiptap=${richDelta.anchor}:${richDelta.head}`,
    });
  }

  if (futoNotes.kind === 'click' && futoNotes.targetPoints[0] && futoNotes.actualPoints[0]) {
    const futoRowDelta = futoNotes.actualPoints[0].documentY - futoNotes.targetPoints[0].documentY;
    const richRowDelta = richText.targetPoints[0] && richText.actualPoints[0]
      ? richText.actualPoints[0].documentY - richText.targetPoints[0].documentY
      : 0;
    const rowTolerance = Math.max(4, futoNotes.targetPoints[0].height * 0.5);
    if (!futoHitsTarget && Math.abs(futoRowDelta - richRowDelta) > rowTolerance) {
      divergences.push({
        kind: 'geometry-click-row-drift',
        detail:
          `caret row delta futo=${futoRowDelta.toFixed(1)}px ` +
          `tiptap=${richRowDelta.toFixed(1)}px (tolerance ${rowTolerance.toFixed(1)}px)`,
      });
    }
  }

  const expectedFrom = Math.min(
    futoNotes.expectedSelection.anchor,
    futoNotes.expectedSelection.head,
  );
  const expectedTo = Math.max(
    futoNotes.expectedSelection.anchor,
    futoNotes.expectedSelection.head,
  );
  const expectedText = futoNotes.visibleText.slice(expectedFrom, expectedTo);
  if (
    futoNotes.kind === 'drag' &&
    !futoHitsTarget &&
    futoNotes.selectedText !== expectedText &&
    futoNotes.selectedText !== richText.selectedText
  ) {
    divergences.push({
      kind: 'geometry-drag-text-drift',
      detail:
        `selected text futo=${JSON.stringify(futoNotes.selectedText)} ` +
        `tiptap=${JSON.stringify(richText.selectedText)}`,
    });
  }
  return divergences;
}
