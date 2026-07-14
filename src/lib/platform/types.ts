export interface NoteFile {
  name: string;
  mtime: number;
  size: number;
}

export interface NotePreviewMeta {
  id: string;
  title: string;
  preview: string;
  modificationTime: number;
  tags: string[];
}

export interface FileChangeEvent {
  type: 'add' | 'change' | 'unlink' | 'rename';
  filename: string;
  from?: string;
}

export interface DirFileEntry {
  name: string;
  size: number;
  mtime: number;
}

export interface FolderEntry {
  path: string;
}

export interface FileSystem {
  listNoteFiles(): Promise<NoteFile[]>;
  scanNotes(): Promise<NotePreviewMeta[]>;
  seedIfEmpty(): Promise<number>;
  readNote(id: string): Promise<string>;
  writeNote(id: string, content: string, modifiedAtMs?: number): Promise<number>;
  /** Permanently delete a note (no trash routing). Mobile's note delete flow
   *  uses this directly; desktop's goes through `deleteNoteToTrash` instead,
   *  falling back to this when unimplemented. */
  deleteNoteFile(id: string): Promise<void>;
  noteExists(id: string): Promise<boolean>;

  readAppData(path: string): Promise<string | null>;
  writeAppData(path: string, content: string): Promise<void>;
  deleteAppData(path: string): Promise<void>;
  listAppData(dir: string): Promise<string[]>;

  listDirFiles(): Promise<DirFileEntry[]>;
  deleteFile(filename: string): Promise<void>;

  saveImage(sourcePath: string): Promise<string>;
  saveImageBytes?(data: ArrayBuffer, ext: string): Promise<string>;
  getImageUrl(filename: string): Promise<string>;

  getAppVersion(): Promise<string>;
  getPlatformName(): string;

  deleteAllContent(): Promise<void>;

  listFolders(): Promise<FolderEntry[]>;
  createFolder(path: string): Promise<void>;
  renameFolder(fromPath: string, toPath: string): Promise<void>;
  deleteFolder(path: string): Promise<void>;
  /** Create a note from a folder (`""` = root) + title with its initial
   *  `content` written atomically, resolving id collisions (`-2`, `-3`, …).
   *  Returns the final id + the created file's mtime. Atomic-create: a write
   *  failure leaves no zero-byte orphan behind. */
  createNote(
    folder: string,
    title: string,
    content: string,
  ): Promise<{ id: string; mtime: number }>;
  /** Rename/move a note from one ID to another (both relative paths without
   *  `.md`), resolving id collisions. Atomic where the platform supports it
   *  (preserves mtime). Returns the final, collision-resolved id. */
  renameNote(oldId: string, newId: string): Promise<string>;
  /** Delete a note routed through the system trash on desktop (recoverable).
   *  Wired to the app's note delete flow via `deleteNoteFileToTrash`
   *  (`src/features/notes/noteFiles.ts`), which falls back to `deleteNoteFile` (permanent)
   *  on platforms that don't implement this. */
  deleteNoteToTrash?(id: string): Promise<void>;
}

export interface NativeCapabilities {
  readBinaryAppData?(path: string): Promise<ArrayBuffer | null>;
  writeBinaryAppData?(path: string, data: ArrayBuffer): Promise<void>;

  pickImage?(): Promise<string | null>;
}

export interface PlatformFS extends FileSystem, NativeCapabilities {}

export type PlatformName = 'tauri' | 'web';
