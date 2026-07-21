#!/usr/bin/env node
/** Replays the evidence-gated GitLab filing step for an existing QA summary. */
import { readFile } from 'node:fs/promises';
import { parseArgs } from 'node:util';
import { deriveFindings } from './findings.mjs';
import { fileFindings, readGitLabToken } from './gitlab.mjs';

const { values } = parseArgs({ options: { summary: { type: 'string' } } });
if (!values.summary) {
  console.error('Usage: node qa/nightly/file-findings.mjs --summary /path/to/summary.json');
  process.exit(1);
}

const summary = JSON.parse(await readFile(values.summary, 'utf8'));
const token =
  process.env.GITLAB_TOKEN ||
  (await readGitLabToken(`${process.env.HOME}/.config/futo-notes-qa/gitlab.env`));
const result = await fileFindings({ findings: deriveFindings(summary), token });
console.log(JSON.stringify(result, null, 2));
