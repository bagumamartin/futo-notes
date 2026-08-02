import { describe, expect, it } from 'vitest';

import { validateTitle, validateFolderName } from './filename';
import { memoizeByString } from './ruleCache';
import { extractTags, scanTags } from './tags';

describe('memoizeByString', () => {
  it('computes once per distinct input', () => {
    let calls = 0;
    const upper = memoizeByString(4, (input: string) => {
      calls += 1;
      return input.toUpperCase();
    });

    expect(upper('a')).toBe('A');
    expect(upper('a')).toBe('A');
    expect(upper('b')).toBe('B');
    expect(calls).toBe(2);
  });

  it('evicts the oldest entry past the limit instead of growing', () => {
    let calls = 0;
    const upper = memoizeByString(2, (input: string) => {
      calls += 1;
      return input.toUpperCase();
    });

    upper('a');
    upper('b');
    upper('c'); // evicts 'a'
    expect(calls).toBe(3);
    expect(upper('b')).toBe('B'); // still cached
    expect(calls).toBe(3);
    expect(upper('a')).toBe('A'); // recomputed
    expect(calls).toBe(4);
  });
});

describe('the cached rules keep their mutable-result contract', () => {
  it('hands back a fresh array a caller may mutate', () => {
    const first = scanTags('#one #two');
    first.pop();
    expect(scanTags('#one #two')).toHaveLength(2);

    const tags = extractTags('#one #two');
    tags.push('#three');
    expect(extractTags('#one #two')).toEqual(['#one', '#two']);

    // validateFolderName appends to what validateTitle returns.
    expect(validateFolderName('CON').map((issue) => issue.kind)).toEqual(['reserved_name']);
    expect(validateTitle('CON')).toEqual([]);
  });

  it('freezes the shared value objects inside a cached result', () => {
    expect(Object.isFrozen(scanTags('#one')[0])).toBe(true);
    expect(Object.isFrozen(validateTitle('a<b')[0])).toBe(true);
  });
});
