// @vitest-environment jsdom
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { mount, unmount, flushSync } from 'svelte';
import SidebarImageView from './SidebarImageView.svelte';

const DAY_MS = 24 * 60 * 60 * 1000;

vi.mock('$features/images/imageFiles', () => ({
  listImageFiles: async () => [
    { filename: 'photo.png', size: 2048, mtime: Date.now() - 3 * DAY_MS },
  ],
  deleteImage: async () => {},
  getImageWebPath: async () => 'blob:test-image',
}));

describe('SidebarImageView size + date metadata', () => {
  let target: HTMLDivElement;
  let app: ReturnType<typeof mount> | null = null;

  beforeEach(() => {
    target = document.createElement('div');
    document.body.appendChild(target);
  });

  afterEach(() => {
    if (app) {
      unmount(app);
      app = null;
    }
    target.remove();
  });

  it('shows a compact size · date line on each grid row', async () => {
    app = mount(SidebarImageView, { target, props: {} });
    flushSync();

    await vi.waitFor(() => {
      expect(target.querySelector('.sidebar-image-thumb-meta')).toBeTruthy();
    });
    expect(target.querySelector('.sidebar-image-thumb-label')?.textContent).toBe('photo.png');
    expect(target.querySelector('.sidebar-image-thumb-meta')?.textContent).toBe('2.0 KB · 3d ago');
  });

  it('shows name, size, and date in the detail view', async () => {
    app = mount(SidebarImageView, { target, props: {} });
    flushSync();

    await vi.waitFor(() => {
      expect(target.querySelector('.sidebar-image-thumb-btn')).toBeTruthy();
    });
    (target.querySelector('.sidebar-image-thumb-btn') as HTMLElement).click();
    flushSync();

    expect(target.querySelector('.sidebar-image-info-name')?.textContent).toBe('photo.png');
    expect(target.querySelector('.sidebar-image-info-size')?.textContent).toBe('2.0 KB · 3d ago');
  });

  it('always portals the menu backdrop to document.body', async () => {
    app = mount(SidebarImageView, {
      target,
    });
    flushSync();

    await vi.waitFor(() => {
      expect(target.querySelector('.sidebar-image-thumb-btn')).toBeTruthy();
    });
    (target.querySelector('.sidebar-image-thumb-btn') as HTMLElement).click();
    flushSync();
    (target.querySelector('.sidebar-image-menu-btn') as HTMLElement).click();
    flushSync();

    const backdrop = document.body.querySelector('.sidebar-image-menu-backdrop');
    expect(backdrop?.parentElement).toBe(document.body);
    expect(backdrop?.classList.contains('sidebar-image-menu-backdrop-portal')).toBe(true);
    expect(target.querySelector('.sidebar-image-menu-backdrop')).toBeNull();

    (backdrop as HTMLElement).click();
    flushSync();
    await vi.waitFor(() => {
      expect(target.querySelector('.sidebar-image-menu')).toBeNull();
      expect(document.body.querySelector('.sidebar-image-menu-backdrop')).toBeNull();
    });
  });

  it('never leaves the backdrop inside the transformed drawer', async () => {
    app = mount(SidebarImageView, { target, props: {} });
    flushSync();

    await vi.waitFor(() => {
      expect(target.querySelector('.sidebar-image-thumb-btn')).toBeTruthy();
    });
    (target.querySelector('.sidebar-image-thumb-btn') as HTMLElement).click();
    flushSync();
    (target.querySelector('.sidebar-image-menu-btn') as HTMLElement).click();
    flushSync();

    // The drawer is a transformed containing block in every layout, so a
    // backdrop left inside it cannot cover the window (position: fixed).
    expect(target.querySelector('.sidebar-image-menu-backdrop')).toBeNull();
    const backdrop = document.body.querySelector('.sidebar-image-menu-backdrop');
    expect(backdrop?.classList.contains('sidebar-image-menu-backdrop-portal')).toBe(true);
  });
});
