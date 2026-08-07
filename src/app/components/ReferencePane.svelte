<script lang="ts">
  import { getLocalNoteStore } from '$lib/localNoteStore';
  import MarkdownEditor from '$features/editor/MarkdownEditor.svelte';
  import type { NotePreview } from '$shared/types/note';

  interface Props {
    /** Note shown in the second column. Null renders the picker only. */
    noteId: string | null;
    notes: NotePreview[];
    onselect: (noteId: string | null) => void;
    onclose: () => void;
    /** Wikilinks clicked in here open in the PRIMARY pane, which is where all
     *  editing happens — following a link should not strand you in a
     *  read-only column. */
    onopenlink: (title: string, event: MouseEvent) => void;
  }

  let { noteId, notes, onselect, onclose, onopenlink }: Props = $props();

  let content = $state('');
  let loadError = $state('');
  let paneEl: HTMLElement | undefined = $state();

  const note = $derived(notes.find((candidate) => candidate.id === noteId) ?? null);
  // Reload when the note changes AND when the store reports a new modification
  // time for it (an edit landing from sync or from the primary pane), so the
  // reference column can't sit on a stale copy.
  const revision = $derived(`${noteId ?? ''}@${note?.modificationTime ?? 0}`);

  $effect(() => {
    const requested = noteId;
    void revision;
    if (!requested) {
      content = '';
      loadError = '';
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const store = await getLocalNoteStore();
        const text = await store.read(requested);
        if (cancelled) return;
        content = text;
        loadError = '';
      } catch (error) {
        if (cancelled) return;
        content = '';
        loadError = error instanceof Error ? error.message : String(error);
      }
    })();
    return () => {
      cancelled = true;
    };
  });
</script>

<section class="reference-pane" bind:this={paneEl} aria-label="Split view">
  <header class="reference-head">
    <select
      class="reference-picker"
      aria-label="Note shown in split view"
      value={noteId ?? ''}
      onchange={(event) => onselect(event.currentTarget.value || null)}
    >
      <option value="">Pick a note…</option>
      {#each notes as candidate (candidate.id)}
        <option value={candidate.id}>{candidate.title}</option>
      {/each}
    </select>
    <span class="reference-badge">Read-only</span>
    <button class="reference-close" aria-label="Close split view" onclick={onclose}>×</button>
  </header>

  <div class="reference-body">
    {#if loadError}
      <p class="reference-message">Could not open this note: {loadError}</p>
    {:else if !noteId}
      <p class="reference-message">Choose a note to show beside the one you're editing.</p>
    {:else}
      {#key noteId}
        <div class="reference-editor">
          <MarkdownEditor {content} readOnly={true} scrollParent={paneEl ?? null} {onopenlink} />
        </div>
      {/key}
    {/if}
  </div>
</section>

<style>
  .reference-pane {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    flex-direction: column;
    border-left: 1px solid var(--color-border);
    background: var(--color-bg);
  }

  .reference-head {
    flex: 0 0 auto;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--color-border);
  }

  .reference-picker {
    flex: 1 1 auto;
    min-width: 0;
    height: 26px;
    border: 1px solid var(--color-border);
    border-radius: 6px;
    background: var(--color-surface, transparent);
    color: var(--color-text);
    font: inherit;
    font-size: 12.5px;
    padding: 0 6px;
  }

  .reference-badge {
    flex: 0 0 auto;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--color-muted);
  }

  .reference-close {
    flex: 0 0 auto;
    width: 24px;
    height: 24px;
    border: none;
    background: transparent;
    border-radius: 6px;
    color: var(--color-muted);
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
  }

  .reference-close:hover {
    background: rgba(var(--ink-rgb), 0.06);
    color: var(--color-text);
  }

  .reference-body {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 12px 18px 40px;
  }

  .reference-message {
    margin: 8px 4px;
    font-size: 13px;
    color: var(--color-muted);
  }
</style>
