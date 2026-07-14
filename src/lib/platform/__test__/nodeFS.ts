import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { extractTags } from '$lib/rules';
import type { DirFileEntry, FolderEntry, NoteFile, NotePreviewMeta, PlatformFS } from '../types';

export interface TestPlatformFS extends PlatformFS {
  _cleanup(): void;
  _reset(): void;
}

interface NodeFsContext {
  getRoot: () => string;
}

type NoteMethods = Pick<
  PlatformFS,
  | 'listNoteFiles'
  | 'scanNotes'
  | 'readNote'
  | 'writeNote'
  | 'deleteNoteFile'
  | 'noteExists'
  | 'createNote'
  | 'renameNote'
  | 'seedIfEmpty'
  | 'deleteAllContent'
>;

type AppDataMethods = Pick<
  PlatformFS,
  | 'readAppData'
  | 'writeAppData'
  | 'deleteAppData'
  | 'listAppData'
  | 'listDirFiles'
  | 'deleteFile'
  | 'saveImage'
  | 'getImageUrl'
  | 'getAppVersion'
  | 'getPlatformName'
>;

type FolderMethods = Pick<
  PlatformFS,
  'listFolders' | 'createFolder' | 'renameFolder' | 'deleteFolder'
>;

function ensureParentDirectory(filePath: string): void {
  const directory = path.dirname(filePath);
  if (!fs.existsSync(directory)) fs.mkdirSync(directory, { recursive: true });
}

function walkMarkdownFiles(directory: string, base: string, output: NoteFile[]): void {
  if (!fs.existsSync(directory)) return;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue;
    const fullPath = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      walkMarkdownFiles(fullPath, base, output);
    } else if (entry.isFile() && entry.name.endsWith('.md')) {
      const relativePath = path.relative(base, fullPath).split(path.sep).join('/');
      const stat = fs.statSync(fullPath);
      output.push({ name: relativePath, mtime: stat.mtimeMs, size: stat.size });
    }
  }
}

function uniqueNoteId(root: string, baseId: string, excludeId?: string): string {
  const exists = (id: string): boolean => fs.existsSync(path.join(root, `${id}.md`));
  if (baseId === excludeId || !exists(baseId)) return baseId;
  let counter = 2;
  let candidate = `${baseId}-${counter}`;
  while (exists(candidate)) {
    counter += 1;
    candidate = `${baseId}-${counter}`;
  }
  return candidate;
}

function walkFolders(directory: string, base: string, output: FolderEntry[]): void {
  if (!fs.existsSync(directory)) return;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue;
    const fullPath = path.join(directory, entry.name);
    if (!entry.isDirectory()) continue;
    output.push({ path: path.relative(base, fullPath).split(path.sep).join('/') });
    walkFolders(fullPath, base, output);
  }
}

