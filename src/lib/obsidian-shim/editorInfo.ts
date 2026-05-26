// Obsidian's `editorInfoField` is a CM6 StateField that gives plugin code
// access to the surrounding editor context (Editor wrapper, TFile, App).
// Outliner and several others read it to find the editor that owns a state.

import { StateField, type EditorState } from '@codemirror/state';
import { Editor } from './editor';
import type { TFile } from './tfile';
import { getApp } from './app';

export interface EditorInfo {
  editor: Editor;
  app: ReturnType<typeof getApp>;
  file: TFile | null;
  view: unknown; // MarkdownView — circular import; assigned at runtime
}

// We build a brand-new Editor wrapper at field-init time. The wrapper holds
// no state of its own — it reads from the live EditorView via getActiveEditorView.
export const editorInfoField: StateField<EditorInfo> = StateField.define<EditorInfo>({
  create(_state: EditorState): EditorInfo {
    return {
      editor: new Editor(),
      app: getApp(),
      file: getApp().workspace.getActiveFile(),
      view: null,
    };
  },
  update(value: EditorInfo, _tr): EditorInfo {
    // Keep the same Editor instance — its `cm` getter reads the active view
    // dynamically. Refresh the file/view pointer for plugins that observe it.
    value.file = getApp().workspace.getActiveFile();
    return value;
  },
});
