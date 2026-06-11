/**
 * Microbenchmarks for the hot paths driven on every keystroke and save.
 * Skipped by default to keep `pnpm run test:unit` fast; run with:
 *
 *     PERF_BENCH=1 pnpm exec vitest run src/lib/perf.bench.test.ts
 *
 * The numbers are wall-clock micros per call. Compare relative changes
 * across commits; absolute values vary by hardware.
 */
import { describe, it, vi } from 'vitest';
import { EditorState } from '@codemirror/state';
import type { NotePreview } from '../types';
import { getSortedTags, getNotesForTag, buildTagIndex, getAllTagNamesIfNeeded } from './tags';
import { getForYouNotes, getForYouNotesFromSortedNotes } from './forYou';
import { buildFolderTree } from './folders.svelte';
import { idLeaf } from './platform/pathSafety';
import { titleForTab } from './tabTitles';
import type { Tab } from './tabsStore.svelte';
import { extractHeaderTagBlock, TAG_REGEX } from '$lib/rules';
import { readHeaderTagBlockContent } from './editorContentSync';
import { isEditorChangeEcho } from './noteSession.svelte';

vi.mock('$lib/platform');

import { testFS } from '$lib/platform';
import {
  addToSearchIndex,
  flushPersistIndex,
  initSearchIndex,
  loadPersistedIndex,
  persistIndex,
} from './searchIndex';

// Old extractHeaderTagBlock kept inline as a baseline.
function extractHeaderTagBlock_old(content: string): { tags: string[]; endOffset: number } {
  const TAG_LINE_RE = /^\s*#[a-zA-Z][a-zA-Z0-9_-]{0,49}(\s+#[a-zA-Z][a-zA-Z0-9_-]{0,49})*\s*$/;
  const lines = content.split('\n');
  const tags: string[] = [];
  const seen = new Set<string>();
  let endLine = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (TAG_LINE_RE.test(line)) {
      const re = new RegExp(TAG_REGEX.source, TAG_REGEX.flags);
      let match: RegExpExecArray | null;
      while ((match = re.exec(line)) !== null) {
        const tag = '#' + match[1].toLowerCase();
        if (!seen.has(tag)) {
          seen.add(tag);
          tags.push(tag);
        }
      }
      endLine = i + 1;
    } else {
      break;
    }
  }
  if (endLine === 0) return { tags: [], endOffset: 0 };
  let offset = 0;
  for (let i = 0; i < endLine; i++) offset += lines[i].length + 1;
  if (endLine < lines.length && lines[endLine].trim() === '') {
    offset += lines[endLine].length + 1;
  }
  if (offset > content.length) offset = content.length;
  return { tags, endOffset: offset };
}

// Old implementation, retained as a baseline for the forYou bench.
function getForYouNotes_old(notes: NotePreview[], limit = 3): NotePreview[] {
  if (notes.length === 0) return [];
  return [...notes]
    .sort((a, b) => b.modificationTime - a.modificationTime)
    .slice(0, limit);
}

const RUN = process.env.PERF_BENCH === '1';

function makeNotes(n: number, avgTags = 4): NotePreview[] {
  const TAG_POOL = [
    'work', 'home', 'todo', 'idea', 'reading', 'tech', 'rust', 'svelte',
    'cooking', 'travel', 'meeting', 'project', 'urgent', 'someday', 'review',
    'q1', 'q2', 'q3', 'q4', 'inbox',
  ];
  const notes: NotePreview[] = [];
  for (let i = 0; i < n; i++) {
    const tags: string[] = [];
    for (let t = 0; t < avgTags; t++) {
      tags.push(TAG_POOL[(i * 7 + t * 3) % TAG_POOL.length]);
    }
    notes.push({
      id: `note-${i.toString().padStart(5, '0')}`,
      title: `Note ${i}`,
      preview: '',
      modificationTime: Date.now() - i * 1000,
      tags,
    });
  }
  return notes;
}

