// @vitest-environment jsdom

import { describe, it, expect, afterEach } from 'vitest';
import {
  resolveTheme,
  applyThemePreference,
  applyResolvedTheme,
  applyCachedThemePreference,
  readCachedThemePreference,
} from './theme';

const originalMatchMedia = window.matchMedia;

afterEach(() => {
  delete document.documentElement.dataset.theme;
  document.documentElement.style.colorScheme = '';
  localStorage.clear();
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    writable: true,
    value: originalMatchMedia,
  });
});

describe('resolveTheme', () => {
  it('returns dark for dark preference', () => {
    expect(resolveTheme('dark')).toBe('dark');
  });

  it('returns light for light preference', () => {
    expect(resolveTheme('light')).toBe('light');
  });

  it('returns a value for auto preference', () => {
    expect(['dark', 'light']).toContain(resolveTheme('auto'));
  });
});

describe('applyResolvedTheme', () => {
  it('sets data-theme and colorScheme on the document element', () => {
    applyResolvedTheme('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(document.documentElement.style.colorScheme).toBe('dark');
  });
});

describe('applyThemePreference', () => {
  it('uses systemThemeOverride when preference is auto', async () => {
    const result = await applyThemePreference('auto', 'dark');
    expect(result).toBe('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(readCachedThemePreference()).toBe('auto');
  });

  it('ignores systemThemeOverride when preference is explicit', async () => {
    const result = await applyThemePreference('light', 'dark');
    expect(result).toBe('light');
    expect(document.documentElement.dataset.theme).toBe('light');
    expect(readCachedThemePreference()).toBe('light');
  });

  it('falls back to resolveTheme when no override provided', async () => {
    const result = await applyThemePreference('auto');
    expect(['dark', 'light']).toContain(result);
  });
});

describe('applyCachedThemePreference', () => {
  it('applies an explicit cached preference synchronously', () => {
    localStorage.setItem('futo-theme', 'dark');

    expect(applyCachedThemePreference()).toBe('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
    expect(document.documentElement.style.colorScheme).toBe('dark');
  });

  it('re-resolves auto cached preference from matchMedia', () => {
    Object.defineProperty(window, 'matchMedia', {
      configurable: true,
      value: () => ({ matches: true }),
    });
    localStorage.setItem('futo-theme', 'auto');

    expect(applyCachedThemePreference()).toBe('dark');
    expect(document.documentElement.dataset.theme).toBe('dark');
  });

  it('ignores invalid cached preferences', () => {
    localStorage.setItem('futo-theme', 'blue');

    expect(applyCachedThemePreference()).toBeNull();
    expect(document.documentElement.dataset.theme).toBeUndefined();
  });
});
