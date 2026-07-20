export type RichTextSemanticKind =
  | 'heading-1' | 'heading-2' | 'heading-3'
  | 'heading-4' | 'heading-5' | 'heading-6'
  | 'bold' | 'italic' | 'strikethrough'
  | 'inline-code' | 'code-block'
  | 'link' | 'blockquote'
  | 'bullet-list' | 'ordered-list' | 'task-item'
  | 'horizontal-rule' | 'image' | 'table';

export interface RichTextSemantic {
  kind: RichTextSemanticKind;
  text: string;
  attrs?: Record<string, string | number | boolean | null>;
}

export interface RichTextState {
  markdown: string;
  plainText: string;
  visibleText: string;
  visibleSelection: { anchor: number; head: number };
  html: string;
  selection: { from: number; to: number };
  semantics: RichTextSemantic[];
}

export type RichTextInteractionAction =
  | { type: 'key'; key: 'ArrowLeft' | 'ArrowRight' | 'ArrowUp' | 'ArrowDown' | 'Shift+ArrowLeft' | 'Shift+ArrowRight' | 'Shift+ArrowUp' | 'Shift+ArrowDown' | 'Home' | 'End' | 'Shift+Home' | 'Shift+End' | 'Backspace' | 'Delete' | 'Enter' | 'Meta+a' | 'Meta+b' | 'Meta+c' | 'Meta+i' | 'Meta+Shift+s' | 'Meta+v' | 'Meta+x' | 'Meta+z' | 'Meta+Shift+z' }
  | { type: 'type'; text: string }
  | { type: 'paste'; text: string }
  | { type: 'pasteHtml'; html: string; text: string }
  | { type: 'compose'; text: string }
  | { type: 'click'; text: string; offset: number; count?: number }
  | { type: 'clickPastEnd'; text: string; pixels?: number }
  | {
      type: 'drag';
      anchor: { text: string; offset: number };
      head: { text: string; offset: number };
    }
  | { type: 'clickTask'; index?: number };

export interface RichTextInteractionScenario {
  name: string;
  markdown: string;
  caret?: { text: string; offset: number };
  blockCaret?: {
    kind: 'paragraph' | 'list-item' | 'blockquote' | 'heading';
    index?: number;
    edge?: 'start' | 'end';
  };
  selection?: {
    anchor: { text: string; offset: number };
    head: { text: string; offset: number };
  };
  actions: RichTextInteractionAction[];
  expectedMarkdown: string;
}

export interface RichTextInteractionState {
  markdown: string;
  visibleText: string;
  visibleSelection: { anchor: number; head: number };
  semanticKeys: string[];
}

export interface RichTextGeometryPoint {
  offset: number;
  x: number;
  y: number;
  documentX: number;
  documentY: number;
  height: number;
}

export interface RichTextGeometryObservation {
  name: string;
  kind: 'click' | 'drag';
  visibleText: string;
  expectedSelection: { anchor: number; head: number };
  actualSelection: { anchor: number; head: number };
  selectedText: string;
  targetPoints: RichTextGeometryPoint[];
  actualPoints: RichTextGeometryPoint[];
}

export interface RichTextDriver {
  setMarkdown(markdown: string): Promise<void>;
  placeCaretInText(text: string, offset: number): Promise<void>;
  placeCaretInBlock(
    kind: 'paragraph' | 'list-item' | 'blockquote' | 'heading',
    index: number,
    edge: 'start' | 'end',
  ): Promise<void>;
  selectBetween(
    anchorText: string,
    anchorOffset: number,
    headText: string,
    headOffset: number,
  ): Promise<void>;
  state(): Promise<RichTextState>;
  identify(): Promise<{ name: 'tiptap'; version: string }>;
}
