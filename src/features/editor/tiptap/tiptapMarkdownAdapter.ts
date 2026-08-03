import type { Editor, JSONContent } from '@tiptap/core';
import type { MarkdownManager } from '@tiptap/markdown';
import { EditorState } from '@tiptap/pm/state';
import {
  type LocalizedMarkdownBlocker,
  LocalizedMarkdownSession,
  type LocalizedMarkdownSerializationStats,
  parseMarkdownWithSourceTokens,
  UnsupportedLocalizedMarkdownEditError,
} from './localizedMarkdown';
import { anchorMarkdownDocument } from './sourceAnchors';

export type MarkdownSerialization =
  | { ok: true; markdown: string }
  | { ok: false; markdown: string; error: UnsupportedLocalizedMarkdownEditError };

export interface TiptapMarkdownLoadStats {
  parseMs: number;
  createDocumentMs: number;
  mountDocumentMs: number;
  createSourceSidecarMs: number;
  totalMs: number;
}

/**
 * The product boundary between TipTap's semantic editor state and the note
 * session's Markdown string. No cursor position is ever translated to a source
 * offset.
 */
export class TiptapMarkdownAdapter {
  private session: LocalizedMarkdownSession | null = null;
  private safeMarkdown = '';
  private loadStats: TiptapMarkdownLoadStats = {
    parseMs: 0,
    createDocumentMs: 0,
    mountDocumentMs: 0,
    createSourceSidecarMs: 0,
    totalMs: 0,
  };

  constructor(readonly editor: Editor) {}

  load(markdown: string, preserveSelection = false): void {
    const startedAt = performance.now();
    const manager = this.manager();
    const previousSelection = preserveSelection
      ? { from: this.editor.state.selection.from, to: this.editor.state.selection.to }
      : null;
    const parseStartedAt = performance.now();
    const sourceParse = parseMarkdownWithSourceTokens(manager, markdown);
    const parsed = anchorMarkdownDocument(sourceParse.document);
    const parsedAt = performance.now();
    const document = this.editor.schema.nodeFromJSON(parsed);
    const documentCreatedAt = performance.now();
    this.editor.view.updateState(
      EditorState.create({
        schema: this.editor.schema,
        doc: document,
        plugins: this.editor.state.plugins,
      }),
    );
    const documentMountedAt = performance.now();
    const baselineDocument = this.editor.getJSON();
    this.session = new LocalizedMarkdownSession(
      markdown,
      manager,
      baselineDocument,
      this.editor.state.doc,
      parsed,
      sourceParse.tokens,
    );
    const sidecarCreatedAt = performance.now();
    this.loadStats = {
      parseMs: parsedAt - parseStartedAt,
      createDocumentMs: documentCreatedAt - parsedAt,
      mountDocumentMs: documentMountedAt - documentCreatedAt,
      createSourceSidecarMs: sidecarCreatedAt - documentMountedAt,
      totalMs: sidecarCreatedAt - startedAt,
    };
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
      const markdown = this.session.serializeProseMirror(this.editor.state.doc);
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

  get preservationBlocker(): LocalizedMarkdownBlocker | null {
    return this.session?.preservationBlocker ?? null;
  }

  get lastSerializationStats(): LocalizedMarkdownSerializationStats {
    return (
      this.session?.lastSerializationStats ?? {
        visitedBlocks: 0,
        fingerprintedBlocks: 0,
        serializedBlocks: 0,
      }
    );
  }

  get lastLoadStats(): TiptapMarkdownLoadStats {
    return this.loadStats;
  }

  private manager(): MarkdownManager {
    const manager = this.editor.markdown;
    if (!manager) throw new Error('TiptapMarkdownAdapter requires the TipTap Markdown extension');
    return manager;
  }
}
