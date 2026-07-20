import { describe, expect, it } from 'vitest';
import { deriveFindings } from './findings.mjs';

const failingSummary = {
  runId: 'run-1',
  steps: [
    {
      name: 'android-quick-capture',
      result: {
        verdict: 'failed',
        createError: true,
        notePersisted: false,
        editorVisible: false,
        vaultFiles: ['/sdcard/Android/data/com.futo.notes.dev/files/futo-notes/Welcome.md'],
        logs: 'createNote failed: hard-linking /tmp/.sf-tmp -> /vault/Untitled.md',
      },
    },
  ],
  modelReview: { judgments: [] },
};

describe('nightly product findings', () => {
  it('turns the deterministic Android hard-link failure into a marked issue', () => {
    const [finding] = deriveFindings(failingSummary);
    expect(finding.title).toBe('[automated QA] Android App storage cannot create notes');
    expect(finding.description).toContain(
      'futo-notes-qa-finding:android-app-storage-hard-link-note-creation',
    );
  });

  it('does not create a finding for an inconclusive Android failure', () => {
    expect(
      deriveFindings({
        ...failingSummary,
        steps: [{ name: 'android-quick-capture', result: { verdict: 'blocked' } }],
      }),
    ).toEqual([]);
  });
});
