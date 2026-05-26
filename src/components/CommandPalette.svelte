<script lang="ts">
  import { getPluginCommands, runPluginCommand, type PluginCommand } from '$lib/obsidian-shim/pluginCommands.svelte';

  type Props = { open: boolean; onclose: () => void };
  let { open = $bindable(false), onclose }: Props = $props();

  let query = $state('');
  let activeIdx = $state(0);
  let inputEl: HTMLInputElement | null = $state(null);

  const all = $derived<PluginCommand[]>(getPluginCommands());
  const filtered = $derived(filterCmds(all, query));

  function filterCmds(cmds: PluginCommand[], q: string): PluginCommand[] {
    const trimmed = q.trim().toLowerCase();
    if (!trimmed) return cmds;
    const scored: Array<{ cmd: PluginCommand; score: number }> = [];
    for (const cmd of cmds) {
      const name = cmd.name.toLowerCase();
      let score = 0;
      if (name.startsWith(trimmed)) score = 100;
      else if (name.includes(trimmed)) score = 60;
      if (score > 0) scored.push({ cmd, score });
    }
    scored.sort((a, b) => b.score - a.score);
    return scored.map((s) => s.cmd);
  }

  $effect(() => {
    if (open) {
      query = '';
      activeIdx = 0;
      queueMicrotask(() => inputEl?.focus());
    }
  });

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === 'Escape') { onclose(); return; }
    if (e.key === 'ArrowDown') { activeIdx = Math.min(activeIdx + 1, filtered.length - 1); e.preventDefault(); return; }
    if (e.key === 'ArrowUp') { activeIdx = Math.max(activeIdx - 1, 0); e.preventDefault(); return; }
    if (e.key === 'Enter') {
      const cmd = filtered[activeIdx];
      if (cmd) {
        run(cmd);
      }
    }
  }

  function run(cmd: PluginCommand): void {
    runPluginCommand(`${cmd.pluginId}:${cmd.id}`);
    onclose();
  }
</script>

{#if open}
  <div
    class="palette-backdrop"
    role="presentation"
    onclick={() => onclose()}
    onkeydown={onKeyDown}
  >
    <div
      class="palette"
      role="dialog"
      aria-modal="true"
      aria-label="Command palette"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => e.stopPropagation()}
    >
      <input
        bind:this={inputEl}
        bind:value={query}
        placeholder="Type a command..."
        class="palette-input"
        onkeydown={onKeyDown}
      />
      <div class="palette-list" role="listbox">
        {#each filtered as cmd, i (cmd.pluginId + ':' + cmd.id)}
          <button
            class="palette-row"
            class:active={i === activeIdx}
            role="option"
            aria-selected={i === activeIdx}
            onclick={() => run(cmd)}
            onmouseenter={() => { activeIdx = i; }}
          >
            <span class="cmd-name">{cmd.name}</span>
            <span class="cmd-plugin">{cmd.pluginId}</span>
          </button>
        {/each}
        {#if filtered.length === 0}
          <div class="palette-empty">No commands. Install a plugin from Settings → Plugins.</div>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .palette-backdrop {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.35);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: 12vh;
    z-index: 9000;
  }
  .palette {
    background: var(--color-bg);
    color: var(--color-text);
    border: 1px solid var(--color-border, rgba(127, 127, 127, 0.25));
    border-radius: 10px;
    box-shadow: 0 24px 80px rgba(0, 0, 0, 0.35);
    width: min(640px, 90vw);
    max-height: 70vh;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .palette-input {
    width: 100%;
    border: 0;
    border-bottom: 1px solid var(--color-border, rgba(127, 127, 127, 0.18));
    background: transparent;
    color: inherit;
    padding: 14px 16px;
    font-size: 0.95rem;
    outline: none;
  }
  .palette-list {
    overflow: auto;
    padding: 6px;
  }
  .palette-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
    background: transparent;
    border: 0;
    color: inherit;
    text-align: left;
    padding: 8px 10px;
    border-radius: 6px;
    cursor: pointer;
    font: inherit;
  }
  .palette-row.active {
    background: rgba(127, 127, 127, 0.15);
  }
  .cmd-name { font-weight: 500; }
  .cmd-plugin { opacity: 0.55; font-size: 0.85em; }
  .palette-empty {
    padding: 18px 12px;
    opacity: 0.6;
    text-align: center;
  }
</style>
