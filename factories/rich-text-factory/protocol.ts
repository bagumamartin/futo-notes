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
  html: string;
  selection: { from: number; to: number };
  semantics: RichTextSemantic[];
}

export interface RichTextDriver {
  setMarkdown(markdown: string): Promise<void>;
  state(): Promise<RichTextState>;
  identify(): Promise<{ name: 'tiptap'; version: string }>;
}
