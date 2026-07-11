import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { getVersion } from '@tauri-apps/api/app';
import {
  readTextFile,
  writeTextFile,
  readFile,
  writeFile,
  readDir,
  remove,
  mkdir,
  rename,
  exists as fsExists,
  stat,
} from '@tauri-apps/plugin-fs';
import type {
  DirFileEntry,
  PlatformFS,
  NoteFile,
  FolderEntry,
  NotePreviewMeta,
} from './types';
import { IMAGE_EXTENSIONS } from '@futo-notes/shared';
import { noteParentDir, safeAppdataPath } from './pathSafety';
import { writeAtomicText } from './atomicWrite';
import type { AtomicWriteFS } from './atomicWrite';
import { isNotFound } from './fsErrors';
import { createImageFilename, isImageFilename } from '$shared/media/imageFiles';
import { createAppConfigStore } from './tauri/appConfig';
import type { AppConfig, AppConfigUpdates, PersistedTab, PersistedTabs } from './tauri/appConfig';
import { onFileChange, onMenuAction } from './tauri/events';
import { canDecodeImageUrl, imageMimeForExtension } from './tauri/imageUrls';
import { getNotesRoot, invalidateNotesRootCache } from './tauri/notesRoot';

export type { AppConfig, AppConfigUpdates, PersistedTab, PersistedTabs };
export { imageMimeForExtension, invalidateNotesRootCache, onFileChange, onMenuAction };

function dateToMs(d: Date | null | undefined): number {
  if (d) return d.getTime();
  return Date.now();
}

function withTimeout<T>(label: string, ms: number, p: Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const t = setTimeout(() => reject(new Error(`${label} timed out after ${ms}ms`)), ms);
    p.then(
      (v) => {
        clearTimeout(t);
        resolve(v);
      },
      (e) => {
        clearTimeout(t);
        reject(e);
      },
    );
  });
}

const FS_READ_TIMEOUT_MS = 8_000;

async function pruneEmptyAncestors(root: string, dir: string): Promise<void> {
  if (dir === root) return;
  let cursor = dir;
  for (let i = 0; i < 16; i++) {
    if (!cursor.startsWith(root) || cursor === root) return;
    try {
      const entries = await readDir(cursor);
      if (entries.length > 0) return;
      await remove(cursor);
    } catch {
      return;
    }
    const slash = cursor.lastIndexOf('/');
    if (slash <= root.length) return;
    cursor = cursor.slice(0, slash);
  }
}

let assetProtocolWorks: boolean | null = null;

const pluginFS: AtomicWriteFS = {
  writeTextFile,
  rename,
  mkdir,
  remove,
};

