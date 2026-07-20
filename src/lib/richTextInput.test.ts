// @vitest-environment jsdom

import { markdown } from '@codemirror/lang-markdown';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it } from 'vitest';
import {
  closingSyntaxForSelection,
  inlineSplitSyntaxAt,
  richTextClipboardPayload,
  richTextCompositionStartPlan,
  richTextEditPlan,
} from './richTextInput';

const views: EditorView[] = [];

function viewFor(doc: string): EditorView {
  const view = new EditorView({
    state: EditorState.create({ doc, extensions: [markdown()] }),
    parent: document.body,
  });
  views.push(view);
  return view;
}

afterEach(() => {
  while (views.length) views.pop()?.destroy();
  document.body.replaceChildren();
});

describe('rich-text source boundary preservation', () => {
  it('retains a bold closer when replacement starts inside bold and ends outside', () => {
    const doc = 'Plain **bold** tail';
    const view = viewFor(doc);
    expect(closingSyntaxForSelection(view, doc.indexOf('bold') + 2, doc.indexOf('tail') + 2)).toBe('**');
  });

  it('retains nested closers from inner to outer', () => {
    const doc = 'Plain ***nested*** tail';
    const view = viewFor(doc);
    expect(closingSyntaxForSelection(view, doc.indexOf('nested') + 2, doc.indexOf('tail') + 2)).toBe('***');
  });

  it('does nothing when a selection stays inside formatted content', () => {
    const doc = 'Plain **bold** tail';
    const view = viewFor(doc);
    const start = doc.indexOf('bold');
    expect(closingSyntaxForSelection(view, start + 1, start + 3)).toBe('');
  });

  it('deletes the previous visible grapheme instead of a bold opener', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 8 } });

    expect(richTextEditPlan(view, 'deleteContentBackward', '')).toEqual({
      from: 5,
      to: 6,
      insert: '',
      anchor: 5,
    });
  });

  it('deletes the next visible grapheme instead of a bold closer', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 12 } });

    expect(richTextEditPlan(view, 'deleteContentForward', '')).toEqual({
      from: 14,
      to: 15,
      insert: '',
      anchor: 12,
    });
  });

  it('reopens formatting after replacing from plain text into bold text', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 3, head: 10 } });

    expect(richTextEditPlan(view, 'insertText', 'x')).toEqual({
      from: 3,
      to: 10,
      insert: 'x**',
      anchor: 4,
    });
  });

  it('prepares a crossed formatting selection before native composition starts', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 10, head: 17 } });

    expect(richTextCompositionStartPlan(view)).toEqual({
      from: 10,
      to: 17,
      insert: '**',
      anchor: 10,
    });
  });

  it('writes bold semantics to the rich clipboard payload', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 8, head: 12 } });

    expect(richTextClipboardPayload(view)).toEqual({
      text: 'bold',
      html: '<strong>bold</strong>',
    });
  });

  it('writes link destinations to the rich clipboard payload', () => {
    const view = viewFor('Visit [home](https://example.com) today');
    view.dispatch({ selection: { anchor: 7, head: 11 } });

    expect(richTextClipboardPayload(view)).toEqual({
      text: 'home',
      html: '<a href="https://example.com">home</a>',
    });
  });

  it('preserves separate marks across a mixed clipboard selection', () => {
    const view = viewFor('Plain **bold** and _italic_ tail');
    view.dispatch({ selection: { anchor: 8, head: 27 } });

    expect(richTextClipboardPayload(view)).toEqual({
      text: 'bold and italic',
      html: '<strong>bold</strong> and <em>italic</em>',
    });
  });

  it('writes selected Markdown list items as a rich list without source markers', () => {
    const doc = '- one\n- **two**';
    const view = viewFor(doc);
    view.dispatch({ selection: { anchor: doc.indexOf('one'), head: doc.length } });

    expect(richTextClipboardPayload(view)).toEqual({
      text: 'one\ntwo',
      html: '<ul><li>one</li><li><strong>two</strong></li></ul>',
    });
  });

  it('preserves heading and paragraph structure on a multi-block clipboard selection', () => {
    const doc = '# Title\n\nBody';
    const view = viewFor(doc);
    view.dispatch({ selection: { anchor: doc.indexOf('Title'), head: doc.length } });

    expect(richTextClipboardPayload(view)).toEqual({
      text: 'Title\nBody',
      html: '<h1>Title</h1><p>Body</p>',
    });
  });

  it('removes an empty wrapper when its complete visible content is deleted', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 8, head: 12 } });

    expect(richTextEditPlan(view, 'deleteContentBackward', '')).toEqual({
      from: 6,
      to: 14,
      insert: '',
      anchor: 6,
    });
  });

  it('pastes plain text without inheriting a completely selected mark', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 8, head: 12 } });

    expect(richTextEditPlan(view, 'insertFromPaste', 'x')).toEqual({
      from: 6,
      to: 14,
      insert: 'x',
      anchor: 7,
    });
  });

  it('turns pasted plain-text lines into rich-text paragraphs', () => {
    const view = viewFor('Helloworld');
    view.dispatch({ selection: { anchor: 5 } });

    expect(richTextEditPlan(view, 'insertFromPaste', 'one\ntwo')).toEqual({
      from: 5,
      to: 5,
      insert: 'one\n\ntwo',
      anchor: 13,
    });
  });

  it('inserts already-converted rich HTML Markdown without flattening it', () => {
    const view = viewFor('Before after');
    view.dispatch({ selection: { anchor: 7 } });

    expect(richTextEditPlan(view, 'insertFromHTML', '**bold**')).toEqual({
      from: 7,
      to: 7,
      insert: '**bold**',
      anchor: 15,
    });
  });

  it('closes and reopens active formatting between pasted paragraphs', () => {
    const view = viewFor('Plain **bold** tail');
    view.dispatch({ selection: { anchor: 10 } });

    expect(richTextEditPlan(view, 'insertFromPaste', 'one\ntwo')).toEqual({
      from: 10,
      to: 10,
      insert: 'one**\n\n**two',
      anchor: 22,
    });
  });

  it('closes and reopens bold around a rich paragraph split', () => {
    const view = viewFor('Plain **bold** tail');
    expect(inlineSplitSyntaxAt(view, 10)).toEqual({ close: '**', open: '**' });
  });

  it('closes and reopens a link with the same destination', () => {
    const view = viewFor('Visit [home](https://example.com) today');
    expect(inlineSplitSyntaxAt(view, 9)).toEqual({
      close: '](https://example.com)',
      open: '[',
    });
  });
});
