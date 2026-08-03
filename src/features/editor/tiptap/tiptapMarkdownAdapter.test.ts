import assert from 'node:assert/strict';
import { afterEach, beforeAll, describe, it } from 'vitest';
import { JSDOM } from 'jsdom';
import { Editor } from '@tiptap/core';
import { TiptapMarkdownAdapter } from './tiptapMarkdownAdapter';
import { tiptapMarkdownExtensions } from './extensions';
import { insertMarkdownPaste } from './paste';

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
    'Event',
    'MouseEvent',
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
    extensions: tiptapMarkdownExtensions(),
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
    const source = 'Keep <u>underlined</u> intact.\n\nEditable.\n';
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

  it('deletes the intended duplicate block without confusing equal semantics', () => {
    const source = 'Same __word__.\n\nSame **word**.\n';
    const document = adapter(source);
    const firstBlockSize = document.editor.state.doc.child(0).nodeSize;

    document.editor.commands.deleteRange({ from: 0, to: firstBlockSize });

    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'Same **word**.\n',
    });
  });

  it('reorders duplicate semantic blocks by stable source identity', () => {
    const source = 'Same __word__.\n\nSame **word**.\n';
    const document = adapter(source);
    const json = document.editor.getJSON();
    json.content = [json.content![1], json.content![0]];

    document.editor.commands.setContent(json);

    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'Same **word**.\n\nSame __word__.\n\n',
    });
  });

  it('preserves thousands of untouched blocks around a tail edit', () => {
    const blocks = Array.from(
      { length: 2_000 },
      (_, index) => `Block ${index} with __source spelling__.`,
    );
    const source = `${blocks.join('\n\n')}\n`;
    const document = adapter(source);
    document.editor.commands.setTextSelection(
      textPosition(document.editor, 'Block 1999', 'Block 1999'.length),
    );

    document.editor.commands.insertContent(' changed');
    const result = document.serialize();

    assert.equal(result.ok, true);
    assert.ok(result.markdown.startsWith(`${blocks[0]}\n\n${blocks[1]}\n\n`));
    assert.ok(result.markdown.endsWith('Block 1999 changed with **source spelling**.\n'));
    assert.equal(document.lastSerializationStats.fingerprintedBlocks, 1);
    assert.equal(document.lastSerializationStats.serializedBlocks, 1);
  }, 15_000);

  it('toggles a checkbox through the rendered control without dropping the blank line', () => {
    const source = 'Intro paragraph.\n\n- [ ] Toggle me\n';
    const document_ = adapter(source);
    assert.deepEqual(document_.serialize(), { ok: true, markdown: source });

    const checkbox = document.querySelector<HTMLInputElement>('input[type=checkbox]');
    assert.ok(checkbox, 'task item rendered no checkbox control');
    checkbox.click();

    assert.deepEqual(document_.serialize(), {
      ok: true,
      markdown: 'Intro paragraph.\n\n- [x] Toggle me\n',
    });
  });

  it('parses pasted Markdown wikilinks as semantic inline nodes', () => {
    const document = adapter('Paste: \n');
    document.editor.commands.setTextSelection(textPosition(document.editor, 'Paste: ', 7));

    insertMarkdownPaste(document.editor, '[[Target note|Alias]]');

    assert.match(JSON.stringify(document.editor.getJSON()), /"type":"wikilink"/);
    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'Paste: [[Target note|Alias]]\n',
    });
  });

  it('keeps reference syntax and its definition when link text is edited', () => {
    const source = 'See [Anthropic][anth].\n\n[anth]: https://anthropic.com\n';
    const document = adapter(source);
    const start = textPosition(document.editor, 'Anthropic', 0);
    document.editor.commands.setTextSelection({ from: start, to: start + 'Anthropic'.length });

    document.editor.commands.insertContent('Claude');

    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'See [Claude][anth].\n\n[anth]: https://anthropic.com\n',
    });
  });

  it('does not discard a reference definition when its original paragraph is deleted', () => {
    const source = 'See [Anthropic][anth].\n\n[anth]: https://anthropic.com\n\nKeep me.\n';
    const document = adapter(source);
    const firstBlockSize = document.editor.state.doc.child(0).nodeSize;

    document.editor.commands.deleteRange({ from: 0, to: firstBlockSize });

    assert.deepEqual(document.serialize(), {
      ok: true,
      markdown: 'Keep me.\n\n[anth]: https://anthropic.com\n\n',
    });
  });
});