function makeFolderStressNotes(n: number): NotePreview[] {
  const notes: NotePreview[] = [];
  for (let i = 0; i < n; i++) {
    notes.push({
      id: `Projects/Folder ${i.toString().padStart(5, '0')}/Note`,
      title: 'Note',
      preview: '',
      modificationTime: Date.now() - i,
      tags: [],
    });
  }
  return notes;
}

function makeFolderWorstCaseNotes(parentCount: number, childCount: number): NotePreview[] {
  const notes: NotePreview[] = [];
  const base = Date.now();
  for (let i = 0; i < parentCount; i++) {
    notes.push({
      id: `Archive/direct-${i.toString().padStart(5, '0')}`,
      title: `direct-${i}`,
      preview: '',
      modificationTime: base - i,
      tags: [],
    });
  }
  for (let i = 0; i < childCount; i++) {
    notes.push({
      id: `Archive/Old/nested-${i.toString().padStart(5, '0')}`,
      title: `nested-${i}`,
      preview: '',
      modificationTime: base - parentCount - i,
      tags: [],
    });
  }
  return notes;
}

function makeTabTitleNotes(n: number): NotePreview[] {
  const notes = makeNotes(n, 1);
  for (let i = 0; i < notes.length; i++) {
    notes[i] = {
      ...notes[i]!,
      id: `Folder ${i % 50}/${notes[i]!.id}`,
      title: `Folder ${i % 50}/Note ${i}`,
    };
  }
  return notes;
}

function makeOpenTabs(notes: NotePreview[], count: number): Pick<Tab, 'noteId'>[] {
  const tabs: Pick<Tab, 'noteId'>[] = [];
  for (let i = 0; i < count; i++) {
    const note = notes[(i * 997) % notes.length]!;
    tabs.push({ noteId: note.id });
  }
  tabs.push({ noteId: null }, { noteId: 'new' }, { noteId: 'missing/fallback-note' });
  return tabs;
}

function titleForTab_oldMap(tab: Pick<Tab, 'noteId'>, titleById: Map<string, string>): string {
  const id = tab.noteId;
  if (id === null) return 'Home';
  if (id === 'new') return 'New note';
  const title = titleById.get(id);
  if (title) return title.split('/').pop() || title;
  return idLeaf(id);
}

// Old buildFolderTree parent-attachment behavior kept inline as a baseline.
function buildFolderTree_oldIncludes(notes: NotePreview[]): unknown[] {
  type OldFolderNode = {
    type: 'folder';
    path: string;
    name: string;
    depth: number;
    isEmpty: boolean;
    children: OldTreeNode[];
  };
  type OldNoteNode = { type: 'note'; note: NotePreview; depth: number; parentPath: string };
  type OldTreeNode = OldFolderNode | OldNoteNode;

  const folders = new Map<string, OldFolderNode>();
  const ensureFolder = (folderPath: string, isEmpty: boolean): OldFolderNode => {
    let node = folders.get(folderPath);
    if (!node) {
      const components = folderPath.split('/');
      const name = components[components.length - 1];
      node = {
        type: 'folder',
        path: folderPath,
        name,
        depth: components.length - 1,
        isEmpty,
        children: [],
      };
      folders.set(folderPath, node);
    } else if (!isEmpty) {
      node.isEmpty = false;
    }
    return node;
  };

  const roots: OldTreeNode[] = [];
  const seenIds = new Set<string>();
  for (const note of notes) {
    if (seenIds.has(note.id)) continue;
    seenIds.add(note.id);
    const components = note.id.split('/');
    let parent: OldFolderNode | null = null;
    for (let i = 1; i < components.length; i++) {
      const folderPath = components.slice(0, i).join('/');
      const folder = ensureFolder(folderPath, false);
      if (parent) {
        if (!parent.children.includes(folder)) parent.children.push(folder);
      } else {
        if (!roots.includes(folder)) roots.push(folder);
      }
      parent = folder;
    }
    const noteNode: OldNoteNode = {
      type: 'note',
      note,
      depth: components.length - 1,
      parentPath: parent?.path ?? '',
    };
    if (parent) parent.children.push(noteNode);
    else roots.push(noteNode);
  }
  const sortLevelOld = (nodes: OldTreeNode[]): void => {
    nodes.sort((a, b) => {
      if (a.type === 'folder' && b.type === 'note') return -1;
      if (a.type === 'note' && b.type === 'folder') return 1;
      if (a.type === 'folder' && b.type === 'folder') {
        return a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
      }
      return 0;
    });
    for (const n of nodes) {
      if (n.type === 'folder') sortLevelOld(n.children);
    }
  };
  sortLevelOld(roots);
  return roots;
}

