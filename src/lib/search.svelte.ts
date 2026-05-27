// Search subsystem TS surface.
//
// Replaces the old MiniSearch (`searchIndex.ts`) + SPLADE wrapper
// (`sparseSearch.ts`). All indexing now lives on the Rust side in
// `apps/tauri/src-tauri/src/search/`:
//
//   - BM25 keyword index (Tantivy)
//   - SPLADE sparse index (Tantivy with quantized term-freq + custom scorer)
//   - RRF fusion when both are ready
//
// The TS layer is a thin Tauri wrapper plus snippet extraction for the UI.

import type { SnippetSegment } from '../types';
import { platformName } from './platform';

export interface SearchHit {
  noteId: string;
  score: number;
  source: 'bm25' | 'hybrid';
}

export type SpladeFallbackReason =
  | 'model_file_missing'
  | 'encoder_load_failed'
  // 32-bit ARM Android (Cortex-A53 class chips on cheap phones): ORT's INT8
  // GEMM kernels SIGBUS below the Rust boundary. We gate `load_encoder` to
  // return None on `target_arch = "arm"` and surface this so the UI can
  // explain the situation instead of looping "Preparing model…".
  | 'armv7_unsupported'
  // The indexer task panicked or returned an error. Status surface ensures
  // the UI doesn't stay stuck in a partial-progress state.
  | 'indexer_crashed';

export interface SearchSubsystemStatus {
  keyword: { ready: boolean };
  splade: {
    ready: boolean;
    indexed: number;
    total: number;
    /** True while the CoreML EP is compiling the MLProgram (one-time, ~40s on
     *  Apple Silicon first launch). UI shows "Preparing model…" so the
     *  indicator doesn't look frozen at 0 / N. */
    compiling: boolean;
    fallbackReason: SpladeFallbackReason | null;
  };
}

export function isSearchAvailable(): boolean {
  return platformName === 'tauri';
}

async function tauriInvoke<T>(command: string, payload?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(command, payload);
}

export async function searchQuery(query: string, limit = 50): Promise<SearchHit[]> {
  if (!isSearchAvailable()) return [];
  if (!query.trim()) return [];
  try {
    const hits = await tauriInvoke<SearchHit[]>('search_query', { query, limit });
    // Rust hands back relative-path-with-`.md`. TS UI uses the stripped form.
    for (const h of hits) {
      if (h.noteId.endsWith('.md')) h.noteId = h.noteId.slice(0, -3);
    }
    return hits;
  } catch (e) {
    console.warn('[search] search_query failed:', e);
    return [];
  }
}

export async function fetchSearchStatus(): Promise<SearchSubsystemStatus> {
  if (!isSearchAvailable()) {
    return {
      keyword: { ready: false },
      splade: { ready: false, indexed: 0, total: 0, compiling: false, fallbackReason: null },
    };
  }
  try {
    return await tauriInvoke<SearchSubsystemStatus>('search_status');
  } catch (e) {
    console.warn('[search] search_status failed:', e);
    return {
      keyword: { ready: false },
      splade: { ready: false, indexed: 0, total: 0, compiling: false, fallbackReason: null },
    };
  }
}

/** Reactive store of the live search-subsystem status. Updated by the
 *  Rust side via the `search:status` event. */
export const searchSubsystem = $state<SearchSubsystemStatus>({
  keyword: { ready: false },
  splade: { ready: false, indexed: 0, total: 0, compiling: false, fallbackReason: null },
});

let listening = false;

/** Wire up the event listener and seed initial state. Idempotent. */
export function startSearchStatusListener(): void {
  if (listening) return;
  listening = true;
  void (async () => {
    if (!isSearchAvailable()) return;
    // Seed from a status fetch in case the indexer already emitted before we subscribed.
    const initial = await fetchSearchStatus();
    Object.assign(searchSubsystem, initial);
    const { listen } = await import('@tauri-apps/api/event');
    await listen<SearchSubsystemStatus>('search:status', (event) => {
      Object.assign(searchSubsystem, event.payload);
    });
  })();
}

// ---------------------------------------------------------------------------
// Snippet extraction (ported from old searchIndex.ts so the UI is unchanged).
// ---------------------------------------------------------------------------

export function extractSnippetFromBody(body: string, query: string): SnippetSegment[] {
  const queryTerms = query
    .toLowerCase()
    .split(/\s+/)
    .filter((t) => t.length >= 2);

  if (!body) return [{ text: '', highlight: false }];

  if (queryTerms.length === 0) {
    return [
      {
        text: body.slice(0, 120).replace(/\n/g, ' ') + (body.length > 120 ? '...' : ''),
        highlight: false,
      },
    ];
  }

  const bodyLower = body.toLowerCase();
  let bestPos = -1;
  let bestTerm = '';
  for (const term of queryTerms) {
    const pos = bodyLower.indexOf(term);
    if (pos !== -1 && (bestPos === -1 || pos < bestPos)) {
      bestPos = pos;
      bestTerm = term;
    }
  }

  if (bestPos === -1) {
    const fallback = body.slice(0, 120).replace(/\n/g, ' ');
    return [{ text: fallback + (body.length > 120 ? '...' : ''), highlight: false }];
  }

  const windowSize = 120;
  const halfWindow = Math.floor((windowSize - bestTerm.length) / 2);
  let start = Math.max(0, bestPos - halfWindow);
  let end = Math.min(body.length, bestPos + bestTerm.length + halfWindow);
  if (start > 0) {
    const spaceAfter = body.indexOf(' ', start);
    if (spaceAfter !== -1 && spaceAfter < bestPos) start = spaceAfter + 1;
  }
  if (end < body.length) {
    const spaceBefore = body.lastIndexOf(' ', end);
    if (spaceBefore > bestPos + bestTerm.length) end = spaceBefore;
  }
  let snippetText = body.slice(start, end).replace(/\n/g, ' ');
  const prefix = start > 0 ? '...' : '';
  const suffix = end < body.length ? '...' : '';
  snippetText = prefix + snippetText + suffix;
  return buildHighlightedSegments(snippetText, queryTerms);
}

export function buildHighlightedSegments(text: string, terms: string[]): SnippetSegment[] {
  if (terms.length === 0) return [{ text, highlight: false }];
  const textLower = text.toLowerCase();
  const ranges: { start: number; end: number }[] = [];
  for (const term of terms) {
    const t = term.toLowerCase();
    let searchFrom = 0;
    while (searchFrom < textLower.length) {
      const pos = textLower.indexOf(t, searchFrom);
      if (pos === -1) break;
      ranges.push({ start: pos, end: pos + t.length });
      searchFrom = pos + 1;
    }
  }
  if (ranges.length === 0) return [{ text, highlight: false }];
  ranges.sort((a, b) => a.start - b.start);
  const merged: { start: number; end: number }[] = [ranges[0]];
  for (let i = 1; i < ranges.length; i++) {
    const last = merged[merged.length - 1];
    if (ranges[i].start <= last.end) {
      last.end = Math.max(last.end, ranges[i].end);
    } else {
      merged.push(ranges[i]);
    }
  }
  const segments: SnippetSegment[] = [];
  let cursor = 0;
  for (const range of merged) {
    if (cursor < range.start) {
      segments.push({ text: text.slice(cursor, range.start), highlight: false });
    }
    segments.push({ text: text.slice(range.start, range.end), highlight: true });
    cursor = range.end;
  }
  if (cursor < text.length) {
    segments.push({ text: text.slice(cursor), highlight: false });
  }
  return segments;
}
