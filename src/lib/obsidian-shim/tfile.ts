// Obsidian's TFile/TFolder/TAbstractFile types — minimal version backed by FUTO note IDs.
// In Obsidian, `path` is the vault-relative path like "Specs/foo.md".
// FUTO uses the same convention: note `id` is the path-without-`.md`.

export interface TAbstractFile {
  name: string;
  path: string;
  parent: TFolder | null;
}

export class TFile implements TAbstractFile {
  name: string;
  path: string;
  parent: TFolder | null;
  basename: string;
  extension: string;
  stat: { ctime: number; mtime: number; size: number };

  constructor(opts: {
    name: string;
    path: string;
    parent: TFolder | null;
    basename: string;
    extension: string;
    stat?: { ctime: number; mtime: number; size: number };
  }) {
    this.name = opts.name;
    this.path = opts.path;
    this.parent = opts.parent;
    this.basename = opts.basename;
    this.extension = opts.extension;
    this.stat = opts.stat ?? { ctime: 0, mtime: 0, size: 0 };
  }
}

export class TFolder implements TAbstractFile {
  name: string;
  path: string;
  parent: TFolder | null;
  children: TAbstractFile[] = [];

  constructor(opts: { name: string; path: string; parent: TFolder | null }) {
    this.name = opts.name;
    this.path = opts.path;
    this.parent = opts.parent;
  }

  isRoot(): boolean {
    return this.parent === null;
  }
}

/** Build a TFile from a FUTO note id ("Specs/foo") + mtime. */
export function tfileFromNoteId(id: string, mtime: number, size = 0): TFile {
  const slash = id.lastIndexOf('/');
  const leaf = slash >= 0 ? id.slice(slash + 1) : id;
  const parentPath = slash >= 0 ? id.slice(0, slash) : '';
  return new TFile({
    name: `${leaf}.md`,
    path: `${id}.md`,
    parent: parentPath ? new TFolder({ name: parentPath.split('/').pop() ?? '', path: parentPath, parent: null }) : null,
    basename: leaf,
    extension: 'md',
    stat: { ctime: mtime, mtime, size },
  });
}

/** Inverse: TFile path → FUTO id. */
export function noteIdFromPath(path: string): string {
  return path.replace(/\.md$/i, '');
}
