import { Events } from './events';
import { TFile, noteIdFromPath, tfileFromNoteId } from './tfile';
import { getAllNotes, getNoteById } from '../notes.svelte';

export interface TagCache { tag: string; position: { start: { line: number; col: number; offset: number }; end: { line: number; col: number; offset: number } } }
export interface LinkCache { link: string; original: string; displayText?: string; position: TagCache['position'] }
export interface CachedMetadata {
  tags?: TagCache[];
  links?: LinkCache[];
  frontmatter?: Record<string, unknown>;
}

// Frontmatter parser deferred to a later phase. For now we surface tags
// (FUTO already extracts them) and stub the rest.

export class MetadataCache extends Events {
  getFileCache(file: TFile): CachedMetadata | null {
    const id = noteIdFromPath(file.path);
    const note = getNoteById(id);
    if (!note) return null;
    const tags: TagCache[] = (note.tags ?? []).map((tag) => ({
      tag: `#${tag}`,
      position: zeroPos,
    }));
    return { tags };
  }

  // Resolve a wikilink-style linkpath to a TFile. Obsidian's algorithm:
  //   1. exact path match (with or without .md)
  //   2. basename match anywhere in the vault (Obsidian's "shortest path that
  //      uniquely matches" — for plugin-shim purposes, first basename match is
  //      good enough)
  getFirstLinkpathDest(linkpath: string, _sourcePath: string): TFile | null {
    if (!linkpath) return null;
    // Strip optional .md, fragments, and aliases.
    const clean = linkpath.replace(/#.*$/, '').replace(/\|.*$/, '').replace(/\.md$/i, '').trim();
    if (!clean) return null;
    const all = getAllNotes();
    // 1. Exact id match (path under the vault, e.g. "Specs/Foo")
    const exact = all.find((n) => n.id === clean);
    if (exact) return tfileFromNoteId(exact.id, exact.modificationTime);
    // 2. Basename match — Obsidian permits the link text to be just the
    //    leaf basename. Try that.
    const leaf = clean.includes('/') ? (clean.split('/').pop() ?? clean) : clean;
    const byBasename = all.find((n) => {
      const id = n.id;
      const idLeaf = id.includes('/') ? (id.split('/').pop() ?? id) : id;
      return idLeaf === leaf;
    });
    if (byBasename) return tfileFromNoteId(byBasename.id, byBasename.modificationTime);
    return null;
  }

  fileToLinktext(file: TFile, _sourcePath: string, _omitMdExt = true): string {
    return file.basename;
  }

  resolvedLinks: Record<string, Record<string, number>> = {};
  unresolvedLinks: Record<string, Record<string, number>> = {};
}

const zeroPos = {
  start: { line: 0, col: 0, offset: 0 },
  end: { line: 0, col: 0, offset: 0 },
};
