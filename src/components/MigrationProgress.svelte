<script lang="ts">
  // Foreground first-launch modal that runs the SPLADE doc-encoding migration
  // and blocks search until done. Subscribes to `splade:migrate-progress`
  // events emitted by the Rust migrate_sparse_index command.
  //
  // The modal is shown by NotesShell when sparse-search status is not ready
  // AND the index file is missing — i.e. fresh install on the new version.
  // After migration, the parent dismisses by toggling `open`.

  import { onMount } from 'svelte';
  import { portal } from '$lib/util/portal';
  import {
    migrateSparseIndex,
    onSpladeMigrateProgress,
    type SparseStatus,
  } from '$lib/sparseSearch';
  import { refreshSparseStatus } from '$lib/notes.svelte';

  interface Props {
    /** Called after migration completes (success or failure). */
    oncomplete?: (status: SparseStatus) => void;
  }
  const { oncomplete }: Props = $props();

  let encoded = $state(0);
  let total = $state(0);
  let phase = $state<'starting' | 'encoding' | 'finishing' | 'done' | 'error'>('starting');
  let errorMessage = $state<string | null>(null);

  const percent = $derived(total > 0 ? Math.min(100, Math.round((encoded / total) * 100)) : 0);

  onMount(() => {
    const unlisten = onSpladeMigrateProgress((progress) => {
      encoded = progress.encoded;
      total = progress.total;
      if (progress.encoded > 0 && progress.encoded < progress.total) {
        phase = 'encoding';
      } else if (progress.encoded >= progress.total && progress.total > 0) {
        phase = 'finishing';
      }
    });

    void (async () => {
      try {
        const status = await migrateSparseIndex();
        phase = status.ready ? 'done' : 'error';
        if (!status.ready) {
          errorMessage = status.fallbackReason ?? 'unknown';
        }
        await refreshSparseStatus();
        oncomplete?.(status);
      } catch (e) {
        phase = 'error';
        errorMessage = String(e);
        oncomplete?.({
          ready: false,
          fallbackReason: 'fallback_other',
          indexedCount: 0,
          totalCount: 0,
        });
      }
    })();

    return () => unlisten();
  });
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div use:portal class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="migration-title">
  <div class="modal-card" onclick={(e) => e.stopPropagation()}>
    <h2 id="migration-title" class="modal-title">Indexing your notes</h2>

    {#if phase === 'starting'}
      <p class="modal-body">Preparing the search index…</p>
    {:else if phase === 'encoding'}
      <p class="modal-body">
        Indexing {encoded} of {total} notes. This may take several minutes.
        You can leave this window open — it will close automatically when done.
      </p>
    {:else if phase === 'finishing'}
      <p class="modal-body">Finalizing index…</p>
    {:else if phase === 'done'}
      <p class="modal-body">Search is ready.</p>
    {:else}
      <p class="modal-body modal-error">
        Search indexing didn't complete: <code>{errorMessage}</code>.<br />
        Search will use the older lexical fallback until this is resolved.
      </p>
    {/if}

    {#if phase === 'encoding' || phase === 'finishing'}
      <progress max="100" value={percent} class="modal-progress">{percent}%</progress>
      <p class="modal-percent">{percent}%</p>
    {/if}
  </div>
</div>

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.45);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 9999;
  }

  .modal-card {
    background: var(--color-bg, #fff);
    color: var(--color-text, #000);
    border: 1px solid var(--color-border, #d1d5db);
    border-radius: 12px;
    padding: 28px 32px;
    width: min(420px, calc(100vw - 32px));
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.3);
  }

  .modal-title {
    margin: 0 0 12px;
    font-size: 1.1rem;
    font-weight: 600;
  }

  .modal-body {
    margin: 0 0 16px;
    font-size: 0.9rem;
    line-height: 1.5;
    color: var(--color-text, #000);
  }

  .modal-error code {
    background: var(--color-surface, #f2f2f2);
    color: var(--color-text, #000);
    padding: 1px 4px;
    border-radius: 3px;
    font-size: 0.85em;
  }

  .modal-progress {
    width: 100%;
    height: 8px;
    border-radius: 4px;
    appearance: none;
  }

  .modal-progress::-webkit-progress-bar {
    background: var(--color-surface, #f2f2f2);
    border-radius: 4px;
  }

  .modal-progress::-webkit-progress-value {
    background: var(--color-primary, #f26b1f);
    border-radius: 4px;
    transition: width 120ms ease-out;
  }

  .modal-progress::-moz-progress-bar {
    background: var(--color-primary, #f26b1f);
    border-radius: 4px;
  }

  .modal-percent {
    margin: 8px 0 0;
    font-size: 0.85rem;
    color: var(--color-muted, #737373);
    text-align: right;
  }
</style>
