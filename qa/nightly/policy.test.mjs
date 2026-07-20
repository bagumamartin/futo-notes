import { describe, expect, it } from 'vitest';
import {
  DEFAULT_BUDGET_USD,
  MODEL_PLAN,
  ensureBudget,
  reservedModelCost,
  selectMissions,
} from './policy.mjs';

describe('nightly QA policy', () => {
  it('keeps the complete model panel below the default nightly cap', () => {
    expect(reservedModelCost(MODEL_PLAN)).toBeLessThanOrEqual(DEFAULT_BUDGET_USD);
    expect(ensureBudget({ budgetUsd: DEFAULT_BUDGET_USD })).toBe(reservedModelCost(MODEL_PLAN));
  });

  it('selects Android for shared Rust and Android changes', () => {
    expect(selectMissions(['crates/futo-notes-core/src/files/atomic_write.rs'])).toContain(
      'android-quick-capture',
    );
    expect(
      selectMissions(['apps/android/app/src/main/java/com/futo/notes/NotesStore.kt']),
    ).toContain('android-native-unit');
    expect(
      selectMissions(['apps/android/app/src/main/java/com/futo/notes/NotesStore.kt']),
    ).toContain('android-quick-capture');
  });

  it('selects the desktop sync safety matrix for client or server changes', () => {
    expect(selectMissions(['src/features/sync/syncServiceE2ee.ts'])).toContain(
      'desktop-e2ee-safety',
    );
    expect(selectMissions([], { serverChanged: true })).toContain('desktop-e2ee-safety');
  });

  it('keeps expensive Rust coverage scoped to Rust changes or a baseline', () => {
    expect(selectMissions(['src/App.svelte'])).not.toContain('rust-workspace');
    expect(selectMissions(['crates/futo-notes-core/src/files/atomic_write.rs'])).toContain(
      'rust-workspace',
    );
  });
});
