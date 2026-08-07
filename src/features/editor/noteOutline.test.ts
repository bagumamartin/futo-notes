import { describe, expect, it } from 'vitest';

import { noteStats, parseOutline } from './noteOutline';

describe('parseOutline', () => {
  it('returns every ATX heading with its level and line', () => {
    const outline = parseOutline('# Top\n\ntext\n\n### Deep\n## Mid\n');
    expect(outline).toEqual([
      { level: 1, text: 'Top', line: 0 },
      { level: 3, text: 'Deep', line: 4 },
      { level: 2, text: 'Mid', line: 5 },
    ]);
  });

  it('strips closing hashes', () => {
    expect(parseOutline('## Section ##')[0]).toEqual({ level: 2, text: 'Section', line: 0 });
  });

  it('ignores headings inside fenced code — a shell comment is not a section', () => {
    const outline = parseOutline('# Real\n\n```sh\n# not a heading\n```\n\n## Also real\n');
    expect(outline.map((entry) => entry.text)).toEqual(['Real', 'Also real']);
  });

  it('handles a tilde fence and an unterminated fence', () => {
    expect(parseOutline('~~~\n# hidden\n~~~\n# shown').map((e) => e.text)).toEqual(['shown']);
    expect(parseOutline('```\n# hidden\n# still hidden')).toEqual([]);
  });

  it('rejects a hash without a space and an empty heading', () => {
    expect(parseOutline('#nospace\n#   \n####### seven')).toEqual([]);
  });
});

describe('noteStats', () => {
  it('counts words and characters', () => {
    expect(noteStats('one two three')).toEqual({
      words: 3,
      characters: 13,
      readingMinutes: 1,
    });
  });

  it('reports zero reading time for an empty note', () => {
    expect(noteStats('   ')).toEqual({ words: 0, characters: 3, readingMinutes: 0 });
  });

  it('rounds reading time at 220 words per minute', () => {
    expect(noteStats('word '.repeat(660)).readingMinutes).toBe(3);
  });
});
