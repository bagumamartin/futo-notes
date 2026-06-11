import { describe, expect, it } from 'vitest';
import { titleForTab } from './tabTitles';

describe('titleForTab', () => {
  it('labels home and new-note tabs without looking up notes', () => {
    const lookup = () => {
      throw new Error('lookup should not be called');
    };

    expect(titleForTab({ noteId: null }, lookup)).toBe('Home');
    expect(titleForTab({ noteId: 'new' }, lookup)).toBe('New note');
  });

  it('uses the leaf of a looked-up note title', () => {
    expect(titleForTab({ noteId: 'folder/note-a' }, () => ({ title: 'Folder/Note A' }))).toBe(
      'Note A',
    );
  });

  it('falls back to the note id leaf when the note is missing', () => {
    expect(titleForTab({ noteId: 'Archive/old-note' }, () => undefined)).toBe('old-note');
  });
});
