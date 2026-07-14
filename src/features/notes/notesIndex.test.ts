import { describe, it, expect, beforeEach, afterAll, vi } from 'vitest';

vi.mock('$lib/platform');

import { testFS } from '$lib/platform';
import { makePreview, convertTxtToMd } from './notesIndex';

beforeEach(() => {
  testFS._reset();
});

afterAll(() => {
  testFS._cleanup();
});

describe('makePreview', () => {
  it('returns short content as-is', () => {
    expect(makePreview('hello world')).toBe('hello world');
  });

  it('replaces newlines with spaces', () => {
    expect(makePreview('line one\nline two\nline three')).toBe('line one line two line three');
  });

  it('truncates at 100 characters', () => {
    const long = 'A'.repeat(150);
    const preview = makePreview(long);
    expect(preview).toHaveLength(100);
    expect(preview).toBe('A'.repeat(100));
  });

  it('returns empty string for empty content', () => {
    expect(makePreview('')).toBe('');
  });

  it('handles content exactly 100 chars', () => {
    const exact = 'B'.repeat(100);
    expect(makePreview(exact)).toBe(exact);
  });

  it('collapses CRLF to a single space (not two)', () => {
    expect(makePreview('line one\r\nline two')).toBe('line one line two');
  });

  it('collapses tabs to spaces', () => {
    expect(makePreview('col1\tcol2\tcol3')).toBe('col1 col2 col3');
  });

  it('trims leading and trailing whitespace', () => {
    expect(makePreview('   padded text   ')).toBe('padded text');
  });

  it('trims leading newlines before truncating', () => {
    expect(makePreview('\n\nactual content')).toBe('actual content');
  });

  it('truncates AFTER collapsing/trimming (100 visible chars)', () => {
    const content = 'A'.repeat(60) + '\n' + 'B'.repeat(60);
    const expected = 'A'.repeat(60) + ' ' + 'B'.repeat(39);
    expect(makePreview(content)).toBe(expected);
    expect(makePreview(content)).toHaveLength(100);
  });

  it('counts unicode by code point (chars), matching Rust .chars().take()', () => {
    const emoji = '🎉'.repeat(120);
    const preview = makePreview(emoji);
    expect([...preview]).toHaveLength(100);
    expect(preview).toBe('🎉'.repeat(100));
  });

  it('returns empty string for whitespace-only content', () => {
    expect(makePreview('   \n\t  ')).toBe('');
  });
});

describe('convertTxtToMd', () => {
  it('renames .txt to .md when no collision', async () => {
    await testFS.writeAppData('my-note.txt', 'text content');

    await convertTxtToMd(testFS);

    const files = await testFS.listAppData('.');
    expect(files).toContain('my-note.md');
    expect(files).not.toContain('my-note.txt');

    const content = await testFS.readAppData('my-note.md');
    expect(content).toBe('text content');
  });

  it('handles collision: x.txt + x.md -> x (imported).md', async () => {
    await testFS.writeAppData('notes.txt', 'txt content');
    await testFS.writeNote('notes', 'md content'); // creates notes.md

    await convertTxtToMd(testFS);

    const files = await testFS.listAppData('.');
    expect(files).not.toContain('notes.txt');
    expect(files).toContain('notes.md');
    expect(files).toContain('notes (imported).md');

    const mdContent = await testFS.readNote('notes');
    expect(mdContent).toBe('md content');

    const importedContent = await testFS.readAppData('notes (imported).md');
    expect(importedContent).toBe('txt content');
  });

  it('is a no-op when there are no .txt files', async () => {
    await testFS.writeNote('existing', 'content');

    await convertTxtToMd(testFS);

    const files = await testFS.listAppData('.');
    expect(files).toContain('existing.md');
    expect(files).toContain('.txt-migration-done');
  });

  it('writes a sentinel that short-circuits subsequent calls', async () => {
    await convertTxtToMd(testFS);
    const afterFirst = await testFS.listAppData('.');
    expect(afterFirst).toContain('.txt-migration-done');

    await testFS.writeAppData('late.txt', 'late content');
    await convertTxtToMd(testFS);
    const afterSecond = await testFS.listAppData('.');
    expect(afterSecond).toContain('late.txt');
    expect(afterSecond).not.toContain('late.md');
  });
});
