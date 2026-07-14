<script lang="ts">
  import type { SearchResultItem } from '$shared/types/search';
  import type { NotePreview } from '$shared/types/note';
  import { shouldPreventScrollChaining } from '$shared/dom/shouldPreventScrollChaining';
  import { searchNotePreviews } from './noteSearch';
  import SearchResults from './SearchResults.svelte';
  import './searchPopup.css';

  interface Props {
    notes: NotePreview[];
    onclose: () => void;
    onselect: (id: string, event?: MouseEvent) => void;
  }

  let { notes, onclose, onselect }: Props = $props();

  let query = $state('');
  let overlayEl: HTMLDivElement | undefined = $state(undefined);
  let inputEl: HTMLInputElement | undefined = $state(undefined);
  let selectedIndex = $state(-1);
  let lastTouchY = 0;

  let results: SearchResultItem[] = $state([]);

  let keywordRequestId = 0;

  $effect(() => {
    const q = query;
    const requestId = ++keywordRequestId;

    if (!q.trim()) {
      searchNotePreviews('', notes)
        .then((r) => {
          if (requestId === keywordRequestId) results = r.slice(0, 8);
        })
        .catch(() => {
          if (requestId === keywordRequestId) results = [];
        });
      return;
    }

    const timer = setTimeout(() => {
      searchNotePreviews(q, notes)
        .then((r) => {
          if (requestId === keywordRequestId && q === query) results = r;
        })
        .catch(() => {
          if (requestId === keywordRequestId && q === query) results = [];
        });
    }, 100);

    return () => clearTimeout(timer);
  });

  $effect(() => {
    results; // track
    selectedIndex = -1;
  });

  function handleKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      onclose();
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      selectedIndex = Math.min(selectedIndex + 1, results.length - 1);
      return;
    }
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      selectedIndex = Math.max(selectedIndex - 1, -1);
      return;
    }
    if (event.key === 'Enter' && selectedIndex >= 0 && results[selectedIndex]) {
      event.preventDefault();
      onselect(results[selectedIndex].note.id);
      return;
    }
  }

  function handleOverlayKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      onclose();
    }
  }

  function resetViewportScroll(): void {
    if (
      window.scrollY === 0 &&
      document.documentElement.scrollTop === 0 &&
      document.body.scrollTop === 0
    )
      return;
    window.scrollTo(0, 0);
    document.documentElement.scrollTop = 0;
    document.body.scrollTop = 0;
  }

  function handleSearchTouchStart(event: TouchEvent): void {
    if (event.touches.length !== 1) return;
    lastTouchY = event.touches[0].clientY;
  }

  function handleSearchTouchMove(event: TouchEvent): void {
    if (event.touches.length !== 1) return;
    const y = event.touches[0].clientY;
    const dy = y - lastTouchY;
    lastTouchY = y;

    const target = event.target instanceof Element ? event.target : null;
    const scroller = target?.closest('.search-results') as HTMLElement | null;
    if (!scroller) {
      event.preventDefault();
      resetViewportScroll();
      return;
    }

    if (shouldPreventScrollChaining(scroller, dy)) {
      event.preventDefault();
      resetViewportScroll();
    }
  }

  $effect(() => {
    const overlay = overlayEl;
    if (!overlay) return;

    resetViewportScroll();
    overlay.addEventListener('touchstart', handleSearchTouchStart, { passive: true });
    overlay.addEventListener('touchmove', handleSearchTouchMove, { passive: false });
    window.addEventListener('scroll', resetViewportScroll, { passive: true });
    return () => {
      overlay.removeEventListener('touchstart', handleSearchTouchStart);
      overlay.removeEventListener('touchmove', handleSearchTouchMove);
      window.removeEventListener('scroll', resetViewportScroll);
    };
  });

  $effect(() => {
    resetViewportScroll();
    inputEl?.focus();
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  bind:this={overlayEl}
  class="search-overlay"
  onclick={onclose}
  onkeydown={handleOverlayKeydown}
>
  <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
  <div class="search-panel" onclick={(e) => e.stopPropagation()} onkeydown={handleKeydown}>
    <div class="search-input-row">
      <svg
        class="search-icon"
        width="20"
        height="20"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <circle cx="11" cy="11" r="8" />
        <line x1="21" y1="21" x2="16.65" y2="16.65" />
      </svg>
      <input
        bind:this={inputEl}
        type="text"
        class="search-input"
        placeholder="Search notes..."
        bind:value={query}
      />
      {#if query}
        <button
          class="search-clear"
          aria-label="Clear search"
          onclick={() => {
            query = '';
            inputEl?.focus();
          }}
        >
          <svg
            width="18"
            height="18"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
          >
            <line x1="18" y1="6" x2="6" y2="18" />
            <line x1="6" y1="6" x2="18" y2="18" />
          </svg>
        </button>
      {/if}
    </div>

    <SearchResults
      {query}
      {results}
      {selectedIndex}
      {onselect}
      onhover={(index) => (selectedIndex = index)}
    />
  </div>
</div>
