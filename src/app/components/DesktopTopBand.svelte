<script lang="ts">
  import TabsStrip from '$features/tabs/TabsStrip.svelte';
  import type { NotePreview } from '$shared/types/note';

  interface Props {
    sidebarCollapsed: boolean;
    ontoggle: () => void;
    notes?: NotePreview[];
    splitOpen: boolean;
    railOpen: boolean;
    ontogglesplit: () => void;
    ontogglerail: () => void;
  }

  let {
    sidebarCollapsed,
    ontoggle,
    notes = [],
    splitOpen,
    railOpen,
    ontogglesplit,
    ontogglerail,
  }: Props = $props();
</script>

<!-- Full-width desktop top band: chrome column (mirrors the sidebar, holds the
     sole sidebar toggle + the macOS traffic-light gutter) then the tab strip.
     The band is a drag region so the window moves from its empty areas. -->
<div class="desktop-topband" data-tauri-drag-region>
  <div class="topband-chrome">
    <button
      class="sidebar-toggle-btn"
      aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
      aria-expanded={!sidebarCollapsed}
      onclick={ontoggle}
    >
      <svg
        width="18"
        height="18"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.75"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <rect x="3" y="3" width="18" height="18" rx="2" />
        <line x1="9" y1="3" x2="9" y2="21" />
      </svg>
    </button>
  </div>
  <TabsStrip {notes} />

  <!-- Trailing band actions: the two controls that decide how much of the
       window is doing work — split view and the outline rail. -->
  <div class="topband-actions">
    <button
      class="topband-action-btn"
      class:active={splitOpen}
      aria-label={splitOpen ? 'Close split view' : 'Open split view'}
      aria-pressed={splitOpen}
      title="Split view"
      onclick={ontogglesplit}
    >
      <svg
        width="17"
        height="17"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.75"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <line x1="12" y1="4" x2="12" y2="20" />
      </svg>
    </button>
    <button
      class="topband-action-btn"
      class:active={railOpen}
      aria-label={railOpen ? 'Hide outline' : 'Show outline'}
      aria-pressed={railOpen}
      title="Outline"
      onclick={ontogglerail}
    >
      <svg
        width="17"
        height="17"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="1.75"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <line x1="4" y1="7" x2="20" y2="7" />
        <line x1="8" y1="12" x2="20" y2="12" />
        <line x1="8" y1="17" x2="16" y2="17" />
      </svg>
    </button>
  </div>
</div>
