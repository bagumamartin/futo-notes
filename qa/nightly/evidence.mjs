function clip(value, limit) {
  const text = typeof value === 'string' ? value : JSON.stringify(value, null, 2);
  return text.length <= limit ? text : `${text.slice(0, limit)}\n…[truncated]`;
}

/** Keep external model prompts focused on test evidence, not build noise. */
export function compactReviewEvidence(evidence) {
  const android = evidence.androidResult;
  return {
    runId: evidence.runId,
    changedFiles: evidence.changedFiles,
    serverChangedFiles: evidence.serverChangedFiles,
    missions: evidence.missions,
    deterministicSteps: evidence.deterministicSteps.map(({ name, status, exitCode, output }) => ({
      name,
      status,
      exitCode,
      output: clip(output, 1_200),
    })),
    androidResult: android
      ? {
          ...android,
          logs: clip(android.logs || '', 3_000),
        }
      : null,
    relevantSource: {
      atomicWrite: clip(evidence.relevantSource.atomicWrite || '', 2_000),
      androidStorage: clip(evidence.relevantSource.androidStorage || '', 1_000),
      androidStore: clip(evidence.relevantSource.androidStore || '', 1_000),
    },
  };
}
