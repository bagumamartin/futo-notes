// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import FolderPickerModal from './FolderPickerModal.svelte';
import { refreshEmptyFolders } from './emptyFolders.svelte';

const fsState = vi.hoisted(() => ({ folders: [] as { path: string }[] }));
vi.mock('$lib/platform', async (importOriginal) => {
  const platform = await importOriginal<typeof import('$lib/platform')>();
  return {
    ...platform,
    getFS: () => ({ listFolders: async () => fsState.folders }),
  };
});

describe('FolderPickerModal', () => {
  let target: HTMLDivElement;
  let app: ReturnType<typeof mount> | null = null;

  beforeEach(() => {
    target = document.createElement('div');
    document.body.appendChild(target);
  });

  afterEach(async () => {
    if (app) {
      unmount(app);
      app = null;
    }
    target.remove();
    fsState.folders = [];
    await refreshEmptyFolders([]);
  });

  it('lists folders that contain no notes', async () => {
    fsState.folders = [{ path: 'Empty' }, { path: 'Empty/Nested' }];
    await refreshEmptyFolders([]);

    app = mount(FolderPickerModal, {
      target,
      props: {
        notes: [],
        onpick: () => {},
        oncancel: () => {},
      },
    });
    flushSync();

    expect(document.querySelector('[data-folder-path="Empty"]')).toBeTruthy();
    expect(document.querySelector('[data-folder-path="Empty/Nested"]')).toBeTruthy();
  });
});
