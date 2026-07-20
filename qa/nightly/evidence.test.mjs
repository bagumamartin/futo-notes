import { describe, expect, it } from 'vitest';
import { compactReviewEvidence } from './evidence.mjs';

describe('model review evidence', () => {
  it('keeps failure logs while removing oversized build output', () => {
    const result = compactReviewEvidence({
      runId: 'run',
      changedFiles: [],
      serverChangedFiles: ['src/index.ts'],
      missions: [],
      deterministicSteps: [
        { name: 'build', status: 'passed', exitCode: 0, output: 'x'.repeat(2_000) },
      ],
      androidResult: { logs: 'createNote failed' },
      relevantSource: { atomicWrite: 'hard_link', androidStorage: '', androidStore: '' },
    });

    expect(result.deterministicSteps[0].output).toContain('[truncated]');
    expect(result.androidResult.logs).toBe('createNote failed');
    expect(result.relevantSource.atomicWrite).toBe('hard_link');
    expect(result.serverChangedFiles).toEqual(['src/index.ts']);
  });
});
