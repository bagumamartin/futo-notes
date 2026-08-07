<script lang="ts">
  import { idLeaf } from '$lib/platform/pathSafety';
  import { formatRelativeTime } from '$shared/time/formatRelativeTime';

  import type { NoteNode } from './folderTree';

  interface Props {
    node: NoteNode;
    indentPixels: number;
    selected: boolean;
    onselect: (event: MouseEvent) => void;
    oncontextmenu: (event: MouseEvent) => void;
    ondragstart: (event: DragEvent) => void;
    ondragend: () => void;
    ondragover: (event: DragEvent) => void;
    ondrop: (event: DragEvent) => void;
  }

  let {
    node,
    indentPixels,
    selected,
    onselect,
    oncontextmenu,
    ondragstart,
    ondragend,
    ondragover,
    ondrop,
  }: Props = $props();

  // `preview` and `modificationTime` already ride along on every notesCache
  // entry (notes.svelte.ts) — the row used to render only the title and drop
  // both on the floor. Rendering them costs no new plumbing and no new I/O.
  const preview = $derived(node.note.preview.replace(/\s+/g, ' ').trim());
  const modified = $derived(
    node.note.modificationTime > 0 ? formatRelativeTime(node.note.modificationTime) : '',
  );
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<button
  type="button"
  class="note-row"
  class:selected
  style="--indent: {node.depth * indentPixels}px"
  onclick={onselect}
  onauxclick={(event) => {
    if (event.button !== 1) return;
    event.preventDefault();
    onselect(event);
  }}
  {oncontextmenu}
  draggable={true}
  {ondragstart}
  {ondragend}
  {ondragover}
  {ondrop}
  data-note-id={node.note.id}
>
  <span class="note-title">{idLeaf(node.note.title)}</span>
  <!-- Always rendered, even when empty, so rows keep a uniform height — a
       dense list whose rows jitter row-to-row reads as noise. -->
  <span class="note-preview-line">{preview}</span>
  <span class="note-time">{modified}</span>
</button>
