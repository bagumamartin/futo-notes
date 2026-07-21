import { describe, expect, it } from 'vitest';
import { androidEmulatorArgs } from './qa.mjs';

describe('pooled Android emulator launch', () => {
  it('uses an offscreen software-rendered emulator for unattended QA', () => {
    expect(androidEmulatorArgs('futo-qa-4', { headless: true })).toEqual([
      '-avd',
      'futo-qa-4',
      '-no-window',
      '-gpu',
      'swiftshader_indirect',
    ]);
  });

  it('preserves the visible emulator default for interactive QA', () => {
    expect(androidEmulatorArgs('futo-qa-4', { headless: false })).toEqual(['-avd', 'futo-qa-4']);
  });
});
