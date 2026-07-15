import type { DriverState, ElementKind } from '../../obsidian-factory/driver/protocol';
import type { RichTextSemantic, RichTextSemanticKind, RichTextState } from '../protocol';

export type RichTextDivergenceKind =
  | 'plain-text-drift'
  | 'semantic-only-in-futo-notes'
  | 'semantic-only-in-rich-text';

export interface RichTextDivergence {
  kind: RichTextDivergenceKind;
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

function futoSemantics(state: DriverState): Set<string> {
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

function richSemantics(state: RichTextState): Set<string> {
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

  const futo = futoSemantics(futoNotes);
  const rich = richSemantics(richText);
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
