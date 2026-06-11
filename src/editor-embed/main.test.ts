// @vitest-environment jsdom
//
// Regression: MarkdownEditor suppresses the onchange echo of programmatic
// setContent(), so the embed must NOT keep its own "swallow the next change"
// flag — that flag was never consumed by the (now-suppressed) echo and ate the
// user's FIRST real edit after every note load instead, silently dropping
// single-edit sessions on native iOS/Android.
import { describe, it, expect, beforeAll } from 'vitest';
import { EditorView } from '@codemirror/view';
import type { FutoEditorOutboundMessage } from '@futo-notes/editor';

const posts: FutoEditorOutboundMessage[] = [];

function flushFrames(n = 3): Promise<void> {
  return new Promise(resolve => {
    const step = (left: number) =>
      left <= 0 ? resolve() : requestAnimationFrame(() => step(left - 1));
    step(n);
  });
}

function changePosts(): FutoEditorOutboundMessage[] {
  return posts.filter(m => m.type === 'change');
}

beforeAll(async () => {
  document.body.innerHTML = '<div id="editor"></div>';
  // Android-style host: JSON-string payloads into window.futoBridge.
  (window as unknown as { futoBridge: { postMessage(json: string): void } }).futoBridge = {
    postMessage: (json: string) => posts.push(JSON.parse(json)),
  };
  await import('./main');
  await flushFrames();
});

describe('editor-embed bridge', () => {
  it('signals ready', () => {
    expect(posts.some(m => m.type === 'ready')).toBe(true);
  });

  it('does not post a change echo for a programmatic setContent', async () => {
    window.FutoEditor!.setContent('loaded note body');
    await flushFrames();
    expect(changePosts()).toEqual([]);
    expect(window.FutoEditor!.getContent()).toBe('loaded note body');
  });

  it('posts the FIRST user edit after a programmatic load', async () => {
    const view = EditorView.findFromDOM(
      document.querySelector('.cm-editor') as HTMLElement
    );
    expect(view).not.toBeNull();
    // Simulate a user edit: a doc change dispatched outside setContent().
    view!.dispatch({
      changes: { from: view!.state.doc.length, insert: ' plus user edit' },
    });
    await flushFrames();
    const changes = changePosts();
    expect(changes).toHaveLength(1);
    expect(changes[0]).toMatchObject({
      type: 'change',
      content: 'loaded note body plus user edit',
    });
  });
});
