import { describe, expect, it } from 'vitest';

import { COURSE_VERSION, LEG_ORDER } from './courseContract.mjs';

describe('desktop obstacle-course contract', () => {
  it('measures launch through the first visibly painted character before warmed-up legs', () => {
    expect(COURSE_VERSION).toBe(2);
    expect(LEG_ORDER).toEqual([
      'cold-start',
      'jot-first-character',
      'open-monster',
      'typing-monster',
      'note-switching',
      'list-scroll',
      'search-engine',
      'search-ui',
      'typing-under-search-load',
    ]);
  });
});