function createNoteMethods(context: NodeFsContext): NoteMethods {
  return {
    async listNoteFiles(): Promise<NoteFile[]> {
      const files: NoteFile[] = [];
      walkMarkdownFiles(context.getRoot(), context.getRoot(), files);
      return files;
    },
    async scanNotes(): Promise<NotePreviewMeta[]> {
      const files: NoteFile[] = [];
      const root = context.getRoot();
      walkMarkdownFiles(root, root, files);
      return files
        .map((file) => {
          const id = file.name.replace(/\.md$/, '');
          const slash = id.lastIndexOf('/');
          const content = fs.readFileSync(path.join(root, file.name), 'utf-8');
          return {
            id,
            title: slash === -1 ? id : id.slice(slash + 1),
            preview: content.slice(0, 100).replace(/\n/g, ' '),
            modificationTime: file.mtime,
            tags: extractTags(content).map((tag) => tag.replace(/^#/, '')),
          };
        })
        .sort((a, b) => b.modificationTime - a.modificationTime || a.id.localeCompare(b.id));
    },
    async readNote(id: string): Promise<string> {
      const filePath = path.join(context.getRoot(), `${id}.md`);
      // Match production: missing reads are empty and callers use noteExists
      // when absence must be distinguished from an intentionally empty note.
      if (!fs.existsSync(filePath)) return '';
      return fs.readFileSync(filePath, 'utf-8');
    },
    async writeNote(id: string, content: string, modifiedAtMs?: number): Promise<number> {
      const filePath = path.join(context.getRoot(), `${id}.md`);
      ensureParentDirectory(filePath);
      fs.writeFileSync(filePath, content, 'utf-8');
      if (modifiedAtMs !== undefined) {
        const timeSeconds = modifiedAtMs / 1000;
        fs.utimesSync(filePath, timeSeconds, timeSeconds);
      }
      return fs.statSync(filePath).mtimeMs;
    },
    async deleteNoteFile(id: string): Promise<void> {
      const root = context.getRoot();
      const filePath = path.join(root, `${id}.md`);
      if (fs.existsSync(filePath)) fs.unlinkSync(filePath);
      let directory = path.dirname(filePath);
      while (directory.startsWith(root) && directory !== root) {
        if (!fs.existsSync(directory) || fs.readdirSync(directory).length > 0) break;
        fs.rmdirSync(directory);
        directory = path.dirname(directory);
      }
    },
    async noteExists(id: string): Promise<boolean> {
      return fs.existsSync(path.join(context.getRoot(), `${id}.md`));
    },
    async createNote(
      folder: string,
      title: string,
      content: string,
    ): Promise<{ id: string; mtime: number }> {
      const root = context.getRoot();
      const wanted = folder ? `${folder}/${title}` : title;
      const id = uniqueNoteId(root, wanted);
      const filePath = path.join(root, `${id}.md`);
      ensureParentDirectory(filePath);
      fs.writeFileSync(filePath, content, 'utf-8');
      return { id, mtime: fs.statSync(filePath).mtimeMs };
    },
    async renameNote(oldId: string, newId: string): Promise<string> {
      const root = context.getRoot();
      const source = path.join(root, `${oldId}.md`);
      if (!fs.existsSync(source)) return oldId;
      const id = uniqueNoteId(root, newId, oldId);
      if (id !== oldId) {
        const destination = path.join(root, `${id}.md`);
        ensureParentDirectory(destination);
        fs.renameSync(source, destination);
      }
      return id;
    },
    async seedIfEmpty(): Promise<number> {
      return 0;
    },
    async deleteAllContent(): Promise<void> {
      const root = context.getRoot();
      if (!fs.existsSync(root)) return;
      for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
        if (!entry.name.startsWith('.')) {
          fs.rmSync(path.join(root, entry.name), { recursive: true, force: true });
        }
      }
    },
  };
}

function createAppDataMethods(context: NodeFsContext): AppDataMethods {
  return {
    async readAppData(relativePath: string): Promise<string | null> {
      const filePath = path.join(context.getRoot(), relativePath);
      return fs.existsSync(filePath) ? fs.readFileSync(filePath, 'utf-8') : null;
    },
    async writeAppData(relativePath: string, content: string): Promise<void> {
      const filePath = path.join(context.getRoot(), relativePath);
      ensureParentDirectory(filePath);
      fs.writeFileSync(filePath, content, 'utf-8');
    },
    async deleteAppData(relativePath: string): Promise<void> {
      const filePath = path.join(context.getRoot(), relativePath);
      if (fs.existsSync(filePath)) fs.unlinkSync(filePath);
    },
    async listAppData(directory: string): Promise<string[]> {
      const directoryPath = path.join(context.getRoot(), directory);
      return fs.existsSync(directoryPath) ? fs.readdirSync(directoryPath) : [];
    },
    async listDirFiles(): Promise<DirFileEntry[]> {
      const root = context.getRoot();
      if (!fs.existsSync(root)) return [];
      return fs
        .readdirSync(root)
        .map((name) => {
          const stat = fs.statSync(path.join(root, name));
          return stat.isFile() ? { name, size: stat.size, mtime: stat.mtimeMs } : null;
        })
        .filter((entry): entry is DirFileEntry => entry !== null);
    },
    async deleteFile(filename: string): Promise<void> {
      fs.unlinkSync(path.join(context.getRoot(), filename));
    },
    async saveImage(sourcePath: string): Promise<string> {
      const filename = path.basename(sourcePath);
      fs.copyFileSync(sourcePath, path.join(context.getRoot(), filename));
      return filename;
    },
    async getImageUrl(filename: string): Promise<string> {
      return `file://${path.join(context.getRoot(), filename)}`;
    },
    async getAppVersion(): Promise<string> {
      return '0.0.0-test';
    },
    getPlatformName(): string {
      return 'web';
    },
  };
}

function createFolderMethods(context: NodeFsContext): FolderMethods {
  return {
    async listFolders(): Promise<FolderEntry[]> {
      const folders: FolderEntry[] = [];
      walkFolders(context.getRoot(), context.getRoot(), folders);
      return folders;
    },
    async createFolder(folderPath: string): Promise<void> {
      fs.mkdirSync(path.join(context.getRoot(), folderPath), { recursive: true });
    },
    async renameFolder(fromPath: string, toPath: string): Promise<void> {
      const source = path.join(context.getRoot(), fromPath);
      const destination = path.join(context.getRoot(), toPath);
      if (!fs.existsSync(source)) return;
      ensureParentDirectory(destination);
      fs.renameSync(source, destination);
    },
    async deleteFolder(folderPath: string): Promise<void> {
      const directory = path.join(context.getRoot(), folderPath);
      if (fs.existsSync(directory)) fs.rmSync(directory, { recursive: true, force: true });
    },
  };
}

export function createNodeFS(): TestPlatformFS {
  let temporaryDirectory = fs.mkdtempSync(path.join(os.tmpdir(), 'futo-test-'));
  const context: NodeFsContext = { getRoot: () => temporaryDirectory };

  return {
    ...createNoteMethods(context),
    ...createAppDataMethods(context),
    ...createFolderMethods(context),
    _cleanup(): void {
      if (fs.existsSync(temporaryDirectory)) {
        fs.rmSync(temporaryDirectory, { recursive: true, force: true });
      }
    },
    _reset(): void {
      if (fs.existsSync(temporaryDirectory)) {
        fs.rmSync(temporaryDirectory, { recursive: true, force: true });
      }
      temporaryDirectory = fs.mkdtempSync(path.join(os.tmpdir(), 'futo-test-'));
    },
  };
}
