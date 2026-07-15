import { Editor, type JSONContent } from '@tiptap/core';
import StarterKit from '@tiptap/starter-kit';
import { Markdown } from '@tiptap/markdown';
import TaskList from '@tiptap/extension-task-list';
import TaskItem from '@tiptap/extension-task-item';
import Image from '@tiptap/extension-image';
import { TableKit } from '@tiptap/extension-table';
import type {
  RichTextDriver,
  RichTextSemantic,
  RichTextSemanticKind,
  RichTextState,
} from './protocol';

declare global {
  interface Window {
    __richTextDriver?: RichTextDriver;
  }
}

function textOf(node: JSONContent): string {
  if (typeof node.text === 'string') return node.text;
  return (node.content ?? []).map(textOf).join('');
}

function markKind(type: string): RichTextSemanticKind | null {
  if (type === 'bold') return 'bold';
  if (type === 'italic') return 'italic';
  if (type === 'strike') return 'strikethrough';
  if (type === 'code') return 'inline-code';
  if (type === 'link') return 'link';
  return null;
}

function extractSemantics(document: JSONContent): RichTextSemantic[] {
  const semantics: RichTextSemantic[] = [];

  function visit(node: JSONContent, ancestors: string[]): void {
    const text = textOf(node);
    if (node.type === 'heading') {
      const level = Number(node.attrs?.level ?? 1);
      semantics.push({ kind: `heading-${Math.min(6, Math.max(1, level))}` as RichTextSemanticKind, text });
    } else if (node.type === 'codeBlock') {
      semantics.push({ kind: 'code-block', text, attrs: { language: node.attrs?.language ?? null } });
    } else if (node.type === 'blockquote') {
      semantics.push({ kind: 'blockquote', text });
    } else if (node.type === 'taskItem') {
      semantics.push({ kind: 'task-item', text, attrs: { checked: Boolean(node.attrs?.checked) } });
    } else if (node.type === 'listItem') {
      const kind = ancestors.includes('orderedList') ? 'ordered-list' : 'bullet-list';
      semantics.push({ kind, text });
    } else if (node.type === 'horizontalRule') {
      semantics.push({ kind: 'horizontal-rule', text: '' });
    } else if (node.type === 'image') {
      semantics.push({
        kind: 'image',
        text: String(node.attrs?.alt ?? ''),
        attrs: { src: String(node.attrs?.src ?? '') },
      });
    } else if (node.type === 'table') {
      semantics.push({ kind: 'table', text });
    }

    if (typeof node.text === 'string') {
      for (const mark of node.marks ?? []) {
        const kind = markKind(mark.type);
        if (kind) semantics.push({ kind, text: node.text, attrs: mark.attrs });
      }
    }

    const nextAncestors = node.type ? [...ancestors, node.type] : ancestors;
    for (const child of node.content ?? []) visit(child, nextAncestors);
  }

  visit(document, []);
  return semantics;
}

const target = document.querySelector('#editor');
if (!(target instanceof HTMLElement)) throw new Error('Missing #editor mount point');

const editor = new Editor({
  element: target,
  extensions: [
    StarterKit.configure({ link: { openOnClick: false } }),
    TaskList,
    TaskItem.configure({ nested: true }),
    Image,
    TableKit,
    Markdown,
  ],
  content: '',
});

window.__richTextDriver = {
  async setMarkdown(markdown) {
    editor.commands.setContent(markdown, {
      contentType: 'markdown',
      emitUpdate: false,
    });
    editor.commands.setTextSelection(1);
    await new Promise((resolve) => requestAnimationFrame(resolve));
  },
  async state(): Promise<RichTextState> {
    return {
      markdown: editor.getMarkdown(),
      plainText: editor.getText({ blockSeparator: '\n' }),
      html: editor.getHTML(),
      selection: {
        from: editor.state.selection.from,
        to: editor.state.selection.to,
      },
      semantics: extractSemantics(editor.getJSON()),
    };
  },
  async identify() {
    return { name: 'tiptap', version: '3.27.4' };
  },
};
