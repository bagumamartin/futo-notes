import { getFS } from '$lib/platform';
import type { NotePreview } from '$shared/types/note';

let emptyFolders = $state<Set<string>>(new Set());

export function getEmptyFolders(): ReadonlySet<string> {
  return emptyFolders;
}

export async function refreshEmptyFolders(notes: NotePreview[]): Promise<void> {
  let entries: { path: string }[] = [];
  try {
    entries = (await getFS().listFolders?.()) ?? [];
  } catch {
    // A failed directory scan should leave the note-derived tree usable.
  }

  const populatedFolders = new Set<string>();
  for (const note of notes) {
    const components = note.id.split('/');
    for (let index = 1; index < components.length; index++) {
      populatedFolders.add(components.slice(0, index).join('/'));
    }
  }
  emptyFolders = new Set(
    entries.map((entry) => entry.path).filter((path) => !populatedFolders.has(path)),
  );
}

export function rebaseEmptyFolders(fromPath: string, toPath: string): void {
  emptyFolders = new Set(
    [...emptyFolders].map((path) => {
      if (path === fromPath) return toPath;
      if (path.startsWith(`${fromPath}/`)) return `${toPath}/${path.slice(fromPath.length + 1)}`;
      return path;
    }),
  );
}

export function removeEmptyFolderTree(path: string): void {
  emptyFolders = new Set(
    [...emptyFolders].filter((item) => item !== path && !item.startsWith(`${path}/`)),
  );
}
