import { describe, expect, it, vi } from 'vitest';
import { fileFindings } from './gitlab.mjs';

const finding = {
  fingerprint: 'android-app-storage-hard-link-note-creation',
  title: '[automated QA] Android App storage cannot create notes',
  description: '<!-- futo-notes-qa-finding:android-app-storage-hard-link-note-creation -->',
};

function jsonResponse(payload, ok = true) {
  return { ok, status: ok ? 200 : 500, json: async () => payload };
}

describe('GitLab issue filing', () => {
  it('creates a marked issue after a duplicate check', async () => {
    const fetchImpl = vi
      .fn()
      .mockResolvedValueOnce(jsonResponse([]))
      .mockResolvedValueOnce(
        jsonResponse({
          iid: 42,
          web_url: 'https://gitlab.futo.org/futo-notes/futo-notes/-/issues/42',
        }),
      );

    await expect(
      fileFindings({ findings: [finding], token: 'test-token', fetchImpl }),
    ).resolves.toEqual({
      status: 'completed',
      results: [
        {
          fingerprint: finding.fingerprint,
          status: 'created',
          issueIid: 42,
          webUrl: 'https://gitlab.futo.org/futo-notes/futo-notes/-/issues/42',
        },
      ],
    });
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    expect(fetchImpl.mock.calls[1][1].method).toBe('POST');
  });

  it('does not duplicate an existing marked issue', async () => {
    const fetchImpl = vi.fn().mockResolvedValueOnce(
      jsonResponse([
        {
          iid: 7,
          web_url: 'https://gitlab.futo.org/futo-notes/futo-notes/-/issues/7',
          title: finding.title,
        },
      ]),
    );

    const result = await fileFindings({ findings: [finding], token: 'test-token', fetchImpl });
    expect(result.results[0]).toMatchObject({ status: 'duplicate', issueIid: 7 });
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });
});
