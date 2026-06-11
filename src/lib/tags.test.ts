import { describe, expect, it } from 'vitest';
import type { NotePreview } from '../types';
import { getAllTagNamesIfNeeded } from './tags';

function note(id: string, tags: string[]): NotePreview {
  return { id, title: id, preview: '', modificationTime: 1, tags };
}

describe('tag helpers', () => {
  it('returns sorted autocomplete tag names when needed', () => {
    const tags = getAllTagNamesIfNeeded([
      note('a', ['#Work', '#home']),
      note('b', ['#work', '#Idea']),
    ], true);

    expect(tags).toEqual(['home', 'Idea', 'Work']);
  });

  it('does not inspect notes when autocomplete tag names are not needed', () => {
    const hostileNotes = new Proxy([] as NotePreview[], {
      get() {
        throw new Error('notes should not be read');
      },
    });

    expect(getAllTagNamesIfNeeded(hostileNotes, false)).toEqual([]);
  });
});
