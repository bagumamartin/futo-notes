import assert from 'node:assert/strict';
import { afterEach, beforeAll, describe, it } from 'vitest';
import { JSDOM } from 'jsdom';
import { Editor } from '@tiptap/core';
import StarterKit from '@tiptap/starter-kit';
import { TableKit } from '@tiptap/extension-table';
import TaskList from '@tiptap/extension-task-list';
import TaskItem from '@tiptap/extension-task-item';
import Image from '@tiptap/extension-image';
import { Markdown } from '@tiptap/markdown';
import { TiptapMarkdownAdapter } from './tiptapMarkdownAdapter';

const editors: Editor[] = [];

beforeAll(() => {
  const dom = new JSDOM('<div id="root"></div>', {
    pretendToBeVisual: true,
    url: 'http://localhost',
  });
  for (const key of [
    'window',
    'document',
    'navigator',
    'Node',
    'HTMLElement',
    'Element',
    'MutationObserver',
    'DOMParser',
    'getComputedStyle',
    'requestAnimationFrame',
    'cancelAnimationFrame',
  ]) {
    const candidate = dom.window[key as keyof Window];
    Object.defineProperty(globalThis, key, {
      value: typeof candidate === 'function' ? candidate.bind(dom.window) : candidate,
      configurable: true,
    });
  }
  Object.defineProperty(globalThis, 'innerHeight', { value: 800, configurable: true });
});

afterEach(() => {
  while (editors.length) editors.pop()?.destroy();
  document.body.innerHTML = '<div id="root"></div>';
});

function adapter(markdown: string): TiptapMarkdownAdapter {
  const editor = new Editor({
    element: document.querySelector('#root') as HTMLElement,
    extensions: [StarterKit, TaskList, TaskItem, Image, TableKit, Markdown],
    content: '',
  });
  editors.push(editor);
  const result = new TiptapMarkdownAdapter(editor);
  result.load(markdown);
  return result;
}

function textPosition(editor: Editor, needle: string, offset: number): number {
  let result = -1;
  editor.state.doc.descendants((node, position) => {
    if (!node.isText || result >= 0) return result < 0;
    const start = (node.text ?? '').indexOf(needle);
    if (start < 0) return true;
    result = position + start + offset;
    return false;
  });
  if (result < 0) throw new Error(`Text not found: ${needle}`);
  return result;
}

describe('TipTap product Markdown adapter', () => {
  it('keeps collapsed formatting state out of Markdown until text exists', () => {
    const source = 'Plain tail\n\nSecond __untouched__.\n';
    const document = adapter(source);
    document.editor.commands.setTextSelection(textPosition(document.editor, 'Plain tail', 6));

    document.editor.commands.toggleBold();
    assert.deepEqual(document.serialize(), { ok: true, markdown: source });

    document.editor.commands.insertContent('x');
    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'Plain **x**tail\n\nSecond __untouched__.\n',
    });
  });

  it('returns the last safe Markdown when an edit touches unowned syntax', () => {
    const source = 'Keep [[linked note]] intact.\n\nEditable.\n';
    const document = adapter(source);
    document.editor.commands.setTextSelection(textPosition(document.editor, 'Keep', 4));
    document.editor.commands.insertContent(' changed');

    const result = document.serialize();
    assert.equal(result.ok, false);
    assert.equal(result.markdown, source);
  });

  it('restores exact bytes after undo returns to the loaded document', () => {
    const source = 'Plain __bold__ text.\n\n3) item\n';
    const document = adapter(source);
    document.editor.commands.setTextSelection(textPosition(document.editor, 'Plain', 5));
    document.editor.commands.insertContent(' changed');
    assert.notEqual(document.serialize().markdown, source);

    assert.equal(document.editor.commands.undo(), true);
    assert.deepEqual(document.serialize(), { ok: true, markdown: source });
  });

  it('does not treat schema defaults in untouched tables and lists as edits', () => {
    const source = [
      '| hey there |  |',
      '| --- | --- |',
      '|  |  |',
      '',
      '- Keep _italic_ source',
      '',
      'Edit me.',
      '',
    ].join('\n');
    const document = adapter(source);

    assert.deepEqual(document.serialize(), { ok: true, markdown: source });

    document.editor.commands.setTextSelection(textPosition(document.editor, 'Edit me.', 7));
    document.editor.commands.insertContent(' changed');
    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: [
        '| hey there |  |',
        '| --- | --- |',
        '|  |  |',
        '',
        '- Keep _italic_ source',
        '',
        'Edit me changed.',
        '',
      ].join('\n'),
    });

    assert.equal(document.editor.commands.undo(), true);
    assert.deepEqual(document.serialize(), { ok: true, markdown: source });
  });
});
