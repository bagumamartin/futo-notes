// Wikilink rules — conformance test (TypeScript side).
//
// Reads tests/conformance/wikilinks.json (also read by
// crates/futo-notes-model/tests/conformance.rs) and asserts the TS wrapper
// (./wikilinks.ts) reproduces every `expected` output. A rule that drifts in
// either language fails here or there.
//
// `findWikilinks` returns UTF-16 offsets into the JS string, which have no
// cross-language-stable representation (the Rust side carries byte offsets —
// see wikilinks.rs's WikilinkOccurrence doc comment), so its position/shape
// behavior is pinned directly below instead of through the fixture.

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

import {
  noteIdLeaf,
  shortestUniqueSuffix,
  resolveWikilink,
  findWikilinks,
  rewriteWikilinks,
} from './wikilinks';

const CONFORMANCE_DIR = join(dirname(fileURLToPath(import.meta.url)), '../../../tests/conformance');

// Dispatch a language-neutral op name → the actual TS computation.
const OPS: Record<string, (input: unknown) => unknown> = {
  noteIdLeaf: (i) => noteIdLeaf(i as string),
  resolveWikilink: (i) => {
    const { target, allIds } = i as { target: string; allIds: string[] };
    return resolveWikilink(target, allIds);
  },
  shortestUniqueSuffix: (i) => {
    const { targetId, allIds } = i as { targetId: string; allIds: string[] };
    return shortestUniqueSuffix(targetId, allIds);
  },
  rewriteWikilinks: (i) => {
    const { text, oldId, newId, allIds } = i as {
      text: string;
      oldId: string;
      newId: string;
      allIds: string[];
    };
    return rewriteWikilinks(text, oldId, newId, allIds);
  },
};

interface Case {
  input: unknown;
  expected: unknown;
}
interface Group {
  op: string;
  fn: string;
  cases: Case[];
}
interface Fixture {
  description: string;
  groups: Group[];
}

const fixture: Fixture = JSON.parse(
  readFileSync(join(CONFORMANCE_DIR, 'wikilinks.json'), 'utf8'),
) as Fixture;

describe(`conformance: wikilinks (${fixture.description})`, () => {
  for (const group of fixture.groups) {
    const op = OPS[group.op];
    it(`has a dispatcher for op "${group.op}"`, () => {
      expect(op, `missing OPS entry for ${group.op}`).toBeTypeOf('function');
    });
    if (!op) continue;
    for (const [i, c] of group.cases.entries()) {
      it(`${group.op}[${i}] ${JSON.stringify(c.input)?.slice(0, 60)}`, () => {
        expect(op(c.input)).toEqual(c.expected);
      });
    }
  }
});

describe('findWikilinks', () => {
  it('finds simple wikilinks', () => {
    const text = 'see [[foo]] and [[bar]] for more.';
    const occ = findWikilinks(text);
    expect(occ).toHaveLength(2);
    expect(occ[0].target).toBe('foo');
    expect(occ[1].target).toBe('bar');
    expect(text.slice(occ[0].start, occ[0].end)).toBe('[[foo]]');
  });

  it('handles full-path targets', () => {
    const text = 'check [[Specs/folder-support]] please';
    const occ = findWikilinks(text);
    expect(occ).toHaveLength(1);
    expect(occ[0].target).toBe('Specs/folder-support');
  });

  it('returns empty for no wikilinks', () => {
    expect(findWikilinks('plain text only')).toEqual([]);
  });
});