function bench(label: string, iters: number, fn: () => unknown): void {
  // Warmup
  for (let i = 0; i < Math.max(1, iters / 10); i++) fn();
  const start = performance.now();
  let sink = 0;
  for (let i = 0; i < iters; i++) {
    const r = fn();
    if (Array.isArray(r)) sink += r.length;
    else if (typeof r === 'number') sink += r;
  }
  const elapsed = performance.now() - start;
  console.log(
    `${label.padEnd(40)} ${iters} iters in ${elapsed.toFixed(2)}ms ` +
      `(${((elapsed * 1000) / iters).toFixed(2)}µs/op) sink=${sink}`,
  );
}

async function benchAsync(label: string, iters: number, fn: () => Promise<unknown>): Promise<void> {
  for (let i = 0; i < Math.max(1, Math.floor(iters / 5)); i++) await fn();
  const start = performance.now();
  let sink = 0;
  for (let i = 0; i < iters; i++) {
    const r = await fn();
    if (r) sink++;
  }
  const elapsed = performance.now() - start;
  console.log(
    `${label.padEnd(40)} ${iters} iters in ${elapsed.toFixed(2)}ms ` +
      `(${((elapsed * 1000) / iters).toFixed(2)}µs/op) sink=${sink}`,
  );
}

function makeSearchBody(i: number): string {
  const paragraph =
    `note ${i} commonterm project alpha beta gamma ` +
    'lorem ipsum dolor sit amet consectetur adipiscing elit ';
  return paragraph.repeat(32).slice(0, 2048);
}

function makeLargeEditorDoc(bytes: number): string {
  const header = '#work #project\n\n';
  const bodyUnit = 'large editor body line with enough text to allocate on toString\n';
  const repeatCount = Math.ceil((bytes - header.length) / bodyUnit.length);
  return header + bodyUnit.repeat(repeatCount).slice(0, Math.max(0, bytes - header.length));
}

async function seedPersistedSearchIndex(count: number): Promise<string> {
  testFS._reset();
  initSearchIndex();
  for (let i = 0; i < count; i++) {
    addToSearchIndex({
      id: `folder-${i % 20}/note-${i.toString().padStart(5, '0')}`,
      title: `Note ${i}`,
      body: makeSearchBody(i),
      mtime: 1_700_000_000_000 + i,
    });
  }
  persistIndex();
  await flushPersistIndex();
  return (await testFS.readAppData('.search-index-v1.json')) ?? '';
}

describe.skipIf(!RUN)('perf bench: MiniSearch persistence', () => {
  it('persisted index payload size and load time @ 2000 docs', async () => {
    const payload = await seedPersistedSearchIndex(2000);
    console.log(
      `MiniSearch persisted bytes @ 2000 docs       ${new TextEncoder().encode(payload).length}`,
    );

    await benchAsync('loadPersistedIndex(2000)', 5, async () => {
      initSearchIndex();
      return loadPersistedIndex();
    });
  });
});

