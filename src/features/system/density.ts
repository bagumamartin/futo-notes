/**
 * UI density — how much vertical space a list row spends per note.
 *
 * Applied the same way as the theme: one `data-density` attribute on
 * `<html>`, with `src/styles/density.css` owning the per-level metrics. Keeping
 * it in CSS (rather than per-component inline sizing) means a row's height,
 * type scale, and which subordinate lines it shows all move together, and the
 * folder tree, tag view, and search results stay on one grid.
 *
 * The level names match the Android note-row prototype (github#15) on purpose,
 * so the eventual mobile setting is the same vocabulary, not a parallel one.
 */
export type DensityPreference = 'comfortable' | 'compact' | 'dense';

export const DENSITY_PREFERENCES: readonly DensityPreference[] = [
  'comfortable',
  'compact',
  'dense',
];

export const DEFAULT_DENSITY: DensityPreference = 'comfortable';

export function isDensityPreference(value: unknown): value is DensityPreference {
  return DENSITY_PREFERENCES.includes(value as DensityPreference);
}

export function applyDensityPreference(density: DensityPreference): void {
  if (typeof document === 'undefined') return;
  if (document.documentElement.dataset.density === density) return;
  document.documentElement.dataset.density = density;
}
