import type { NotePreview } from '$shared/types/note';
import { getFS, isTauri } from '$lib/platform';
import {
  hasCaseInsensitiveSiblingCollision,
  isValidFolderName,
  MAX_FOLDER_DEPTH,
  validateFolderName,
} from '$lib/rules';

function folderPathComponents(relPath: string): number {
  const trimmed = relPath.replace(/^\/+|\/+$/g, '');
  if (!trimmed) return 0;
  return trimmed.split('/').filter(Boolean).length;
}

let openFolders = $state<Set<string>>(loadOpenFoldersFromStorage());

let emptyFolders = $state<Set<string>>(new Set());

let dragHoverExpanded = $state<Set<string>>(new Set());

const OPEN_FOLDERS_KEY = 'futo-notes:openFolders';

function loadOpenFoldersFromStorage(): Set<string> {
  if (typeof localStorage === 'undefined') return new Set();
  try {
    const raw = localStorage.getItem(OPEN_FOLDERS_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) return new Set(parsed.filter((s) => typeof s === 'string'));
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
  return new Set();
}

function persistOpenFolders(): void {
  const arr = [...openFolders];
  if (typeof localStorage !== 'undefined') {
    try {
      localStorage.setItem(OPEN_FOLDERS_KEY, JSON.stringify(arr));
    } catch {
      /* Intentionally ignored: the operation is best-effort. */
    }
  }
  if (isTauri) {
    void import('$lib/platform/tauri')
      .then(({ saveConfig }) => {
        saveConfig({ openFolders: arr }).catch((err) => {
          console.warn('Failed to persist open folders:', err);
        });
      })
      .catch(() => {
        /* non-Tauri or import failed */
      });
  }
}

async function hydrateOpenFoldersFromConfig(): Promise<void> {
  if (!isTauri) return;
  try {
    const { loadOpenFoldersConfig } = await import('$lib/platform/tauri');
    const stored = await loadOpenFoldersConfig();
    if (stored === null) {
      if (openFolders.size > 0) persistOpenFolders();
      return;
    }
    openFolders = new Set(stored);
    if (typeof localStorage !== 'undefined') {
      try {
        localStorage.setItem(OPEN_FOLDERS_KEY, JSON.stringify(stored));
      } catch {
        /* quota */
      }
    }
  } catch {
    /* Intentionally ignored: the operation is best-effort. */
  }
}

if (typeof window !== 'undefined') {
  void hydrateOpenFoldersFromConfig();
}

export function isFolderOpen(path: string): boolean {
  return openFolders.has(path) || dragHoverExpanded.has(path);
}

export function toggleFolderOpen(path: string): void {
  const next = new Set(openFolders);
  if (next.has(path)) next.delete(path);
  else next.add(path);
  openFolders = next;
  persistOpenFolders();
}

export function setFolderOpen(path: string, open: boolean): void {
  if (openFolders.has(path) === open) return;
  const next = new Set(openFolders);
  if (open) next.add(path);
  else next.delete(path);
  openFolders = next;
  persistOpenFolders();
}

function ancestorFolders(path: string): string[] {
  const parts = path.split('/').filter(Boolean);
  const ancestors: string[] = [];
  for (let i = 1; i <= parts.length; i++) {
    ancestors.push(parts.slice(0, i).join('/'));
  }
  return ancestors;
}

export function openFolderAndAncestors(path: string): void {
  if (!path) return;
  const next = new Set(openFolders);
  let changed = false;
  for (const folder of ancestorFolders(path)) {
    if (next.has(folder)) continue;
    next.add(folder);
    changed = true;
  }
  if (!changed) return;
  openFolders = next;
  persistOpenFolders();
}

function rebasePathSet(paths: Set<string>, fromPath: string, toPath: string): Set<string> {
  const next = new Set<string>();
  for (const path of paths) {
    if (path === fromPath) {
      next.add(toPath);
    } else if (path.startsWith(`${fromPath}/`)) {
      next.add(`${toPath}/${path.slice(fromPath.length + 1)}`);
    } else {
      next.add(path);
    }
  }
  return next;
}

export function setDragHoverExpanded(path: string, expanded: boolean): void {
  if (dragHoverExpanded.has(path) === expanded) return;
  const next = new Set(dragHoverExpanded);
  if (expanded) next.add(path);
  else next.delete(path);
  dragHoverExpanded = next;
}

export function clearDragHoverExpanded(): void {
  if (dragHoverExpanded.size === 0) return;
  dragHoverExpanded = new Set();
}

export function getEmptyFolders(): ReadonlySet<string> {
  return emptyFolders;
}

export async function refreshEmptyFolders(notes: NotePreview[]): Promise<void> {
  const fs = getFS();
  let entries: { path: string }[];
  try {
    if (fs.listFolders) {
      entries = await fs.listFolders();
    } else {
      entries = [];
    }
  } catch {
    entries = [];
  }
  const allDirs = new Set(entries.map((e) => e.path));
  const populated = new Set<string>();
  for (const note of notes) {
    const components = note.id.split('/');
    for (let i = 1; i < components.length; i++) {
      populated.add(components.slice(0, i).join('/'));
    }
  }
  const empty = new Set<string>();
  for (const dir of allDirs) {
    if (!populated.has(dir)) empty.add(dir);
  }
  emptyFolders = empty;
}

export interface FolderNode {
  type: 'folder';
  path: string;
  name: string;
  depth: number;
  isEmpty: boolean;
  children: TreeNode[];
}

export interface NoteNode {
  type: 'note';
  note: NotePreview;
  depth: number;
  parentPath: string;
}

export type TreeNode = FolderNode | NoteNode;

export interface EmptyFolderPlaceholderNode {
  type: 'empty';
  parentPath: string;
  depth: number;
}

export type FlatNode = TreeNode | EmptyFolderPlaceholderNode;

export function buildFolderTree(notes: NotePreview[]): TreeNode[] {
  const folders = new Map<string, FolderNode>();
  const ensureFolder = (path: string, isEmpty: boolean): FolderNode => {
    let node = folders.get(path);
    if (!node) {
      const components = path.split('/');
      const name = components[components.length - 1];
      node = {
        type: 'folder',
        path,
        name,
        depth: components.length - 1,
        isEmpty,
        children: [],
      };
      folders.set(path, node);
    } else if (!isEmpty) {
      node.isEmpty = false;
    }
    return node;
  };

  const roots: TreeNode[] = [];

  for (const path of emptyFolders) {
    const components = path.split('/');
    for (let i = 1; i <= components.length; i++) {
      const ancestor = components.slice(0, i).join('/');
      ensureFolder(ancestor, true);
    }
  }

  const seenIds = new Set<string>();
  for (const note of notes) {
    if (seenIds.has(note.id)) continue;
    seenIds.add(note.id);
    const components = note.id.split('/');
    let parent: FolderNode | null = null;
    for (let i = 1; i < components.length; i++) {
      const folderPath = components.slice(0, i).join('/');
      const folder = ensureFolder(folderPath, false);
      if (parent) {
        if (!parent.children.includes(folder)) parent.children.push(folder);
      } else {
        if (!roots.includes(folder)) roots.push(folder);
      }
      parent = folder;
    }
    const noteNode: NoteNode = {
      type: 'note',
      note,
      depth: components.length - 1,
      parentPath: parent?.path ?? '',
    };
    if (parent) parent.children.push(noteNode);
    else roots.push(noteNode);
  }

  for (const folder of folders.values()) {
    if (folder.depth === 0) {
      if (!roots.includes(folder)) roots.push(folder);
      continue;
    }
    const components = folder.path.split('/');
    const parentPath = components.slice(0, -1).join('/');
    const parent = folders.get(parentPath);
    if (parent && !parent.children.includes(folder)) {
      parent.children.push(folder);
    }
  }

  sortLevel(roots);
  return roots;
}

function sortLevel(nodes: TreeNode[]): void {
  nodes.sort((a, b) => {
    if (a.type === 'folder' && b.type === 'note') return -1;
    if (a.type === 'note' && b.type === 'folder') return 1;
    if (a.type === 'folder' && b.type === 'folder') {
      return a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    }
    return 0;
  });
  for (const n of nodes) {
    if (n.type === 'folder') sortLevel(n.children);
  }
}

export function flattenTree(tree: TreeNode[]): FlatNode[] {
  const out: FlatNode[] = [];
  const walk = (nodes: TreeNode[]) => {
    for (const n of nodes) {
      out.push(n);
      if (n.type === 'folder' && isFolderOpen(n.path)) {
        if (n.children.length === 0) {
          out.push({ type: 'empty', parentPath: n.path, depth: n.depth + 1 });
        } else {
          walk(n.children);
        }
      }
    }
  };
  walk(tree);
  return out;
}

export interface CreateFolderResult {
  ok: boolean;
  path?: string;
  error?: string;
}

export function validateNewFolderName(
  parentPath: string,
  name: string,
  siblings: Iterable<string>,
): string | null {
  if (!isValidFolderName(name)) {
    const issues = validateFolderName(name);
    return issues[0]?.message ?? 'Invalid folder name';
  }
  if (hasCaseInsensitiveSiblingCollision(name, siblings)) {
    return 'A folder with this name already exists';
  }
  const fullPath = parentPath ? `${parentPath}/${name}` : name;
  if (folderPathComponents(fullPath) > MAX_FOLDER_DEPTH) {
    return `Folder depth cannot exceed ${MAX_FOLDER_DEPTH}`;
  }
  return null;
}

export async function createFolder(
  parentPath: string,
  name: string,
  siblings: Iterable<string>,
): Promise<CreateFolderResult> {
  const validationError = validateNewFolderName(parentPath, name, siblings);
  if (validationError !== null) {
    return { ok: false, error: validationError };
  }
  const fullPath = parentPath ? `${parentPath}/${name}` : name;
  try {
    const fs = getFS();
    if (fs.createFolder) {
      await fs.createFolder(fullPath);
    }
    openFolderAndAncestors(fullPath);
    return { ok: true, path: fullPath };
  } catch (err) {
    return { ok: false, error: (err as Error).message ?? 'Failed to create folder' };
  }
}

export async function renameOrMoveFolder(
  fromPath: string,
  toPath: string,
  siblings: Iterable<string>,
): Promise<{ ok: boolean; error?: string }> {
  if (fromPath === toPath) return { ok: true };
  const components = toPath.split('/');
  if (folderPathComponents(toPath) > MAX_FOLDER_DEPTH) {
    return { ok: false, error: `Folder depth cannot exceed ${MAX_FOLDER_DEPTH}` };
  }
  for (const c of components) {
    if (!isValidFolderName(c)) {
      const issues = validateFolderName(c);
      return { ok: false, error: issues[0]?.message ?? 'Invalid folder name' };
    }
  }
  const newName = components[components.length - 1];
  if (hasCaseInsensitiveSiblingCollision(newName, siblings)) {
    return { ok: false, error: `A folder named "${newName}" already exists at this level` };
  }
  try {
    const fs = getFS();
    if (fs.renameFolder) {
      await fs.renameFolder(fromPath, toPath);
    }
    openFolders = rebasePathSet(openFolders, fromPath, toPath);
    openFolderAndAncestors(toPath);
    persistOpenFolders();
    emptyFolders = rebasePathSet(emptyFolders, fromPath, toPath);
    return { ok: true };
  } catch (err) {
    return { ok: false, error: (err as Error).message ?? 'Failed to rename folder' };
  }
}

export async function deleteFolder(path: string): Promise<{ ok: boolean; error?: string }> {
  try {
    const fs = getFS();
    if (fs.deleteFolder) {
      await fs.deleteFolder(path);
    }
    const nextOpen = new Set(
      [...openFolders].filter((p) => p !== path && !p.startsWith(`${path}/`)),
    );
    if (nextOpen.size !== openFolders.size) {
      openFolders = nextOpen;
      persistOpenFolders();
    }
    const nextEmpty = new Set(
      [...emptyFolders].filter((p) => p !== path && !p.startsWith(`${path}/`)),
    );
    if (nextEmpty.size !== emptyFolders.size) {
      emptyFolders = nextEmpty;
    }
    return { ok: true };
  } catch (err) {
    return { ok: false, error: (err as Error).message ?? 'Failed to delete folder' };
  }
}
