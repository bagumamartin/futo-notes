import { describe, expect, it } from 'vitest';

import { isIgnorableConsoleError } from './checkDoc.ts';
import { toFailure } from './clusters.ts';

describe('toFailure', () => {
  // The first full sweep filed 18 documents under "timeout" whose real detail
  // was a hard `RangeError` from CM6 — the most interesting product finding of
  // the run, hidden behind a performance-sounding label.
  it('files a rejected page.evaluate as an exception, not a timeout', () => {
    const failure = toFailure(
      'hash',
      'body',
      'page.evaluate: RangeError: Decorations that replace line breaks may not be specified via plugins\n    at Object.point (http://localhost:5282/x.js:1:2)',
    );
    expect(failure.check).toBe('exception');
    expect(failure.signature).toContain('RangeError');
    expect(failure.signature).not.toContain('page.evaluate');
  });

  it('files a real timeout as a timeout', () => {
    const failure = toFailure('hash', 'body', 'timed out after 45000ms: doc hash');
    expect(failure.check).toBe('timeout');
    expect(failure.signature).toBe('doc exceeded the per-document budget');
  });

  it('clusters the same in-page error across documents', () => {
    const a = toFailure('a', 'x', 'page.evaluate: RangeError: bad position 12 in doc of length 90');
    const b = toFailure(
      'b',
      'y',
      'page.evaluate: RangeError: bad position 7841 in doc of length 9',
    );
    expect(a.signature).toBe(b.signature);
  });

  it('bounds what it copies out of the body', () => {
    const failure = toFailure('hash', 'z'.repeat(10_000), 'boom');
    expect(failure.excerpt.length).toBeLessThanOrEqual(200);
    expect(failure.detail.length).toBeLessThanOrEqual(400);
  });
});

describe('isIgnorableConsoleError', () => {
  it('drops dev-server and favicon noise that no document caused', () => {
    expect(isIgnorableConsoleError('[vite] connecting...')).toBe(true);
    expect(isIgnorableConsoleError('Failed to load resource: /favicon.ico')).toBe(true);
  });

  it('keeps anything that could be the editor failing', () => {
    expect(isIgnorableConsoleError('RangeError: Decorations that replace line breaks')).toBe(false);
    expect(isIgnorableConsoleError('Uncaught TypeError: x is not a function')).toBe(false);
  });
});
