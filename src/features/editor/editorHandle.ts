import type { EditorView } from '@codemirror/view';
import type { SetEditorContentOptions } from './editorContentSync';

export interface EditorHandle {
  setContent(text: string, options?: SetEditorContentOptions): void;
  getContent(): string | undefined;
  focus(): void;
  blur(): void;
  hasFocus(): boolean;
  isComposing(): boolean;
  placeCaretAtEnd(): void;
  getSelection(): { from: number; to: number } | null;
  setSelection(from: number, to: number): void;
  insertText(text: string): string | undefined;
  moveRecoveryDraft?(previousNoteId: string, nextNoteId: string): void;
  getEditorElement(): HTMLElement | null;
  getView(): EditorView | null;
  refreshDecorations?(): void;
  warmScroll?(): { grew: number; steps: number } | null;
}
