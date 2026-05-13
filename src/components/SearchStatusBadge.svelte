<script lang="ts">
  // Status indicator for the SPLADE sparse search subsystem.
  //
  // Two variants:
  //   - 'icon'   — 16px exclamation badge for the input row (tooltip on hover).
  //   - 'banner' — full-width inline notice with title + explanation,
  //                rendered inside the search popup so the user sees it
  //                while searching.
  //
  // Both suppress while migrating (the MigrationProgress modal already
  // owns that UI) and while ready.

  import type { FallbackReason } from '$lib/sparseSearch';

  interface Props {
    ready: boolean;
    fallbackReason: FallbackReason | null;
    variant?: 'icon' | 'banner';
  }
  let { ready, fallbackReason, variant = 'icon' }: Props = $props();

  const visible = $derived(!ready && fallbackReason !== null && fallbackReason !== 'migrating');

  const message = $derived.by(() => {
    switch (fallbackReason) {
      case 'model_file_missing':
        return {
          title: 'Smart search files are missing',
          body: 'The semantic search model was not bundled with this install. Reinstall the app to get it. Search is using keyword-only matching in the meantime.',
        };
      case 'encoder_load_failed':
        return {
          title: 'Smart search failed to load',
          body: 'The semantic search model is present but the encoder could not start. Restart the app, or check the terminal logs for an error. Search is using keyword-only matching in the meantime.',
        };
      case 'uninitialized':
        return {
          title: 'Search is still starting up',
          body: 'The semantic search index is initializing. Results will get smarter in a few seconds.',
        };
      case 'fallback_other':
        return {
          title: 'Smart search is unavailable',
          body: 'Search is using keyword-only matching. See the console for details.',
        };
      default:
        return {
          title: 'Search limited',
          body: 'Search is using keyword-only matching.',
        };
    }
  });
</script>

{#if visible}
  {#if variant === 'icon'}
    <div class="search-status-badge" title={`${message.title} — ${message.body}`} aria-label={message.title}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="12" cy="12" r="10"/>
        <line x1="12" y1="8" x2="12" y2="13"/>
        <line x1="12" y1="16.5" x2="12.01" y2="16.5"/>
      </svg>
    </div>
  {:else}
    <div class="search-status-notice" role="status" aria-live="polite">
      <svg class="search-status-notice-icon" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="12" cy="12" r="10"/>
        <line x1="12" y1="8" x2="12" y2="13"/>
        <line x1="12" y1="16.5" x2="12.01" y2="16.5"/>
      </svg>
      <div class="search-status-notice-text">
        <div class="search-status-notice-title">{message.title}</div>
        <div class="search-status-notice-body">{message.body}</div>
      </div>
    </div>
  {/if}
{/if}

<style>
  .search-status-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 16px;
    color: #d97706;
    cursor: help;
  }

  .search-status-notice {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    margin: 8px 12px 0;
    padding: 10px 12px;
    border: 1px solid color-mix(in srgb, #d97706 35%, transparent);
    background: color-mix(in srgb, #d97706 8%, transparent);
    border-radius: 6px;
    font-size: 12.5px;
    line-height: 1.4;
  }

  .search-status-notice-icon {
    color: #d97706;
    flex-shrink: 0;
    margin-top: 1px;
  }

  .search-status-notice-text {
    flex: 1;
    min-width: 0;
  }

  .search-status-notice-title {
    font-weight: 600;
    color: var(--color-text, #0f0f0f);
  }

  .search-status-notice-body {
    color: var(--color-muted, #737373);
    margin-top: 2px;
  }
</style>
