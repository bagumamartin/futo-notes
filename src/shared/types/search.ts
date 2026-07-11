import type { NotePreview } from './note';

export interface SnippetSegment {
  text: string;
  highlight: boolean;
}

export interface SearchResultItem {
  note: NotePreview;
  snippet: SnippetSegment[] | null;
  source?: 'keyword' | 'vector' | 'both';
}
