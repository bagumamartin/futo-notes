<script lang="ts">
  import type { SearchResultItem } from '$shared/types/search';

  interface Props {
    query: string;
    results: SearchResultItem[];
    selectedIndex: number;
    onselect: (id: string, event?: MouseEvent) => void;
    onhover: (index: number) => void;
  }

  let { query, results, selectedIndex, onselect, onhover }: Props = $props();
  let resultElements: HTMLElement[] = $state([]);

  $effect(() => {
    if (selectedIndex >= 0) {
      resultElements[selectedIndex]?.scrollIntoView({ block: 'nearest' });
    }
  });
</script>

<div class="search-results">
  {#each results as result, index (result.note.id)}
    <button
      class="search-result-item"
      class:selected={index === selectedIndex}
      bind:this={resultElements[index]}
      onclick={(event) => onselect(result.note.id, event)}
      onauxclick={(event) => {
        if (event.button === 1) {
          event.preventDefault();
          onselect(result.note.id, event);
        }
      }}
      onpointerenter={() => onhover(index)}
    >
      <div class="search-result-title">
        <span class="search-result-leaf">{result.note.title.split('/').pop()}</span>
        {#if result.note.id.includes('/')}
          {@const parent = result.note.id.split('/').slice(-2, -1)[0]}
          <span class="search-result-folder-badge" data-testid="folder-badge">{parent}</span>
        {/if}
      </div>
      {#if result.snippet && result.snippet.length > 0}
        <div class="search-result-preview">
          {#each result.snippet as segment}
            {#if segment.highlight}
              <mark class="search-highlight">{segment.text}</mark>
            {:else}
              {segment.text}
            {/if}
          {/each}
        </div>
      {:else if result.note.preview}
        <div class="search-result-preview">{result.note.preview}</div>
      {/if}
    </button>
  {:else}
    {#if query}
      <div class="search-empty">No notes found</div>
    {/if}
  {/each}
</div>
