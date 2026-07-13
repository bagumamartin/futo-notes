import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

import { describe, expect, it } from 'vitest';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OPERATIONAL_MANIFESTS = ['.gitlab-ci.yml', 'justfile', 'package.json'];
const PLAIN_NODE_TYPESCRIPT = /\bnode\s+(?:"[^"\n]*\.ts"|'[^'\n]*\.ts'|\S+\.ts)\b/g;

describe('TypeScript script runtimes', () => {
  it('does not invoke TypeScript entrypoints with plain Node', () => {
    const invalidInvocations = OPERATIONAL_MANIFESTS.flatMap((relativePath) => {
      const contents = readFileSync(join(ROOT, relativePath), 'utf8');
      return [...contents.matchAll(PLAIN_NODE_TYPESCRIPT)].map(
        (match) => `${relativePath}: ${match[0]}`,
      );
    });

    expect(invalidInvocations).toEqual([]);
  });
});
