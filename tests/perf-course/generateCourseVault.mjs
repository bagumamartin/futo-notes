// Deterministic "obstacle course" vault generator for the desktop performance
// harness. Same seed + note count => byte-identical vault (content AND mtimes),
// so perf runs across regenerations measure the app, not the fixture.
//
// Pure core / imperative shell: `planCourseVault` computes the complete file
// plan (ids, bodies, mtimes, manifest) with no I/O; `writeCourseVault` puts
// that plan on disk. The CLI at the bottom wires the two together.
//
// Usage: node tests/perf-course/generateCourseVault.mjs --out <dir> [--seed 1] [--notes 5000]

import { Buffer } from 'node:buffer';
import { mkdirSync, writeFileSync, utimesSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';

// ── Fixed inputs (part of the deterministic contract) ──

// All mtimes spread backwards from this fixed epoch (note i is i minutes
// older), never from the wall clock, so the app's `modified desc, id asc`
// note order is identical on every regeneration.
export const BASE_MTIME_MS = Date.UTC(2026, 0, 1, 0, 0, 0);

// Specials exist at these ids in every generated vault, whatever the seed.
export const SPECIAL_IDS = {
  monster: 'monster',
  hugeTable: 'huge-table',
  manyLinks: 'many-links',
};

// Planted search tokens. None of these strings may appear in WORDS, TAG_POOL,
// or generated slugs — the manifest's expected counts must be exact.
export const PLANTED_TOKENS = {
  rare: 'zyzzogeton',
  mid: 'perfmid',
  common: 'checklist',
};

// Fixed word corpus for slugs, prose, and table cells.
const WORDS = [
  'anchor',
  'annual',
  'apple',
  'archive',
  'atlas',
  'autumn',
  'backup',
  'badge',
  'balance',
  'basil',
  'beacon',
  'bicycle',
  'binder',
  'birch',
  'blanket',
  'border',
  'bottle',
  'branch',
  'breeze',
  'bridge',
  'budget',
  'button',
  'cabin',
  'cable',
  'camera',
  'candle',
  'canvas',
  'canyon',
  'carbon',
  'cedar',
  'cellar',
  'charter',
  'cinder',
  'circle',
  'citrus',
  'clover',
  'cobalt',
  'coffee',
  'compass',
  'copper',
  'coral',
  'corner',
  'cotton',
  'course',
  'crayon',
  'cricket',
  'crystal',
  'current',
  'cursor',
  'dagger',
  'dairy',
  'debate',
  'decade',
  'delta',
  'desert',
  'diagram',
  'dial',
  'diesel',
  'dinner',
  'docket',
  'dollar',
  'domain',
  'donor',
  'drawer',
  'drift',
  'eagle',
  'editor',
  'ember',
  'engine',
  'estate',
  'fabric',
  'falcon',
  'feather',
  'fennel',
  'ferry',
  'fiber',
  'field',
  'figure',
  'filter',
  'flame',
  'flannel',
  'fleet',
  'flint',
  'forest',
  'fossil',
  'fountain',
  'framework',
  'frost',
  'galaxy',
  'garden',
  'garnet',
  'gateway',
  'ginger',
  'glacier',
  'granite',
  'gravel',
  'grove',
  'guitar',
  'hammer',
  'harbor',
  'harvest',
  'hazel',
  'helmet',
  'hollow',
  'hunter',
  'index',
  'indigo',
  'ingot',
  'inlet',
  'island',
  'jacket',
  'jasper',
  'jigsaw',
  'journal',
  'jungle',
  'juniper',
  'kernel',
  'kettle',
  'kiosk',
  'ladder',
  'lagoon',
  'lantern',
  'ledger',
  'lemon',
  'lentil',
  'linen',
  'lobby',
  'locker',
  'lumber',
  'magnet',
  'mantle',
  'maple',
  'marble',
  'market',
  'meadow',
  'melon',
  'mentor',
  'meridian',
  'mineral',
  'mirror',
  'module',
  'monsoon',
  'mosaic',
  'motor',
  'mustard',
  'nectar',
  'nickel',
  'noodle',
  'north',
  'notion',
  'nugget',
  'oasis',
  'ocean',
  'onion',
  'orbit',
  'orchard',
  'osprey',
  'outline',
  'oxide',
  'paddle',
  'palace',
  'pantry',
  'parcel',
  'pastel',
  'patina',
  'pebble',
  'pepper',
  'pillar',
  'pilot',
  'pioneer',
  'planet',
  'plaster',
  'plateau',
  'pocket',
  'poplar',
  'portal',
  'prairie',
  'prism',
  'pulley',
  'quartz',
  'quiver',
  'raccoon',
  'radish',
  'rafter',
  'ranger',
  'raven',
  'record',
  'reef',
  'ribbon',
  'ridge',
  'river',
  'rocket',
  'saddle',
  'saffron',
  'sailor',
  'salmon',
  'sandal',
  'sapphire',
  'satchel',
  'scout',
  'sensor',
  'shadow',
  'shelter',
  'signal',
  'silver',
  'sketch',
  'slate',
  'socket',
  'sonnet',
  'sparrow',
  'spice',
  'spiral',
  'spruce',
  'stable',
  'statue',
  'stereo',
  'summit',
  'sundial',
  'tackle',
  'tandem',
  'tangent',
  'tavern',
  'temple',
  'terrace',
  'thicket',
  'thistle',
  'timber',
  'toffee',
  'tonic',
  'topaz',
  'trellis',
  'tripod',
  'trolley',
  'trumpet',
  'tulip',
  'tundra',
  'turbine',
  'valley',
  'velvet',
  'vessel',
  'violet',
  'wagon',
  'walnut',
  'wander',
  'weather',
  'willow',
  'window',
  'winter',
  'wonder',
  'yarrow',
  'yonder',
  'zephyr',
];

// Canonical (lowercase) tag names for header tag blocks.
const TAG_POOL = [
  'alpha',
  'archive_2025',
  'daily',
  'draft',
  'family',
  'finance',
  'garden-log',
  'health',
  'home',
  'ideas',
  'inbox',
  'journal',
  'meeting',
  'project-atlas',
  'project-beacon',
  'reading',
  'recipes',
  'reference',
  'review',
  'shopping',
  'someday',
  'travel',
  'urgent',
  'work',
  'workout',
];

// ── Seeded PRNG (mulberry32) and sampling helpers ──

export function mulberry32(seed) {
  let state = seed >>> 0;
  return function next() {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function randomInt(rng, min, max) {
  return min + Math.floor(rng() * (max - min + 1));
}

function pick(rng, items) {
  return items[Math.floor(rng() * items.length)];
}

// Deterministic sample of `count` distinct indices from [0, total).
function sampleIndices(rng, total, count) {
  const indices = Array.from({ length: total }, (_, i) => i);
  for (let i = indices.length - 1; i > 0; i--) {
    const j = Math.floor(rng() * (i + 1));
    [indices[i], indices[j]] = [indices[j], indices[i]];
  }
  return new Set(indices.slice(0, Math.min(count, total)));
}

// ── Pure content builders ──

function sentence(rng, wordCount) {
  const words = [];
  for (let i = 0; i < wordCount; i++) words.push(pick(rng, WORDS));
  words[0] = words[0][0].toUpperCase() + words[0].slice(1);
  return `${words.join(' ')}.`;
}

function paragraph(rng) {
  const sentences = [];
  const count = randomInt(rng, 2, 5);
  for (let i = 0; i < count; i++) sentences.push(sentence(rng, randomInt(rng, 8, 18)));
  return sentences.join(' ');
}

function headingBlock(rng) {
  const level = '#'.repeat(randomInt(rng, 1, 3));
  return `${level} ${sentence(rng, randomInt(rng, 2, 5)).slice(0, -1)}`;
}

function listBlock(rng) {
  const style = randomInt(rng, 0, 2);
  const lines = [];
  const count = randomInt(rng, 3, 8);
  for (let i = 0; i < count; i++) {
    const text = sentence(rng, randomInt(rng, 3, 9));
    if (style === 0) lines.push(`- ${text}`);
    else if (style === 1) lines.push(`${i + 1}. ${text}`);
    else lines.push(`- [${rng() < 0.4 ? 'x' : ' '}] ${text}`);
  }
  return lines.join('\n');
}

function codeBlock(rng) {
  const lines = ['```js'];
  const count = randomInt(rng, 3, 10);
  for (let i = 0; i < count; i++) {
    lines.push(`const ${pick(rng, WORDS)} = ${pick(rng, WORDS)}(${randomInt(rng, 0, 99)});`);
  }
  lines.push('```');
  return lines.join('\n');
}

function tableBlock(rng, rows, columns) {
  const header = Array.from({ length: columns }, () => pick(rng, WORDS));
  const lines = [`| ${header.join(' | ')} |`, `| ${header.map(() => '---').join(' | ')} |`];
  for (let r = 0; r < rows; r++) {
    const cells = Array.from(
      { length: columns },
      () => `${pick(rng, WORDS)} ${randomInt(rng, 0, 9999)}`,
    );
    lines.push(`| ${cells.join(' | ')} |`);
  }
  return lines.join('\n');
}

function wikilinkParagraph(rng, linkTitles) {
  const links = [];
  const count = randomInt(rng, 1, 3);
  for (let i = 0; i < count; i++) links.push(`[[${pick(rng, linkTitles)}]]`);
  return `${sentence(rng, randomInt(rng, 4, 9))} See ${links.join(' and ')} for ${pick(rng, WORDS)} ${pick(rng, WORDS)}.`;
}

function tagBlock(rng) {
  const lines = [];
  const lineCount = randomInt(rng, 1, 2);
  for (let i = 0; i < lineCount; i++) {
    const tagCount = randomInt(rng, 1, 4);
    const tags = new Set();
    while (tags.size < tagCount) tags.add(pick(rng, TAG_POOL));
    lines.push([...tags].map((tag) => `#${tag}`).join(' '));
  }
  return lines.join('\n');
}

// Mixed-markdown body of at least `targetBytes`. `linkTitles` non-empty
// enables occasional wikilink paragraphs.
function noteBody(rng, targetBytes, linkTitles) {
  const blocks = [];
  let bytes = 0;
  while (bytes < targetBytes) {
    const roll = rng();
    let block;
    if (roll < 0.12) block = headingBlock(rng);
    else if (roll < 0.55) block = paragraph(rng);
    else if (roll < 0.72) block = listBlock(rng);
    else if (roll < 0.8) block = codeBlock(rng);
    else if (roll < 0.87) block = tableBlock(rng, randomInt(rng, 3, 6), randomInt(rng, 3, 4));
    else if (linkTitles.length > 0) block = wikilinkParagraph(rng, linkTitles);
    else block = paragraph(rng);
    blocks.push(block);
    bytes += block.length + 2;
  }
  return blocks.join('\n\n');
}

// Mostly 0.5–4KB with a long tail up to ~50KB.
function noteTargetBytes(rng) {
  const roll = rng();
  if (roll < 0.9) return randomInt(rng, 512, 4096);
  if (roll < 0.98) return randomInt(rng, 4096, 16384);
  return randomInt(rng, 16384, 51200);
}

// ── Pure planner ──

function slug(rng, wordCount, usedLeaves) {
  for (let attempt = 0; ; attempt++) {
    const words = [];
    for (let i = 0; i < wordCount; i++) words.push(pick(rng, WORDS));
    // A numeric suffix resolves collisions once the 2–3 word space thins out.
    const candidate =
      attempt < 3 ? words.join('-') : `${words.join('-')}-${randomInt(rng, 2, 9999)}`;
    if (!usedLeaves.has(candidate)) {
      usedLeaves.add(candidate);
      return candidate;
    }
  }
}

// Folder tree up to 3 levels deep. Returns folder paths ('' = vault root).
function planFolders(rng, usedLeaves) {
  const folders = [];
  const topCount = randomInt(rng, 8, 12);
  for (let i = 0; i < topCount; i++) {
    const top = slug(rng, 1, usedLeaves);
    folders.push(top);
    const childCount = randomInt(rng, 0, 3);
    for (let j = 0; j < childCount; j++) {
      const child = `${top}/${slug(rng, 1, usedLeaves)}`;
      folders.push(child);
      const grandchildCount = randomInt(rng, 0, 2);
      for (let k = 0; k < grandchildCount; k++) {
        folders.push(`${child}/${slug(rng, 1, usedLeaves)}`);
      }
    }
  }
  return folders;
}

function planMonsterBody(rng, linkTitles) {
  // ~2MB of the same mixed markdown regular notes get — varied enough that the
  // editor cannot degenerate to caching one repeated line.
  return noteBody(rng, 2 * 1024 * 1024, linkTitles);
}

function planHugeTableBody(rng) {
  const intro = paragraph(rng);
  return `# Huge table\n\n${intro}\n\n${tableBlock(rng, 5000, 6)}`;
}

function planManyLinksBody(rng, linkTitles) {
  const blocks = [`# Many links\n\n${paragraph(rng)}`];
  for (let i = 0; i < 100; i++) {
    const links = [];
    for (let j = 0; j < 5; j++) links.push(`[[${pick(rng, linkTitles)}]]`);
    blocks.push(`${sentence(rng, randomInt(rng, 3, 7))} ${links.join(', ')}.`);
  }
  return blocks.join('\n\n');
}

/**
 * Plan the complete vault: every note id, body, and mtime, plus the manifest.
 * Pure — same (seed, noteCount) always returns a deep-equal plan.
 */
export function planCourseVault(seed = 1, noteCount = 5000) {
  if (!Number.isInteger(seed) || !Number.isInteger(noteCount) || noteCount < 1) {
    throw new Error('seed and noteCount must be integers, noteCount >= 1');
  }
  const rng = mulberry32(seed);

  // Reserve special ids so no generated slug collides with them.
  const usedLeaves = new Set(Object.values(SPECIAL_IDS));
  const folders = planFolders(rng, usedLeaves);

  // Pass 1: ids and titles first, so wikilink targets can point at real notes.
  const noteIds = [];
  for (let i = 0; i < noteCount; i++) {
    const leaf = slug(rng, randomInt(rng, 2, 3), usedLeaves);
    const inFolder = rng() < 0.4;
    noteIds.push(inFolder ? `${pick(rng, folders)}/${leaf}` : leaf);
  }
  const titles = noteIds.map((id) => id.split('/').at(-1));

  // Planted-token assignment (over regular notes only, so counts stay exact).
  const rareSet = sampleIndices(rng, noteCount, 3);
  const midSet = sampleIndices(rng, noteCount, 50);
  const commonSet = sampleIndices(rng, noteCount, Math.round(noteCount * 0.4));

  // Pass 2: bodies.
  const notes = [];
  for (let i = 0; i < noteCount; i++) {
    let body = '';
    if (rng() < 0.6) body += `${tagBlock(rng)}\n\n`;
    body += noteBody(rng, noteTargetBytes(rng), titles);
    if (rareSet.has(i)) body += `\n\nField report mentions ${PLANTED_TOKENS.rare} today.`;
    if (midSet.has(i)) body += `\n\nBenchmark marker ${PLANTED_TOKENS.mid} applies here.`;
    if (commonSet.has(i)) body += `\n\nReview the ${PLANTED_TOKENS.common} before shipping.`;
    notes.push({ id: noteIds[i], body });
  }

  notes.push({ id: SPECIAL_IDS.monster, body: planMonsterBody(rng, titles) });
  notes.push({ id: SPECIAL_IDS.hugeTable, body: planHugeTableBody(rng) });
  notes.push({ id: SPECIAL_IDS.manyLinks, body: planManyLinksBody(rng, titles) });

  // Fixed-epoch mtime spread: note i is i minutes older than the base, giving
  // a stable `modified desc, id asc` order across regenerations.
  for (let i = 0; i < notes.length; i++) {
    notes[i].mtimeMs = BASE_MTIME_MS - i * 60_000;
  }

  const totalBytes = notes.reduce((sum, note) => sum + Buffer.byteLength(note.body), 0);
  const mediumIds = notes
    .filter((note) => {
      const bytes = Buffer.byteLength(note.body);
      return bytes >= 1024 && bytes <= 4096;
    })
    .map((note) => note.id);
  // Evenly spaced picks spread tab-switch targets across folders and mtimes.
  const tabSwitchNotes = [];
  const wanted = Math.min(30, mediumIds.length);
  for (let i = 0; i < wanted; i++) {
    tabSwitchNotes.push(mediumIds[Math.floor((i * mediumIds.length) / wanted)]);
  }

  const manifest = {
    seed,
    noteCount,
    totalNotes: notes.length,
    totalBytes,
    specials: { ...SPECIAL_IDS },
    plantedTokens: {
      [PLANTED_TOKENS.rare]: rareSet.size,
      [PLANTED_TOKENS.mid]: midSet.size,
      [PLANTED_TOKENS.common]: commonSet.size,
    },
    tabSwitchNotes,
    baseMtimeIso: new Date(BASE_MTIME_MS).toISOString(),
  };

  return { seed, noteCount, notes, manifest };
}

// ── Imperative shell ──

const SAFE_NOTE_ID = /^[a-z0-9-]+(\/[a-z0-9-]+)*$/;

/**
 * Write a planned vault to `outDir`: one `<id>.md` per note (deterministic
 * mtimes via utimes) plus `course-manifest.json` at the vault root. The app's
 * vault scan only picks up `*.md` files (crates/futo-notes-store/src/vault.rs
 * `walk` -> `note_id_from_relative_path`), so the manifest is invisible to it.
 */
export function writeCourseVault(plan, outDir) {
  mkdirSync(outDir, { recursive: true });
  for (const note of plan.notes) {
    // Planner ids are always plain slugs; refuse anything else before joining
    // paths (the generator's equivalent of the repo's path-safety guards).
    if (!SAFE_NOTE_ID.test(note.id)) {
      throw new Error(`unsafe note id in plan: ${note.id}`);
    }
    const filePath = join(outDir, `${note.id}.md`);
    mkdirSync(dirname(filePath), { recursive: true });
    writeFileSync(filePath, note.body);
    const mtime = new Date(note.mtimeMs);
    utimesSync(filePath, mtime, mtime);
  }

  const manifestPath = join(outDir, 'course-manifest.json');
  writeFileSync(manifestPath, `${JSON.stringify(plan.manifest, null, 2)}\n`);
  const manifestMtime = new Date(BASE_MTIME_MS);
  utimesSync(manifestPath, manifestMtime, manifestMtime);
  return manifestPath;
}

// ── CLI ──

function parseCliArgs(argv) {
  const args = { seed: 1, notes: 5000, out: null };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--out') args.out = argv[++i];
    else if (argv[i] === '--seed') args.seed = Number(argv[++i]);
    else if (argv[i] === '--notes') args.notes = Number(argv[++i]);
    else throw new Error(`unknown argument: ${argv[i]}`);
  }
  if (!args.out) {
    throw new Error(
      'usage: node tests/perf-course/generateCourseVault.mjs --out <dir> [--seed 1] [--notes 5000]',
    );
  }
  return args;
}

function runCli() {
  const args = parseCliArgs(process.argv.slice(2));

  // Phase 1: plan the vault in memory (pure, deterministic).
  const startedAt = Date.now(); // Reporting only — never feeds the output.
  const plan = planCourseVault(args.seed, args.notes);

  // Phase 2: write notes + manifest with fixed-epoch mtimes.
  const manifestPath = writeCourseVault(plan, args.out);

  // Phase 3: report what was generated.
  const elapsedSeconds = ((Date.now() - startedAt) / 1000).toFixed(1);
  const totalMb = (plan.manifest.totalBytes / (1024 * 1024)).toFixed(1);
  console.log(
    `Generated ${plan.manifest.totalNotes} notes (${totalMb} MB) ` +
      `with seed ${args.seed} in ${elapsedSeconds}s`,
  );
  console.log(`Manifest: ${manifestPath}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runCli();
}
