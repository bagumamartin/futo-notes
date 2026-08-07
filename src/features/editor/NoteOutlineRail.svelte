<script lang="ts">
  import type { NotePreview } from '$shared/types/note';
  import { formatRelativeTime } from '$shared/time/formatRelativeTime';

  import { noteStats, parseOutline } from './noteOutline';

  interface Props {
    /** Live editor content — the outline re-derives from this. */
    content: string;
    /** The open note's cache entry, for tags/modified time. Null on Home. */
    note: NotePreview | null;
    onjump: (line: number) => void;
    onclose: () => void;
  }

  let { content, note, onjump, onclose }: Props = $props();

  const outline = $derived(parseOutline(content));
  const stats = $derived(noteStats(content));
  const folder = $derived(note ? note.id.split('/').slice(0, -1).join('/') : '');
</script>

<aside class="note-rail" aria-label="Note outline">
  <div class="note-rail-head">
    <span class="note-rail-title">Outline</span>
    <button class="note-rail-close" aria-label="Hide outline" onclick={onclose}>×</button>
  </div>

  <div class="note-rail-scroll">
    {#if outline.length === 0}
      <p class="note-rail-empty">No headings yet.</p>
    {:else}
      <nav class="note-rail-outline">
        {#each outline as entry (`${entry.line}:${entry.text}`)}
          <button
            class="note-rail-heading"
            style="--outline-depth: {entry.level - 1}"
            data-level={entry.level}
            onclick={() => onjump(entry.line)}
            title={entry.text}
          >
            {entry.text}
          </button>
        {/each}
      </nav>
    {/if}

    <div class="note-rail-facts">
      <div class="note-rail-fact">
        <span class="note-rail-fact-label">Words</span>
        <span class="note-rail-fact-value">{stats.words.toLocaleString()}</span>
      </div>
      <div class="note-rail-fact">
        <span class="note-rail-fact-label">Characters</span>
        <span class="note-rail-fact-value">{stats.characters.toLocaleString()}</span>
      </div>
      <div class="note-rail-fact">
        <span class="note-rail-fact-label">Read</span>
        <span class="note-rail-fact-value"
          >{stats.readingMinutes === 0 ? '—' : `${stats.readingMinutes} min`}</span
        >
      </div>
      {#if note}
        <div class="note-rail-fact">
          <span class="note-rail-fact-label">Modified</span>
          <span class="note-rail-fact-value">{formatRelativeTime(note.modificationTime)}</span>
        </div>
        <div class="note-rail-fact">
          <span class="note-rail-fact-label">Folder</span>
          <span class="note-rail-fact-value" title={folder || 'Vault root'}
            >{folder || 'Vault root'}</span
          >
        </div>
      {/if}
    </div>

    {#if note && note.tags.length > 0}
      <div class="note-rail-tags">
        {#each note.tags as tag (tag)}
          <span class="note-rail-tag">#{tag}</span>
        {/each}
      </div>
    {/if}
  </div>
</aside>

<style>
  .note-rail {
    flex: 0 0 auto;
    width: var(--note-rail-width, 232px);
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-left: 1px solid var(--color-border);
    background: var(--color-sidebar);
  }

  .note-rail-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 8px 6px 12px;
    flex: 0 0 auto;
  }

  .note-rail-title {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--color-muted);
  }

  .note-rail-close {
    width: 22px;
    height: 22px;
    border: none;
    background: transparent;
    border-radius: 6px;
    color: var(--color-muted);
    font-size: 17px;
    line-height: 1;
    cursor: pointer;
  }

  .note-rail-close:hover {
    background: rgba(var(--ink-rgb), 0.06);
    color: var(--color-text);
  }

  .note-rail-scroll {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    padding: 0 8px 16px;
  }

  .note-rail-empty {
    margin: 4px 4px 12px;
    font-size: 12px;
    color: var(--color-muted);
  }

  .note-rail-outline {
    display: flex;
    flex-direction: column;
  }

  .note-rail-heading {
    /* Heading depth is the one place a hard indent beats a font step: it
       survives at every density and reads as structure, not emphasis. */
    padding: 3px 6px 3px calc(6px + var(--outline-depth, 0) * 11px);
    border: none;
    background: transparent;
    border-radius: 5px;
    color: var(--color-text);
    text-align: left;
    font-size: 12.5px;
    line-height: 1.35;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .note-rail-heading[data-level='1'] {
    font-weight: 600;
  }

  .note-rail-heading[data-level='3'],
  .note-rail-heading[data-level='4'],
  .note-rail-heading[data-level='5'],
  .note-rail-heading[data-level='6'] {
    color: var(--color-muted);
  }

  .note-rail-heading:hover {
    background: rgba(var(--ink-rgb), 0.06);
  }

  .note-rail-facts {
    margin-top: 14px;
    padding-top: 10px;
    border-top: 1px solid var(--color-border);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .note-rail-fact {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    padding: 0 6px;
    font-size: 11.5px;
  }

  .note-rail-fact-label {
    color: var(--color-muted);
  }

  .note-rail-fact-value {
    color: var(--color-text);
    font-variant-numeric: tabular-nums;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .note-rail-tags {
    margin-top: 10px;
    padding: 0 6px;
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .note-rail-tag {
    font-size: 11px;
    padding: 1px 6px;
    border-radius: 999px;
    background: rgba(var(--primary-rgb), 0.12);
    color: var(--color-primary-hover);
  }
</style>
