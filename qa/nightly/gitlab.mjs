import { readFile } from 'node:fs/promises';

const API_BASE = 'https://gitlab.futo.org/api/v4';
const PROJECT_ID = encodeURIComponent('futo-notes/futo-notes');
const REQUEST_TIMEOUT_MS = 15_000;

export async function readGitLabToken(path, environmentToken = process.env.GITLAB_TOKEN) {
  if (environmentToken?.trim()) return environmentToken.trim();
  const source = await readFile(path, 'utf8');
  const match = source.match(/^GITLAB_TOKEN=(.+)$/m);
  if (!match?.[1]?.trim()) throw new Error(`GITLAB_TOKEN is missing from ${path}`);
  return match[1].trim();
}

function findingMarker(finding) {
  return `futo-notes-qa-finding:${finding.fingerprint}`;
}

async function request(path, { token, method = 'GET', body, fetchImpl }) {
  const response = await fetchImpl(`${API_BASE}${path}`, {
    method,
    headers: {
      'PRIVATE-TOKEN': token,
      ...(body ? { 'Content-Type': 'application/json' } : {}),
    },
    ...(body ? { body: JSON.stringify(body) } : {}),
    signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
  });
  const payload = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(payload.message || `GitLab returned HTTP ${response.status}`);
  return payload;
}

export async function fileFindings({ findings, token, fetchImpl = fetch }) {
  if (findings.length === 0) return { status: 'no-findings', results: [] };
  if (!token) return { status: 'blocked-missing-token', results: [] };

  const results = [];
  for (const finding of findings) {
    const search = new URLSearchParams({
      state: 'all',
      scope: 'all',
      search: finding.title,
      in: 'title,description',
      per_page: '100',
    });
    const existing = await request(`/projects/${PROJECT_ID}/issues?${search}`, {
      token,
      fetchImpl,
    });
    const duplicate = existing.find(
      (issue) =>
        issue.title === finding.title || issue.description?.includes(findingMarker(finding)),
    );
    if (duplicate) {
      results.push({
        fingerprint: finding.fingerprint,
        status: 'duplicate',
        issueIid: duplicate.iid,
        webUrl: duplicate.web_url,
      });
      continue;
    }

    const issue = await request(`/projects/${PROJECT_ID}/issues`, {
      token,
      method: 'POST',
      body: { title: finding.title, description: finding.description },
      fetchImpl,
    });
    results.push({
      fingerprint: finding.fingerprint,
      status: 'created',
      issueIid: issue.iid,
      webUrl: issue.web_url,
    });
  }
  return { status: 'completed', results };
}
