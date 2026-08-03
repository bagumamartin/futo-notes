import assert from 'node:assert/strict';
import { describe, it } from 'vitest';
import { createHostContentEcho } from './hostContentEcho';

// The embed must forward every genuine user edit to the native host and must not
// forward the editor's own replay of content the host just pushed. CodeMirror
// replays a host push synchronously as a change event; the TipTap editor mounts a
// fresh EditorState instead and never replays one. A suppression rule that
// assumes the replay always arrives silently eats the user's first real edit on
// the editor that does not replay — the note is then never saved.
describe('host content echo suppression', () => {
  it('suppresses a replay of the content the host just pushed', () => {
    const echo = createHostContentEcho();

    echo.recordHostContent('Pushed by host.\n');

    assert.equal(echo.isEcho('Pushed by host.\n'), true);
  });

  it('forwards the first user edit when the editor never replays the host push', () => {
    const echo = createHostContentEcho();

    echo.recordHostContent('Intro paragraph.\n\n- [ ] Toggle me\n');

    assert.equal(echo.isEcho('Intro paragraph.\n\n- [x] Toggle me\n'), false);
  });

  it('forwards a user edit made after a replay was already consumed', () => {
    const echo = createHostContentEcho();

    echo.recordHostContent('Pushed by host.\n');
    echo.isEcho('Pushed by host.\n');

    assert.equal(echo.isEcho('Pushed by host and edited.\n'), false);
  });

  it('forwards an edit that restores the host content after a later push', () => {
    const echo = createHostContentEcho();

    echo.recordHostContent('First push.\n');
    echo.isEcho('First push.\n');
    echo.recordHostContent('Second push.\n');
    echo.isEcho('Second push.\n');

    assert.equal(echo.isEcho('Second push edited.\n'), false);
  });
});