export const tauriFS: PlatformFS = {
  async listNoteFiles(): Promise<NoteFile[]> {
    const entries =
      await invoke<Array<{ name: string; mtimeMs: number; sizeBytes: number }>>(
        'fs_list_notes_with_meta',
      );
    return entries.map((e) => ({ name: e.name, mtime: e.mtimeMs, size: e.sizeBytes }));
  },

  async scanNotes(): Promise<NotePreviewMeta[]> {
    const metas = await invoke<
      Array<{
        id: string;
        title: string;
        folder: string;
        modifiedMs: number;
        preview: string;
        tags: string[];
      }>
    >('notes_scan');
    return metas.map((m) => ({
      id: m.id,
      title: m.title,
      preview: m.preview,
      modificationTime: m.modifiedMs,
      tags: m.tags,
    }));
  },

  async seedIfEmpty(): Promise<number> {
    return invoke<number>('notes_seed_if_empty');
  },

  async readNote(id: string): Promise<string> {
    return invoke<string>('notes_read', { id });
  },

  async writeNote(id: string, content: string, modifiedAtMs?: number): Promise<number> {
    const modifiedAt =
      typeof modifiedAtMs === 'number' && Number.isFinite(modifiedAtMs) && modifiedAtMs >= 0
        ? Math.trunc(modifiedAtMs)
        : null;
    return await invoke<number>('notes_write', {
      id,
      content,
      modifiedAtMs: modifiedAt,
    });
  },

  async deleteNoteFile(id: string): Promise<void> {
    await invoke('notes_delete', { id });
    const root = await getNotesRoot();
    await pruneEmptyAncestors(root, noteParentDir(root, id));
  },

  async deleteAllContent(): Promise<void> {
    const root = await getNotesRoot();
    const entries = await readDir(root);
    await Promise.all(
      entries.filter((e) => e.name).map((e) => remove(`${root}/${e.name}`, { recursive: true })),
    );
  },

  async noteExists(id: string): Promise<boolean> {
    return invoke<boolean>('notes_exists', { id });
  },

  async createNote(
    folder: string,
    title: string,
    content: string,
  ): Promise<{ id: string; mtime: number }> {
    // Rust resolves the id collision (`-2`, `-3`, …) and writes the content in
    // one blocking call, suppressing the watcher echo for the resolved id.
    const r = await invoke<{ id: string; modifiedMs: number }>('notes_create', {
      title,
      folder,
      content,
    });
    return { id: r.id, mtime: r.modifiedMs };
  },

  async renameNote(oldId: string, newId: string): Promise<string> {
    // Explicit old→new relocation (atomic rename, preserves mtime). Rust
    // resolves any collision and suppresses both filename echoes. Returns
    // the final, collision-resolved id.
    return invoke<string>('notes_rename', { oldId, newId });
  },

  async readAppData(path: string): Promise<string | null> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, path);
    try {
      const present = await withTimeout(`exists(${path})`, FS_READ_TIMEOUT_MS, fsExists(fullPath));
      if (!present) return null;
      return await withTimeout(`readAppData(${path})`, FS_READ_TIMEOUT_MS, readTextFile(fullPath));
    } catch (err) {
      if (isNotFound(err)) return null;
      throw err;
    }
  },

  async writeAppData(path: string, content: string): Promise<void> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, path);
    await writeAtomicText(fullPath, content, pluginFS);
  },

  async deleteAppData(path: string): Promise<void> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, path);
    try {
      await remove(fullPath);
    } catch (err) {
      if (!isNotFound(err)) throw err;
    }
  },

  async listAppData(dir: string): Promise<string[]> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, dir);
    try {
      const entries = await readDir(fullPath);
      return entries.map((e) => e.name);
    } catch (err) {
      if (isNotFound(err)) return [];
      throw err;
    }
  },

  async readBinaryAppData(path: string): Promise<ArrayBuffer | null> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, path);
    if (!(await fsExists(fullPath))) return null;
    try {
      const bytes = await readFile(fullPath);
      return bytes.buffer as ArrayBuffer;
    } catch (err) {
      if (isNotFound(err)) return null;
      throw err;
    }
  },

  async writeBinaryAppData(path: string, data: ArrayBuffer): Promise<void> {
    const root = await getNotesRoot();
    const fullPath = safeAppdataPath(root, path);
    const dir = fullPath.substring(0, fullPath.lastIndexOf('/'));
    await mkdir(dir, { recursive: true });
    await writeFile(fullPath, new Uint8Array(data));
  },

  async listDirFiles(): Promise<DirFileEntry[]> {
    const root = await getNotesRoot();
    const entries = await readDir(root);
    const fileEntries = entries.filter((e) => e.isFile && e.name);
    const results = await Promise.all(
      fileEntries.map(async (entry) => {
        try {
          const meta = await stat(`${root}/${entry.name}`);
          return {
            name: entry.name!,
            size: meta.size,
            mtime: dateToMs(meta.mtime),
          } as DirFileEntry;
        } catch {
          return null;
        }
      }),
    );
    return results.filter((e): e is DirFileEntry => e !== null);
  },

  async deleteFile(filename: string): Promise<void> {
    if (filename.includes('..') || filename.includes('/') || filename.includes('\\')) {
      throw new Error('invalid filename');
    }
    const root = await getNotesRoot();
    await remove(`${root}/${filename}`);
  },

  async saveImage(sourcePath: string): Promise<string> {
    return invoke<string>('fs_save_image', { sourcePath });
  },

  async saveImageBytes(data: ArrayBuffer, ext: string): Promise<string> {
    const filename = createImageFilename(ext);
    const root = await getNotesRoot();
    await writeFile(`${root}/${filename}`, new Uint8Array(data));
    return filename;
  },

  async getImageUrl(filename: string): Promise<string> {
    if (!isImageFilename(filename)) {
      throw new Error('not an image filename');
    }
    if (filename.includes('..') || filename.includes('/') || filename.includes('\\')) {
      throw new Error('invalid filename');
    }
    const root = await getNotesRoot();
    const assetUrl = convertFileSrc(`${root}/${filename}`);
    if (assetProtocolWorks === null) {
      assetProtocolWorks = await canDecodeImageUrl(assetUrl);
    }
    if (assetProtocolWorks) return assetUrl;

    const bytes = await readFile(`${root}/${filename}`);
    const ext = filename.split('.').pop()?.toLowerCase() ?? 'png';
    const mime = imageMimeForExtension(ext);
    return URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: mime }));
  },

  async getAppVersion(): Promise<string> {
    return getVersion();
  },

  getPlatformName(): string {
    return 'tauri';
  },

  async pickImage(): Promise<string | null> {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({
      multiple: false,
      filters: [{ name: 'Images', extensions: [...IMAGE_EXTENSIONS] }],
    });
    return typeof picked === 'string' ? picked : null;
  },

  async listFolders(): Promise<FolderEntry[]> {
    return invoke<FolderEntry[]>('fs_list_folders');
  },

  async createFolder(path: string): Promise<void> {
    await invoke<string>('notes_create_folder', { path });
  },

  async renameFolder(fromPath: string, toPath: string): Promise<void> {
    await invoke('notes_rename_folder', { from: fromPath, to: toPath });
  },

  async deleteFolder(path: string): Promise<void> {
    await invoke('notes_delete_folder', { path });
  },

  async deleteNoteToTrash(id: string): Promise<void> {
    await invoke('notes_delete_to_trash', { id });
  },
};

const appConfig = createAppConfigStore({
  storage: tauriFS,
  invalidateNotesRoot: invalidateNotesRootCache,
});

export const getConfig = appConfig.getConfig;
export const saveConfig = appConfig.saveConfig;
export const loadOpenFoldersConfig = appConfig.loadOpenFoldersConfig;
export const setNotesDir = appConfig.setNotesDir;