describe.skipIf(!RUN)('perf bench: search bootstrap body reads', () => {
  it('cold MiniSearch body bootstrap @ 2000 docs', async () => {
    testFS._reset();
    for (let i = 0; i < 2000; i++) {
      await testFS.writeNote(
        `bootstrap/note-${i.toString().padStart(5, '0')}`,
        makeSearchBody(i),
        1_700_000_000_000 + i,
      );
    }

    const readManySpy = vi.spyOn(testFS, 'readNotes');
    const readOneSpy = vi.spyOn(testFS, 'readNote');
    vi.resetModules();
    const notes = await import('./notes.svelte');

    const start = performance.now();
    await notes.initNotes();
    await notes.whenSearchIndexReady();
    const elapsed = performance.now() - start;

    console.log(
      `search bootstrap body reads @ 2000 docs    ${elapsed.toFixed(2)}ms ` +
        `readNotes=${readManySpy.mock.calls.length} readNote=${readOneSpy.mock.calls.length}`,
    );

    readManySpy.mockRestore();
    readOneSpy.mockRestore();
  });
});

describe.skipIf(!RUN)('perf bench: tag operations', () => {
  it('getSortedTags @ 100 notes', () => {
    const notes = makeNotes(100);
    bench('getSortedTags(100)', 5_000, () => getSortedTags(notes));
  });

  it('getSortedTags @ 1000 notes', () => {
    const notes = makeNotes(1000);
    bench('getSortedTags(1000)', 1_000, () => getSortedTags(notes));
  });

  it('getNotesForTag @ 1000 notes', () => {
    const notes = makeNotes(1000);
    bench('getNotesForTag(1000)', 5_000, () => getNotesForTag(notes, 'work'));
  });

  it('buildTagIndex @ 1000 notes', () => {
    const notes = makeNotes(1000);
    bench('buildTagIndex(1000)', 1_000, () => buildTagIndex(notes));
  });

  it('NoteTagBar autocomplete tag names @ 5000 notes', () => {
    const notes = makeNotes(5000);
    bench('tagNames eager(5000)', 1_000, () => getAllTagNamesIfNeeded(notes, true));
    bench('tagNames idle(5000) ', 1_000_000, () => getAllTagNamesIfNeeded(notes, false));
  });

  it('ID set signature vs version counter @ 10000 notes (NotesShell effect gate)', () => {
    const notes = makeNotes(10_000);
    bench('idSignature(10000)', 250, () => {
      return notes
        .map((n) => n.id)
        .sort()
        .join('\n');
    });
    const version = 1;
    let lastSeen = 0;
    bench('idVersionCompare', 1_000_000, () => {
      if (version !== lastSeen) lastSeen = version;
      return lastSeen;
    });
  });
});

describe.skipIf(!RUN)('perf bench: notes cache state', () => {
  it('content-only preview update + getAllNotes @ 10000 notes', async () => {
    vi.resetModules();
    const notesModule = await import('./notes.svelte');
    const notes = makeNotes(10_000, 2);
    notesModule._replaceTestNotesForBench(notes);

    let tick = 0;
    bench('notesCache update+getAllNotes(10000)', 100, () => {
      const index = tick % notes.length;
      const next: NotePreview = {
        ...notes[index],
        preview: `updated ${tick}`,
        modificationTime: 2_000_000_000_000 + tick,
      };
      notesModule._replaceTestNoteForBench(index, next);
      tick += 1;
      return notesModule.getAllNotes();
    });
  });
});

describe.skipIf(!RUN)('perf bench: tab title lookup', () => {
  it('TabsStrip title lookup @ 10000 notes, 12 open tabs', () => {
    const notes = makeTabTitleNotes(10_000);
    const tabs = makeOpenTabs(notes, 9);
    const lookup = new Map(notes.map((n) => [n.id, n]));

    bench('tabs title map old(10000,12)', 1_000, () => {
      const titleById = new Map(notes.map((n) => [n.id, n.title]));
      let sink = 0;
      for (const tab of tabs) sink += titleForTab_oldMap(tab, titleById).length;
      return sink;
    });

    bench('tabs title lookup(10000,12)', 100_000, () => {
      let sink = 0;
      for (const tab of tabs) sink += titleForTab(tab, (id) => lookup.get(id)).length;
      return sink;
    });
  });
});

