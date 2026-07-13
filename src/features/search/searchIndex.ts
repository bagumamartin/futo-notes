import MiniSearch from 'minisearch';
import type { SnippetSegment } from '$shared/types/search';
import {
  flushSearchIndexPersist,
  readPersistedSearchIndex,
  scheduleSearchIndexPersist,
} from './searchIndexPersistence';
import { extractSnippetFromBody } from './searchSnippets';

export { buildHighlightedSegments } from './searchSnippets';

export interface NoteDocument {
  id: string;
  title: string;
  headings: string;
  body: string;
  mtime: number;
}

export interface SearchHit {
  noteId: string;
  score: number;
  terms: string[];
  queryTerms: string[];
  match: Record<string, string[]>;
}

export interface AddDocInput {
  id: string;
  title: string;
  body: string;
  mtime: number;
}

const MINISEARCH_OPTIONS = {
  fields: ['title', 'headings', 'body'],
  storeFields: ['title', 'body', 'mtime'],
  searchOptions: {
    boost: { title: 5, headings: 3, body: 1 },
    fuzzy: 0.2,
    prefix: true,
    boostDocument: (_id: string, _term: string, storedFields?: Record<string, unknown>) => {
      const mtime = storedFields?.mtime as number | undefined;
      if (!mtime) return 1;
      const daysSinceEdit = (Date.now() - mtime) / (1000 * 60 * 60 * 24);
      return 1 + Math.max(0, 1 - daysSinceEdit / 30);
    },
  },
};

let searchIndex: MiniSearch<NoteDocument> | null = null;
let mtimeMap: Record<string, number> = {};

export async function loadPersistedIndex(): Promise<boolean> {
  try {
    const data = await readPersistedSearchIndex();
    if (!data) return false;
    searchIndex = MiniSearch.loadJSON<NoteDocument>(data.indexJSON, MINISEARCH_OPTIONS);
    mtimeMap = data.mtimeMap;
    return true;
  } catch {
    return false;
  }
}

export function persistIndex(): void {
  if (!searchIndex) return;
  scheduleSearchIndexPersist(() =>
    searchIndex ? { indexJSON: JSON.stringify(searchIndex), mtimeMap } : null,
  );
}

export async function flushPersistIndex(): Promise<void> {
  await flushSearchIndexPersist();
}

export function getMtimeMap(): Record<string, number> {
  return { ...mtimeMap };
}

export function extractHeadings(content: string): string {
  const lines = content.split('\n');
  const headings: string[] = [];
  for (const line of lines) {
    const m = line.match(/^#{1,6}\s+(.+)$/);
    if (m) headings.push(m[1].trim());
  }
  return headings.join(' ');
}

export function initSearchIndex(): void {
  searchIndex = new MiniSearch<NoteDocument>(MINISEARCH_OPTIONS);
  mtimeMap = {};
}

export function addToSearchIndex(doc: AddDocInput): void {
  if (!searchIndex) {
    searchIndex = new MiniSearch<NoteDocument>(MINISEARCH_OPTIONS);
  }
  try {
    searchIndex.discard(doc.id);
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
  const headings = extractHeadings(doc.body);
  searchIndex.add({ id: doc.id, title: doc.title, headings, body: doc.body, mtime: doc.mtime });
  mtimeMap[doc.id] = doc.mtime;
}

export function removeFromSearchIndex(id: string): void {
  if (!searchIndex) return;
  try {
    searchIndex.discard(id);
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
  delete mtimeMap[id];
}

export function isSearchIndexPopulated(): boolean {
  return searchIndex != null && searchIndex.documentCount > 0;
}

export function searchNotes(query: string): SearchHit[] {
  if (!searchIndex || !query.trim()) return [];
  const results = searchIndex.search(query);
  return results.map((r) => ({
    noteId: r.id as string,
    score: r.score,
    terms: r.terms,
    queryTerms: r.queryTerms,
    match: r.match,
  }));
}

export function clearSearchIndex(): void {
  searchIndex = new MiniSearch<NoteDocument>(MINISEARCH_OPTIONS);
  mtimeMap = {};
}

export function getStoredBody(id: string): string | null {
  if (!searchIndex) return null;
  try {
    const stored = searchIndex.getStoredFields(id);
    if (!stored) return null;
    return (stored.body as string) ?? null;
  } catch {
    return null;
  }
}

export function extractSnippet(hit: SearchHit): SnippetSegment[] {
  const body = getStoredBody(hit.noteId);
  return extractSnippetFromBody(body ?? '', hit.terms);
}
