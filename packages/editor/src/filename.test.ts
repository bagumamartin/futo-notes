// Filename rule assertions live in tests/conformance/filename.json
// (exercised by ./conformance.test.ts). This file only covers what the
// fixture can't: FORBIDDEN_CHARS_RE is a JS RegExp object built at build time
// from the wasm module's published pattern, not itself a fixture-dispatched
// function.

import { describe, it, expect } from 'vitest';
import { FORBIDDEN_CHARS_RE } from './filename';

describe('FORBIDDEN_CHARS_RE', () => {
  it('matches all expected characters', () => {
    const forbidden = '<>:"/\\|?*\x00\x1f\x7f';
    for (const char of forbidden) {
      FORBIDDEN_CHARS_RE.lastIndex = 0;
      expect(FORBIDDEN_CHARS_RE.test(char)).toBe(true);
    }
  });

  it('does not match normal characters', () => {
    FORBIDDEN_CHARS_RE.lastIndex = 0;
    expect(FORBIDDEN_CHARS_RE.test('abc')).toBe(false);
  });
});
