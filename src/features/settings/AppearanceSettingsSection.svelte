<script lang="ts">
  import type { DensityPreference } from '$features/system/density';
  import type { ThemePreference } from '$features/system/theme';

  interface Props {
    preference: ThemePreference;
    density: DensityPreference;
    onchange: (theme: ThemePreference) => void;
    ondensitychange: (density: DensityPreference) => void;
  }

  let { preference, density, onchange, ondensitychange }: Props = $props();

  const DENSITY_LABELS: Array<{ value: DensityPreference; label: string }> = [
    { value: 'comfortable', label: 'Comfortable' },
    { value: 'compact', label: 'Compact' },
    { value: 'dense', label: 'Dense' },
  ];
</script>

<section class="settings-section">
  <h3 class="settings-section-title">Appearance</h3>
  <div class="settings-card">
    <div class="settings-segmented" role="tablist" aria-label="Theme">
      {#each ['auto', 'dark', 'light'] as theme}
        <button
          class="settings-segment"
          class:active={preference === theme}
          onclick={() => onchange(theme as ThemePreference)}
          aria-pressed={preference === theme}>{theme[0].toUpperCase() + theme.slice(1)}</button
        >
      {/each}
    </div>
    <p class="settings-btn-desc settings-hint">Auto follows your system theme.</p>
  </div>

  <div class="settings-card">
    <div class="settings-segmented" role="tablist" aria-label="Density">
      {#each DENSITY_LABELS as option (option.value)}
        <button
          class="settings-segment"
          class:active={density === option.value}
          onclick={() => ondensitychange(option.value)}
          aria-pressed={density === option.value}>{option.label}</button
        >
      {/each}
    </div>
    <p class="settings-btn-desc settings-hint">
      How much of the note list fits on screen. Compact and dense move each note's preview onto the
      title line.
    </p>
  </div>
</section>
