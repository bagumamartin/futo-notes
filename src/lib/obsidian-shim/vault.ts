import { Events } from './events';
import { TFile, TFolder, tfileFromNoteId, noteIdFromPath } from './tfile';
import {
  getAllNotes,
  getNoteById,
  createNote,
  updateNote,
  deleteNote,
} from '../notes.svelte';
import { readNote as readNoteFile } from '../fileSystem';

// Vault backs onto FUTO's note layer. Obsidian's API exposes:
//   - read/create/modify/delete/rename
//   - getAbstractFileByPath(path)
//   - getMarkdownFiles()
//   - on('create' | 'modify' | 'delete' | 'rename', cb)
//
// FUTO's `id` is the note path without `.md`; Obsidian's `path` includes `.md`.
// We translate at the boundary.

export class Vault extends Events {
  configDir = '.obsidian'; // plugins read this; not actually used by FUTO

  constructor() {
    super();
    // Bridge FUTO's notesCache changes into vault.on('create'|'modify'|'delete'|'rename'),
    // which Recent Files, Templater, etc. listen for. Cheap polling — diff every 1s.
    if (typeof window !== 'undefined') {
      let snapshot = new Map(getAllNotes().map((n) => [n.id, n.modificationTime]));
      const tick = () => {
        const current = new Map(getAllNotes().map((n) => [n.id, n.modificationTime]));
        // creates: in current, not in snapshot
        for (const [id, mtime] of current) {
          if (!snapshot.has(id)) {
            this.trigger('create', tfileFromNoteId(id, mtime));
          } else if (snapshot.get(id) !== mtime) {
            this.trigger('modify', tfileFromNoteId(id, mtime));
          }
        }
        // deletes: in snapshot, not in current
        for (const [id] of snapshot) {
          if (!current.has(id)) {
            this.trigger('delete', tfileFromNoteId(id, 0));
          }
        }
        snapshot = current;
      };
      setInterval(tick, 1000);
    }
  }

  getMarkdownFiles(): TFile[] {
    return getAllNotes().map((n) => tfileFromNoteId(n.id, n.modificationTime));
  }

  getFiles(): TFile[] {
    return this.getMarkdownFiles();
  }

  getAllLoadedFiles(): Array<TFile | TFolder> {
    // Plugins use this to scan both files and folders. We return files only
    // for v1 — folders would require traversing folders.svelte's tree.
    return this.getMarkdownFiles();
  }

  getFolderByPath(_path: string): TFolder | null {
    return null; // No-folder model in v1
  }

  getRoot(): TFolder {
    return new TFolder({ name: '', path: '', parent: null });
  }

  getAbstractFileByPath(path: string): TFile | TFolder | null {
    const id = noteIdFromPath(path);
    const note = getNoteById(id);
    if (note) return tfileFromNoteId(note.id, note.modificationTime);
    return null;
  }

  getFileByPath(path: string): TFile | null {
    const f = this.getAbstractFileByPath(path);
    return f instanceof TFile ? f : null;
  }

  async read(file: TFile): Promise<string> {
    return readNoteFile(noteIdFromPath(file.path));
  }

  async cachedRead(file: TFile): Promise<string> {
    return this.read(file);
  }

  async create(path: string, data: string): Promise<TFile> {
    const id = noteIdFromPath(path);
    const result = await createNote(id, data);
    this.trigger('create', tfileFromNoteId(result.id, result.mtime));
    return tfileFromNoteId(result.id, result.mtime);
  }

  async modify(file: TFile, data: string): Promise<void> {
    const id = noteIdFromPath(file.path);
    const result = await updateNote(id, '', data);
    this.trigger('modify', tfileFromNoteId(result.id, result.mtime));
  }

  async delete(file: TFile, _force?: boolean): Promise<void> {
    const id = noteIdFromPath(file.path);
    await deleteNote(id);
    this.trigger('delete', file);
  }

  async trash(file: TFile, _system?: boolean): Promise<void> {
    return this.delete(file);
  }

  async rename(file: TFile, newPath: string): Promise<void> {
    const oldId = noteIdFromPath(file.path);
    const newId = noteIdFromPath(newPath);
    const body = await readNoteFile(oldId);
    await updateNote(newId, '', body, oldId);
    const newFile = tfileFromNoteId(newId, Date.now());
    this.trigger('rename', newFile, file.path);
  }

  // Plugins sometimes call this to persist data scoped to the plugin.
  // We route plugin data through a dedicated namespace in the shim, not via vault.
  // Stubbed to avoid throwing.
  async adapter() {
    return {};
  }

  // Obsidian-undocumented config probe used by Minimal Settings, Style Settings,
  // etc. Returns null/undefined for everything; plugins fall back to defaults.
  getConfig(_key: string): unknown { return undefined; }
  setConfig(_key: string, _value: unknown): void {}

  // Vault config dir (".obsidian" by default). Some plugins read it to find
  // sibling-plugin data; the empty plugins/internalPlugins on App make any
  // probe land on a "not installed" branch.
  getName(): string { return 'futo-notes'; }
}
