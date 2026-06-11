// @vitest-environment jsdom
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { mount, tick, unmount } from 'svelte';
import TabsStrip from './TabsStrip.svelte';
import { tabsStore } from '$lib/tabsStore.svelte';
import { APP_CONTEXT_KEY, createAppContext, type AppContext } from '$lib/appContext.svelte';
import type { NotePreview } from '../types';
import {
  _replaceTestNoteForBench,
  _replaceTestNotesForBench,
  getAllNotes,
} from '$lib/notes.svelte';

describe('TabsStrip', () => {
  let target: HTMLDivElement;
  // svelte `mount` returns the component's exports; we don't need them
  // here — just keep a handle so afterEach can unmount.
  let app: ReturnType<typeof mount> | null = null;

  function note(id: string, title: string): NotePreview {
    return { id, title, preview: '', modificationTime: Date.now(), tags: [] };
  }

  function mountStrip(appCtx = createAppContext()): HTMLElement {
    app = mount(TabsStrip, {
      target,
      context: new Map([[APP_CONTEXT_KEY, appCtx]]),
    });
    return target.querySelector('.tabs-strip') as HTMLElement;
  }

  beforeEach(() => {
    tabsStore.__resetForTests();
    target = document.createElement('div');
    document.body.appendChild(target);
  });

  afterEach(() => {
    if (app) {
      unmount(app);
      app = null;
    }
    target.remove();
    _replaceTestNotesForBench([]);
    document.documentElement.style.removeProperty('--macos-titlebar-inset');
    document.documentElement.style.removeProperty('--macos-traffic-lights-width');
  });

  it('clicking the "+" button creates a new tab', () => {
    mountStrip();
    expect(tabsStore.tabs.length).toBe(1);

    const newBtn = target.querySelector('.tab-new-btn') as HTMLButtonElement;
    expect(newBtn).not.toBeNull();

    newBtn.click();
    expect(tabsStore.tabs.length).toBe(2);
  });

  it('strip is a Tauri drag region so the user can drag the window from its empty area', () => {
    // The strip lives at viewport y=0 on Mac (no more drag overlay
    // pushing tabs down). To keep window-drag possible, the strip
    // itself carries `data-tauri-drag-region`; per Tauri's docs the
    // attribute applies only to the element it's on, so child buttons
    // (tab pills, "+") still receive clicks normally. Removing this
    // would either kill window-drag from the tab band or, if a wrapper
    // overlay were re-introduced, re-break the click target.
    const strip = mountStrip();
    expect(strip).not.toBeNull();
    expect(strip.hasAttribute('data-tauri-drag-region')).toBe(true);
  });

  it('renders and refreshes note titles through the notes lookup cache', async () => {
    const appCtx: AppContext = createAppContext();
    const original = note('note-a', 'Original');
    _replaceTestNotesForBench([original]);
    appCtx.notes = getAllNotes();
    tabsStore.openNote('note-a', 'current');

    mountStrip(appCtx);
    const titleEl = target.querySelector('.tab-title') as HTMLSpanElement;
    expect(titleEl.textContent).toBe('Original');

    _replaceTestNoteForBench(0, { ...original, title: 'Updated' });
    appCtx.notes = getAllNotes();
    await tick();

    expect(titleEl.textContent).toBe('Updated');
  });
});
