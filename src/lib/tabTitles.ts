import type { Tab } from './tabsStore.svelte';
import { idLeaf } from './platform/pathSafety';

type NoteTitleLookup = (id: string) => { title: string } | undefined;

export function titleForTab(tab: Pick<Tab, 'noteId'>, lookup: NoteTitleLookup): string {
  const id = tab.noteId;
  if (id === null) return 'Home';
  if (id === 'new') return 'New note';
  const title = lookup(id)?.title;
  if (title) return title.split('/').pop() || title;
  return idLeaf(id);
}
