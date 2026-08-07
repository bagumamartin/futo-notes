import { Buffer } from 'node:buffer';
import { createHash } from 'node:crypto';
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import {
  BASE_MTIME_MS,
  PLANTED_TOKENS,
  SPECIAL_IDS,
  planCourseVault,
  writeCourseVault,
} from './generateCourseVault.mjs';

const PLAN_SEED = 42;
const PLAN_NOTES = 300;
const plan = planCourseVault(PLAN_SEED, PLAN_NOTES);
const regularNotes = plan.notes.filter((note) => !Object.values(SPECIAL_IDS).includes(note.id));

function planHash(candidate) {
  return createHash('sha256').update(JSON.stringify(candidate)).digest('hex');
}

function noteById(id) {
  return plan.notes.find((note) => note.id === id);
}

function countNotesContaining(token) {
  return plan.notes.filter((note) => note.body.includes(token)).length;
}

// Recursive relative-path -> content map for comparing two written vaults.
function readVaultFiles(dir, prefix = '') {
  const files = new Map();
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      for (const [key, value] of readVaultFiles(join(dir, entry.name), relative)) {
        files.set(key, value);
      }
    } else {
      files.set(relative, readFileSync(join(dir, entry.name)));
    }
  }
  return files;
}

// ============================
// Pure planner determinism
// ============================

describe('planCourseVault determinism', () => {
  it('returns a deep-equal plan for the same seed and count', () => {
    expect(planHash(planCourseVault(PLAN_SEED, PLAN_NOTES))).toBe(planHash(plan));
  });

  it('returns a different plan for a different seed', () => {
    expect(planHash(planCourseVault(PLAN_SEED + 1, PLAN_NOTES))).not.toBe(planHash(plan));
  });

  it('spreads mtimes backwards from the fixed base epoch', () => {
    expect(plan.notes[0].mtimeMs).toBe(BASE_MTIME_MS);
    for (let i = 1; i < plan.notes.length; i++) {
      expect(plan.notes[i].mtimeMs).toBe(BASE_MTIME_MS - i * 60_000);
    }
  });
});

// ============================
// Content plan invariants
// ============================

describe('planCourseVault content', () => {
  it('always includes the pathological specials', () => {
    const monster = noteById(SPECIAL_IDS.monster);
    expect(Buffer.byteLength(monster.body)).toBeGreaterThanOrEqual(2 * 1024 * 1024);

    const hugeTable = noteById(SPECIAL_IDS.hugeTable);
    const tableRows = hugeTable.body
      .split('\n')
      .filter((line) => line.startsWith('|') && !line.includes('---'));
    expect(tableRows.length).toBe(5001); // header + 5000 data rows
    expect(tableRows[0].split('|').length - 2).toBe(6);

    const manyLinks = noteById(SPECIAL_IDS.manyLinks);
    expect(manyLinks.body.match(/\[\[/g).length).toBe(500);
  });

  it('plants each search token in exactly the manifested number of notes', () => {
    expect(plan.manifest.plantedTokens[PLANTED_TOKENS.rare]).toBe(3);
    expect(plan.manifest.plantedTokens[PLANTED_TOKENS.mid]).toBe(50);
    expect(plan.manifest.plantedTokens[PLANTED_TOKENS.common]).toBe(Math.round(PLAN_NOTES * 0.4));
    for (const [token, expected] of Object.entries(plan.manifest.plantedTokens)) {
      expect(countNotesContaining(token)).toBe(expected);
    }
  });

  it('resolves every wikilink target to a planned note title', () => {
    const titles = new Set(plan.notes.map((note) => note.id.split('/').at(-1)));
    for (const note of plan.notes) {
      for (const match of note.body.matchAll(/\[\[([^\]|]+)(?:\|[^\]]*)?\]\]/g)) {
        expect(titles.has(match[1])).toBe(true);
      }
    }
  });

  it('uses safe slug paths at most 3 folder levels deep', () => {
    for (const note of plan.notes) {
      expect(note.id).toMatch(/^[a-z0-9-]+(\/[a-z0-9-]+)*$/);
      expect(note.id.split('/').length).toBeLessThanOrEqual(4);
    }
    const inFolders = regularNotes.filter((note) => note.id.includes('/')).length;
    expect(inFolders / regularNotes.length).toBeGreaterThan(0.3);
    expect(inFolders / regularNotes.length).toBeLessThan(0.5);
  });

  it('keeps regular note sizes in the 0.5KB–52KB envelope', () => {
    let smallCount = 0;
    for (const note of regularNotes) {
      const bytes = Buffer.byteLength(note.body);
      expect(bytes).toBeGreaterThanOrEqual(512);
      expect(bytes).toBeLessThanOrEqual(60 * 1024);
      if (bytes <= 5 * 1024) smallCount++;
    }
    expect(smallCount / regularNotes.length).toBeGreaterThan(0.7);
  });

  it('designates tab-switch notes that exist and are medium-sized', () => {
    expect(plan.manifest.tabSwitchNotes.length).toBe(30);
    for (const id of plan.manifest.tabSwitchNotes) {
      const note = plan.notes.find((candidate) => candidate.id === id);
      expect(note).toBeDefined();
      const bytes = Buffer.byteLength(note.body);
      expect(bytes).toBeGreaterThanOrEqual(1024);
      expect(bytes).toBeLessThanOrEqual(4096);
    }
  });

  it('records totals and specials in the manifest', () => {
    expect(plan.manifest.seed).toBe(PLAN_SEED);
    expect(plan.manifest.noteCount).toBe(PLAN_NOTES);
    expect(plan.manifest.totalNotes).toBe(PLAN_NOTES + 3);
    expect(plan.manifest.specials).toEqual(SPECIAL_IDS);
    const summed = plan.notes.reduce((sum, note) => sum + Buffer.byteLength(note.body), 0);
    expect(plan.manifest.totalBytes).toBe(summed);
  });
});

// ============================
// End-to-end double generation
// ============================

describe('writeCourseVault', () => {
  const tempDirs = [];
  afterAll(() => {
    for (const dir of tempDirs) rmSync(dir, { recursive: true, force: true });
  });

  it('writes byte-identical vaults for the same small plan twice', () => {
    const smallPlan = planCourseVault(1, 50);
    const first = mkdtempSync(join(tmpdir(), 'perf-course-a-'));
    const second = mkdtempSync(join(tmpdir(), 'perf-course-b-'));
    tempDirs.push(first, second);

    writeCourseVault(smallPlan, first);
    writeCourseVault(smallPlan, second);

    const firstFiles = readVaultFiles(first);
    const secondFiles = readVaultFiles(second);
    expect([...secondFiles.keys()].sort()).toEqual([...firstFiles.keys()].sort());
    for (const [relative, content] of firstFiles) {
      expect(secondFiles.get(relative).equals(content)).toBe(true);
    }

    // diff-style content equality misses mtimes; assert them explicitly.
    for (const note of smallPlan.notes.slice(0, 5)) {
      const firstStat = statSync(join(first, `${note.id}.md`));
      const secondStat = statSync(join(second, `${note.id}.md`));
      expect(firstStat.mtimeMs).toBe(note.mtimeMs);
      expect(secondStat.mtimeMs).toBe(note.mtimeMs);
    }

    const manifest = JSON.parse(readFileSync(join(first, 'course-manifest.json'), 'utf8'));
    expect(manifest).toEqual(smallPlan.manifest);
  });
});
