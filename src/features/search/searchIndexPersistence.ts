import { getFS } from '$lib/platform';

export interface PersistedSearchIndex {
  indexJSON: string;
  mtimeMap: Record<string, number>;
}

const PERSIST_PATH = '.search-index-v1.json';
const PERSIST_VERSION = 1;
const PERSIST_DEBOUNCE_MS = 1_000;

let persistTimer: ReturnType<typeof setTimeout> | null = null;
let persistInFlight = false;
let persistQueued = false;
let createPendingSnapshot: (() => PersistedSearchIndex | null) | null = null;

export async function readPersistedSearchIndex(): Promise<PersistedSearchIndex | null> {
  try {
    const raw = await getFS().readAppData(PERSIST_PATH);
    if (!raw) return null;

    const data = JSON.parse(raw) as Partial<PersistedSearchIndex> & { version?: number };
    if (data.version !== PERSIST_VERSION || typeof data.indexJSON !== 'string' || !data.mtimeMap) {
      return null;
    }
    return { indexJSON: data.indexJSON, mtimeMap: data.mtimeMap };
  } catch {
    return null;
  }
}

async function writePendingSnapshot(): Promise<void> {
  const snapshot = createPendingSnapshot?.();
  if (!snapshot) return;

  try {
    await getFS().writeAppData(
      PERSIST_PATH,
      JSON.stringify({ version: PERSIST_VERSION, ...snapshot }),
    );
  } catch (error) {
    console.warn('Failed to persist search index:', error);
  }
}

async function drainPersistQueue(): Promise<void> {
  if (persistInFlight) {
    persistQueued = true;
    return;
  }

  persistInFlight = true;
  try {
    await writePendingSnapshot();
  } finally {
    persistInFlight = false;
    if (persistQueued) {
      persistQueued = false;
      void drainPersistQueue();
    }
  }
}

export function scheduleSearchIndexPersist(
  createSnapshot: () => PersistedSearchIndex | null,
): void {
  createPendingSnapshot = createSnapshot;
  if (persistTimer !== null) clearTimeout(persistTimer);
  persistTimer = setTimeout(() => {
    persistTimer = null;
    void drainPersistQueue();
  }, PERSIST_DEBOUNCE_MS);
}

export async function flushSearchIndexPersist(): Promise<void> {
  if (persistTimer !== null) {
    clearTimeout(persistTimer);
    persistTimer = null;
  }
  await drainPersistQueue();
}
