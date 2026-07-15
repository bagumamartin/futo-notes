import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import type { DriverState } from '../../obsidian-factory/driver/protocol';
import type { RichTextState } from '../protocol';
import { diffRichTextStates } from './diff';

function position(pos: number) {
  return { line: 0, ch: pos, pos };
}

function futoState(): DriverState {
  return {
    doc: '**Hello**',
    cursor: position(2),
    selection: { head: position(2), anchor: position(2) },
    visibleText: 'Hello',
    decorations: [{
      from: position(2),
      to: position(7),
      kind: 'bold-text',
      replaced: false,
      classes: ['cm-md-strong'],
      text: 'Hello',
    }],
  };
}

function richState(): RichTextState {
  return {
    markdown: '**Hello**',
    plainText: 'Hello',
    html: '<p><strong>Hello</strong></p>',
    selection: { from: 1, to: 1 },
    semantics: [{ kind: 'bold', text: 'Hello' }],
  };
}

describe('rich-text factory diff', () => {
  it('accepts matching visible text and rich-text semantics', () => {
    assert.deepEqual(diffRichTextStates(futoState(), richState()), []);
  });

  it('reports content and formatting drift independently', () => {
    const rich = richState();
    rich.plainText = 'Goodbye';
    rich.semantics = [];

    assert.deepEqual(diffRichTextStates(futoState(), rich).map((item) => item.kind), [
      'plain-text-drift',
      'semantic-only-in-futo-notes',
    ]);
  });

  it('compares rendered list content instead of marker glyphs', () => {
    const futo = futoState();
    futo.doc = '1. First item';
    futo.visibleText = '1.First item';
    futo.decorations = [{
      from: position(0),
      to: position(3),
      kind: 'list-marker',
      replaced: true,
      classes: ['cm-md-number'],
      text: '1.',
    }];
    const rich = richState();
    rich.plainText = 'First item';
    rich.semantics = [{ kind: 'ordered-list', text: 'First item' }];

    assert.deepEqual(diffRichTextStates(futo, rich), []);
  });
});