describe.skipIf(!RUN)('perf bench: editor onchange delivery', () => {
  it('full document string vs header-only dirty signal @ 1MB', () => {
    const content = makeLargeEditorDoc(1024 * 1024);
    const state = EditorState.create({ doc: content });
    let sessionContent = content;
    const savedContent = content;

    bench('editor onchange old toString(1MB)', 300, () => {
      const nextContent = state.doc.toString();
      if (!isEditorChangeEcho({ nextContent, content: sessionContent, savedContent })) {
        sessionContent = nextContent;
      }
      return nextContent.length;
    });

    bench('editor onchange header signal(1MB)', 300, () => {
      return readHeaderTagBlockContent(state.doc).length;
    });
  });
});

describe.skipIf(!RUN)('perf bench: folder tree', () => {
  it('buildFolderTree @ 2000 sibling folders', () => {
    const notes = makeFolderStressNotes(2000);
    bench('buildFolderTree_old(2000)', 100, () => buildFolderTree_oldIncludes(notes));
    bench('buildFolderTree(2000)', 100, () => buildFolderTree(notes));
  });

  it('buildFolderTree @ 5000 parent + 5000 nested worst-case ordering', () => {
    const notes = makeFolderWorstCaseNotes(5000, 5000);
    bench('buildFolderTree_old(10000,worst)', 10, () => buildFolderTree_oldIncludes(notes));
    bench('buildFolderTree(10000,worst)', 10, () => buildFolderTree(notes));
  });
});

describe.skipIf(!RUN)('perf bench: fallback search', () => {
  it('broad MiniSearch fallback query @ 2000 docs', async () => {
    testFS._reset();
    for (let i = 0; i < 2000; i++) {
      await testFS.writeNote(
        `search/note-${i.toString().padStart(5, '0')}`,
        makeSearchBody(i),
        1_700_000_000_000 + i,
      );
    }

    vi.resetModules();
    const notes = await import('./notes.svelte');
    await notes.initNotes();
    await notes.whenSearchIndexReady();

    await benchAsync('search(commonterm,2000)', 10, async () => notes.search('commonterm'));
  });
});

describe.skipIf(!RUN)('perf bench: extractHeaderTagBlock', () => {
  it('small note (1KB body, 2 header tags)', () => {
    const content =
      '#work #project\n\n' +
      'lorem ipsum dolor sit amet '.repeat(40);
    bench('header_old(1KB)         ', 10_000, () => extractHeaderTagBlock_old(content));
    bench('header_new(1KB)         ', 10_000, () => extractHeaderTagBlock(content));
  });

  it('large note (32KB body, 2 header tags)', () => {
    const content =
      '#work #project\n\n' +
      'lorem ipsum dolor sit amet '.repeat(1200);
    bench('header_old(32KB)        ', 1_000, () => extractHeaderTagBlock_old(content));
    bench('header_new(32KB)        ', 1_000, () => extractHeaderTagBlock(content));
  });

  it('large note (128KB body, no header tags)', () => {
    const content = 'lorem ipsum dolor sit amet '.repeat(5000);
    bench('header_old(128KB,noTag) ', 1_000, () => extractHeaderTagBlock_old(content));
    bench('header_new(128KB,noTag) ', 1_000, () => extractHeaderTagBlock(content));
  });
});

describe.skipIf(!RUN)('perf bench: forYou', () => {
  it('getForYouNotes vs old @ 1000 notes', () => {
    const notes = makeNotes(1000);
    bench('getForYouNotes_old(1000)', 5_000, () => getForYouNotes_old(notes, 3));
    bench('getForYouNotes(1000)    ', 5_000, () => getForYouNotes(notes, 3));
    bench('getForYouSorted(1000)   ', 5_000, () => getForYouNotesFromSortedNotes(notes, 3));
  });

  it('getForYouNotes vs old @ 5000 notes', () => {
    const notes = makeNotes(5000);
    bench('getForYouNotes_old(5000)', 1_000, () => getForYouNotes_old(notes, 3));
    bench('getForYouNotes(5000)    ', 1_000, () => getForYouNotes(notes, 3));
    bench('getForYouSorted(5000)   ', 1_000, () => getForYouNotesFromSortedNotes(notes, 3));
  });
});
