<script lang="ts">
  import { searchSubsystem } from '$lib/search.svelte';

  // armv7_unsupported is a permanent device limitation — show nothing in the
  // corner so users on capable devices don't see a permanent error glyph.
  // The in-popup SearchStatusBadge banner still explains the situation when
  // they open the search popup.
  const ACTIONABLE_ERROR_REASONS = ['model_file_missing', 'encoder_load_failed', 'indexer_crashed'] as const;

  // Hidden when SPLADE is ready or there are no notes yet. Visible during
  // backfill (showing N / total). Also visible — as a static info icon —
  // when one of the *actionable* error reasons applies so users know smart
  // search is off and what to do about it.
  let visible = $derived.by(() => {
    if (searchSubsystem.splade.ready) return false;
    const reason = searchSubsystem.splade.fallbackReason;
    if (reason && (ACTIONABLE_ERROR_REASONS as readonly string[]).includes(reason)) return true;
    if (reason === 'armv7_unsupported') return false;
    return searchSubsystem.splade.total > 0;
  });

  let tooltipText = $derived.by(() => {
    switch (searchSubsystem.splade.fallbackReason) {
      case 'model_file_missing':
        return 'Smart search files missing — reinstall to enable';
      case 'encoder_load_failed':
        return 'Smart search engine failed to start — falling back to keyword search';
      case 'indexer_crashed':
        return 'Smart search stopped unexpectedly — restart the app to retry';
      case 'armv7_unsupported':
        return 'Smart search unavailable on this device';
      default: {
        const { indexed, total } = searchSubsystem.splade;
        return `Smart search: ${indexed} / ${total}`;
      }
    }
  });

  let isError = $derived(
    !!searchSubsystem.splade.fallbackReason &&
      (ACTIONABLE_ERROR_REASONS as readonly string[]).includes(
        searchSubsystem.splade.fallbackReason,
      ),
  );
</script>

{#if visible}
  <div class="search-index-indicator" class:error={isError} title={tooltipText}>
    {#if isError}
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="12" cy="12" r="10"/>
        <line x1="12" y1="8" x2="12" y2="12"/>
        <line x1="12" y1="16" x2="12.01" y2="16"/>
      </svg>
    {:else}
      <svg class="search-index-spinner" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round">
        <path d="M21 12a9 9 0 1 1-6.219-8.56"/>
      </svg>
      <span class="search-index-text">
        {#if searchSubsystem.splade.compiling}
          Preparing model…
        {:else}
          Smart search: {searchSubsystem.splade.indexed} / {searchSubsystem.splade.total}
        {/if}
      </span>
    {/if}
  </div>
{/if}
