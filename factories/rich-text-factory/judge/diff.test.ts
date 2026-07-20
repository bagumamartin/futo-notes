import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import type { DriverState } from '../../obsidian-factory/driver/protocol';
import type {
  RichTextGeometryObservation,
  RichTextInteractionState,
  RichTextState,
} from '../protocol';
import {
  diffRichTextGeometryObservations,
  diffRichTextInteractionStates,
  diffRichTextStates,
} from './diff';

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
    visibleText: 'Hello',
    visibleSelection: { anchor: 0, head: 0 },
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

describe('rich-text interaction diff', () => {
  const state = (overrides: Partial<RichTextInteractionState> = {}): RichTextInteractionState => ({
    markdown: 'Plain **bold** tail',
    visibleText: 'Plain bold tail',
    visibleSelection: { anchor: 10, head: 10 },
    semanticKeys: ['bold:bold'],
    ...overrides,
  });

  it('accepts the same visible result while requiring exact FUTO Markdown bytes', () => {
    assert.deepEqual(
      diffRichTextInteractionStates(state(), state({ markdown: 'Plain __bold__ tail' }), 'Plain **bold** tail'),
      [],
    );
  });

  it('reports visible, selection, and source preservation failures independently', () => {
    assert.deepEqual(
      diffRichTextInteractionStates(
        state({ markdown: 'Plain bold tail', visibleText: 'Plain bol tail', visibleSelection: { anchor: 9, head: 9 } }),
        state(),
        'Plain **bold** tail',
      ).map((item) => item.kind),
      ['interaction-visible-text-drift', 'interaction-selection-drift', 'markdown-source-drift'],
    );
  });

  it('reports a semantic drift even when edited text and selection still match', () => {
    assert.deepEqual(
      diffRichTextInteractionStates(
        state({ semanticKeys: [] }),
        state({ semanticKeys: ['heading-1:hello'] }),
        'Plain **bold** tail',
      ).map((item) => item.kind),
      ['interaction-semantic-drift'],
    );
  });

  it('treats per-line and per-container blockquote decorations as the same interaction semantics', () => {
    assert.deepEqual(
      diffRichTextInteractionStates(
        state({ semanticKeys: ['blockquote:hello', 'blockquote:world'] }),
        state({ semanticKeys: ['blockquote:helloworld'] }),
        'Plain **bold** tail',
      ),
      [],
    );
  });
});

describe('rich-text pointer geometry diff', () => {
  const observation = (
    overrides: Partial<RichTextGeometryObservation> = {},
  ): RichTextGeometryObservation => ({
    name: 'click-word-middle',
    kind: 'click',
    visibleText: 'first line\nsecond line',
    expectedSelection: { anchor: 3, head: 3 },
    actualSelection: { anchor: 3, head: 3 },
    selectedText: '',
    targetPoints: [{ offset: 3, x: 42, y: 20, documentX: 42, documentY: 20, height: 24 }],
    actualPoints: [{ offset: 3, x: 42, y: 20, documentX: 42, documentY: 20, height: 24 }],
    ...overrides,
  });

  it('reports a click that lands at the wrong visible offset and on the following row', () => {
    const futo = observation({
      actualSelection: { anchor: 15, head: 15 },
      actualPoints: [{ offset: 15, x: 42, y: 48, documentX: 42, documentY: 48, height: 24 }],
    });

    assert.deepEqual(
      diffRichTextGeometryObservations(futo, observation()).map((item) => item.kind),
      ['geometry-click-selection-drift', 'geometry-click-row-drift'],
    );
  });

  it('reports inaccurate drag endpoints and the resulting selected text independently', () => {
    const targetPoints = [
      { offset: 11, x: 16, y: 48, documentX: 16, documentY: 48, height: 24 },
      { offset: 22, x: 90, y: 76, documentX: 90, documentY: 76, height: 24 },
    ];
    const rich = observation({
      name: 'drag-across-bullets',
      kind: 'drag',
      expectedSelection: { anchor: 11, head: 22 },
      actualSelection: { anchor: 11, head: 22 },
      selectedText: 'second line',
      targetPoints,
      actualPoints: targetPoints,
    });
    const futo = observation({
      name: 'drag-across-bullets',
      kind: 'drag',
      expectedSelection: { anchor: 11, head: 22 },
      actualSelection: { anchor: 8, head: 22 },
      selectedText: 'ne\nsecond line',
      targetPoints,
      actualPoints: [
        { offset: 8, x: 4, y: 20, documentX: 4, documentY: 20, height: 24 },
        targetPoints[1],
      ],
    });

    assert.deepEqual(
      diffRichTextGeometryObservations(futo, rich).map((item) => item.kind),
      ['geometry-drag-selection-drift', 'geometry-drag-text-drift'],
    );
  });

  it('does not blame FUTO when it hits the declared target and the TipTap gesture collapses', () => {
    const targetPoints = [
      { offset: 11, x: 16, y: 48, documentX: 16, documentY: 48, height: 24 },
      { offset: 22, x: 90, y: 76, documentX: 90, documentY: 76, height: 24 },
    ];
    const futo = observation({
      name: 'drag-backward',
      kind: 'drag',
      expectedSelection: { anchor: 22, head: 11 },
      actualSelection: { anchor: 22, head: 11 },
      selectedText: 'second line',
      targetPoints: [...targetPoints].reverse(),
      actualPoints: [...targetPoints].reverse(),
    });
    const rich = observation({
      name: 'drag-backward',
      kind: 'drag',
      expectedSelection: { anchor: 22, head: 11 },
      actualSelection: { anchor: 11, head: 11 },
      selectedText: '',
      targetPoints: [...targetPoints].reverse(),
      actualPoints: [targetPoints[0], targetPoints[0]],
    });

    assert.deepEqual(diffRichTextGeometryObservations(futo, rich), []);
  });
});
