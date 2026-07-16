import type { Editor, JSONContent } from '@tiptap/core';
import type { MarkdownManager } from '@tiptap/markdown';
import { EditorState } from '@tiptap/pm/state';
import {
  LocalizedMarkdownSession,
  UnsupportedLocalizedMarkdownEditError,
} from './localizedMarkdown';
import { anchorMarkdownDocument } from './sourceAnchors';

export type MarkdownSerialization =
  | { ok: true; markdown: string }
  | { ok: false; markdown: string; error: UnsupportedLocalizedMarkdownEditError };

/**
 * The product boundary between TipTap's semantic editor state and the note
 * session's Markdown string. No cursor position is ever translated to a source
 * offset.
 */
export class TiptapMarkdownAdapter {
  private session: LocalizedMarkdownSession | null = null;
  private safeMarkdown = '';

  constructor(readonly editor: Editor) {}

  load(markdown: string, preserveSelection = false): void {
    const manager = this.manager();
    const previousSelection = preserveSelection
      ? { from: this.editor.state.selection.from, to: this.editor.state.selection.to }
      : null;
    const document = this.editor.schema.nodeFromJSON(
      anchorMarkdownDocument(manager.parse(markdown)),
    );
    this.editor.view.updateState(
      EditorState.create({
        schema: this.editor.schema,
        doc: document,
        plugins: this.editor.state.plugins,
      }),
    );
    this.session = new LocalizedMarkdownSession(markdown, manager, this.editor.getJSON());
    this.safeMarkdown = markdown;

    if (previousSelection) {
      const maximum = document.content.size;
      this.editor.commands.setTextSelection({
        from: Math.max(1, Math.min(previousSelection.from, maximum)),
        to: Math.max(1, Math.min(previousSelection.to, maximum)),
      });
    }
  }

  serialize(): MarkdownSerialization {
    if (!this.session) throw new Error('Load Markdown before serializing');
    try {
      const markdown = this.session.serialize(this.editor.getJSON());
      this.safeMarkdown = markdown;
      return { ok: true, markdown };
    } catch (error) {
      if (!(error instanceof UnsupportedLocalizedMarkdownEditError)) throw error;
      return { ok: false, markdown: this.safeMarkdown, error };
    }
  }

  get safeSource(): string {
    return this.safeMarkdown;
  }

  get recoveryDocument(): JSONContent {
    return this.editor.getJSON();
  }

  get recoveryText(): string {
    return this.editor.getText({ blockSeparator: '\n\n' });
  }

  restoreRecoveryDocument(document: JSONContent): void {
    const node = this.editor.schema.nodeFromJSON(document);
    this.editor.view.updateState(
      EditorState.create({
        schema: this.editor.schema,
        doc: node,
        plugins: this.editor.state.plugins,
      }),
    );
  }

  get preservationMode(): 'localized' | 'exact-only' | null {
    return this.session?.preservationMode ?? null;
  }

  private manager(): MarkdownManager {
    const manager = this.editor.markdown;
    if (!manager) throw new Error('TiptapMarkdownAdapter requires the TipTap Markdown extension');
    return manager;
  }
}
