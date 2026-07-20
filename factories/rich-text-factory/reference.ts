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

function visibleSelection(root: HTMLElement): { anchor: number; head: number } {
  const selection = window.getSelection();
  if (!selection?.anchorNode || !selection.focusNode) return { anchor: 0, head: 0 };

  const offsetTo = (node: Node, offset: number): number => {
    if (!root.contains(node) && node !== root) return 0;
    const range = document.createRange();
    range.selectNodeContents(root);
    range.setEnd(node, offset);
    return range.toString().length;
  };

  return {
    anchor: offsetTo(selection.anchorNode, selection.anchorOffset),
    head: offsetTo(selection.focusNode, selection.focusOffset),
  };
}

function textNodeContaining(root: HTMLElement, text: string): { node: Text; start: number } | null {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node = walker.nextNode();
  while (node) {
    const value = node.nodeValue ?? '';
    const start = value.indexOf(text);
    if (start >= 0) return { node: node as Text, start };
    node = walker.nextNode();
  }
  return null;
}

const target = document.querySelector('#editor');
if (!(target instanceof HTMLElement)) throw new Error('Missing #editor mount point');

function createEditor(markdown = ''): Editor {
  return new Editor({
    element: target,
    extensions: [
      StarterKit.configure({ link: { openOnClick: false } }),
      TaskList,
      TaskItem.configure({ nested: true }),
      Image,
      TableKit,
      Markdown,
    ],
    content: markdown,
    contentType: 'markdown',
  });
}

let editor = createEditor();

window.__richTextDriver = {
  async setMarkdown(markdown) {
    // Every scenario needs a fresh history stack. `setContent` itself leaves
    // prior undo state reachable, which made Meta+Z in one scenario revert a
    // formatting transaction from the previous scenario.
    editor.destroy();
    target.replaceChildren();
    editor = createEditor(markdown);
    editor.commands.setTextSelection(1);
    await new Promise((resolve) => requestAnimationFrame(resolve));
  },
  async placeCaretInText(text, offset) {
    const match = textNodeContaining(editor.view.dom, text);
    if (!match) throw new Error(`Rendered text not found: ${text}`);
    if (offset < 0 || offset > text.length) throw new Error(`Invalid caret offset ${offset} for ${text}`);
    const position = editor.view.posAtDOM(match.node, match.start + offset);
    editor.commands.setTextSelection(position);
    editor.commands.focus();
    await new Promise((resolve) => requestAnimationFrame(resolve));
  },
  async placeCaretInBlock(kind, index, edge) {
    const selectors = {
      paragraph: ':scope > p',
      'list-item': 'li > p',
      blockquote: 'blockquote p',
      heading: 'h1, h2, h3, h4, h5, h6',
    } as const;
    const blocks = editor.view.dom.querySelectorAll(selectors[kind]);
    const block = blocks.item(index);
    if (!(block instanceof HTMLElement)) throw new Error(`Rendered ${kind} block ${index} not found`);
    const domOffset = edge === 'start' ? 0 : block.childNodes.length;
    const position = editor.view.posAtDOM(block, domOffset);
    editor.commands.setTextSelection(position);
    editor.commands.focus();
    await new Promise((resolve) => requestAnimationFrame(resolve));
  },
  async selectBetween(anchorText, anchorOffset, headText, headOffset) {
    const anchorMatch = textNodeContaining(editor.view.dom, anchorText);
    const headMatch = textNodeContaining(editor.view.dom, headText);
    if (!anchorMatch) throw new Error(`Rendered text not found: ${anchorText}`);
    if (!headMatch) throw new Error(`Rendered text not found: ${headText}`);
    if (
      anchorOffset < 0 || anchorOffset > anchorText.length ||
      headOffset < 0 || headOffset > headText.length
    ) {
      throw new Error(`Invalid selection ${anchorOffset}:${headOffset}`);
    }
    const from = editor.view.posAtDOM(anchorMatch.node, anchorMatch.start + anchorOffset);
    const to = editor.view.posAtDOM(headMatch.node, headMatch.start + headOffset);
    editor.commands.setTextSelection({ from: Math.min(from, to), to: Math.max(from, to) });
    editor.commands.focus();
    await new Promise((resolve) => requestAnimationFrame(resolve));
  },
  async state(): Promise<RichTextState> {
    return {
      markdown: editor.getMarkdown(),
      plainText: editor.getText({ blockSeparator: '\n' }),
      // Interaction text is semantic DOM text. Block spacing belongs to the
      // geometry oracle; innerText invents browser-specific extra newlines for
      // empty block elements and made equivalent paragraph layouts compare as
      // different content.
      visibleText: editor.view.dom.textContent ?? '',
      visibleSelection: visibleSelection(editor.view.dom),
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
