const ANDROID_APP_STORAGE_FINGERPRINT = 'android-app-storage-hard-link-note-creation';

function conciseModels(modelReview) {
  return (modelReview?.judgments || [])
    .filter((entry) => entry.status === 'completed' && entry.judgment?.verdict)
    .map((entry) => ({
      model: entry.label || entry.model,
      provider: entry.provider || 'unknown provider',
      verdict: entry.judgment.verdict,
      title: entry.judgment.title || 'No title',
    }));
}

function androidAppStorageFinding(summary) {
  const android = summary.steps.find((step) => step.name === 'android-quick-capture')?.result;
  const hardLinkFailure = /hard-linking .*Untitled\.md/.test(android?.logs || '');
  if (
    android?.verdict !== 'failed' ||
    !android.createError ||
    android.notePersisted ||
    android.editorVisible ||
    !hardLinkFailure
  ) {
    return null;
  }

  const models = conciseModels(summary.modelReview);
  const marker = `<!-- futo-notes-qa-finding:${ANDROID_APP_STORAGE_FINGERPRINT} -->`;
  return {
    fingerprint: ANDROID_APP_STORAGE_FINGERPRINT,
    title: '[automated QA] Android App storage cannot create notes',
    severity: 'high',
    description: [
      '# Automated QA finding',
      '',
      marker,
      '',
      '**Severity:** high',
      '',
      '## Reproduction',
      '',
      '1. Install the native Android debug app on an isolated emulator.',
      '2. Select **App storage** during onboarding.',
      '3. Open **Create** → **New note**.',
      '',
      '## Observed',
      '',
      'The app logs `createNote failed`: its atomic writer receives `Permission denied (os error 13)` while hard-linking the temporary file to `Untitled.md` in Android app-specific external storage. The editor does not open and no note is persisted.',
      '',
      '## Deterministic evidence',
      '',
      `- Run: \`${summary.runId}\``,
      `- Android result: \`createError=${android.createError}\`, \`notePersisted=${android.notePersisted}\`, \`editorVisible=${android.editorVisible}\``,
      `- Vault after failure: ${android.vaultFiles?.map((file) => `\`${file}\``).join(', ') || 'no files reported'}`,
      '',
      '## Independent model review',
      '',
      ...(models.length
        ? models.map(
            (model) =>
              `- ${model.model} via ${model.provider}: **${model.verdict}** — ${model.title}`,
          )
        : [
            '- No model verdict was available; the deterministic native result above is sufficient to reproduce.',
          ]),
      '',
      '_Filed automatically by the bounded nightly QA runner. The marker above prevents duplicate issues for this finding._',
    ].join('\n'),
  };
}

/** Product findings must be deterministic and have an observable user outcome. */
export function deriveFindings(summary) {
  return [androidAppStorageFinding(summary)].filter(Boolean);
}
