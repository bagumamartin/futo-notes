// The write/check driver shared by the three native-contract generators —
// gen-bridge-spec.ts, gen-title-spec.ts, gen-toolbar-spec.ts. Each of those
// owns its manifest and its Swift/Kotlin renderers; this owns the one thing
// all three do with the result: write the file, or fail the CI gate when the
// committed copy has drifted from the manifest.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export interface GeneratedSpecTarget {
  /** Repo-relative path of the generated file. */
  rel: string;
  render: () => string;
}

/**
 * Write every target, or under `--check` fail (exit 1) on the first that has
 * drifted. `source` is the manifest the message points a reader at and
 * `recipe` the `just` recipe that regenerates it.
 */
export function emitGeneratedSpecs(
  targets: readonly GeneratedSpecTarget[],
  source: string,
  recipe: string,
): void {
  const mode = process.argv.includes('--check') ? 'check' : 'write';
  let stale = false;

  for (const target of targets) {
    const abs = path.join(ROOT, target.rel);
    const next = target.render();
    const current = fs.existsSync(abs) ? fs.readFileSync(abs, 'utf8') : null;
    if (current === next) {
      console.log(`${target.rel}: up to date`);
      continue;
    }
    if (mode === 'check') {
      console.error(`${target.rel} is STALE vs ${source} — run \`just ${recipe}\` and commit.`);
      stale = true;
    } else {
      fs.mkdirSync(path.dirname(abs), { recursive: true });
      fs.writeFileSync(abs, next);
      console.log(`${target.rel}: written`);
    }
  }

  if (stale) process.exit(1);
}

/** `s` as a Swift string literal. */
export function swiftString(s: string): string {
  return `"${s.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
}
