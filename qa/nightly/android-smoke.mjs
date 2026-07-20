#!/usr/bin/env node
/**
 * Native Android quick-capture smoke test.
 *
 * Native Compose has no MCP bridge. This script treats the accessibility tree
 * as the control surface: it finds semantic labels in a fresh uiautomator dump
 * and only then sends the corresponding physical tap. Screenshots are not used
 * for decisions. The test resets only the claimed debug-emulator package.
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';

const PACKAGE = 'com.futo.notes.dev';
const ACTIVITY = 'com.futo.notes.MainActivity';
const EXTERNAL_VAULT = `/sdcard/Android/data/${PACKAGE}/files/futo-notes`;

let values;
let adbPrefix;
let outputPath;
let artifactDir;

function adb(args, { allowFailure = false } = {}) {
  const result = spawnSync('adb', [...adbPrefix, ...args], { encoding: 'utf8' });
  if (result.error) throw result.error;
  if (!allowFailure && result.status !== 0) {
    throw new Error(`adb ${args.join(' ')} failed: ${(result.stderr || result.stdout).trim()}`);
  }
  return `${result.stdout || ''}${result.stderr || ''}`;
}

function dumpUi(name) {
  const devicePath = `/sdcard/futo-nightly-${name}.xml`;
  adb(['shell', 'uiautomator', 'dump', devicePath]);
  const xml = adb(['shell', 'cat', devicePath]);
  writeFileSync(resolve(artifactDir, `${name}.xml`), xml);
  return xml;
}

function escapeAttribute(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

export function controlCenter(xml, attribute, label) {
  const matcher = new RegExp(
    `<node(?=[^>]*\\b${attribute}="${escapeAttribute(label)}")(?=[^>]*\\bbounds="\\[(\\d+),(\\d+)\\]\\[(\\d+),(\\d+)\\]")[^>]*/?>`,
  );
  const match = xml.match(matcher);
  if (!match) return null;
  const [, left, top, right, bottom] = match.map(Number);
  return { x: Math.round((left + right) / 2), y: Math.round((top + bottom) / 2) };
}

export function scrollableCenter(xml) {
  const matcher =
    /<node(?=[^>]*\bscrollable="true")(?=[^>]*\bbounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]")[^>]*/;
  const match = xml.match(matcher);
  if (!match) return null;
  const [, left, top, right, bottom] = match.map(Number);
  return { x: Math.round((left + right) / 2), top, bottom };
}

function tap(control) {
  adb(['shell', 'input', 'tap', String(control.x), String(control.y)]);
}

function scrollUp(container) {
  const height = container.bottom - container.top;
  adb([
    'shell',
    'input',
    'swipe',
    String(container.x),
    String(Math.round(container.top + height * 0.8)),
    String(container.x),
    String(Math.round(container.top + height * 0.2)),
    '300',
  ]);
}

function waitForControl(attribute, label, stage, { timeoutMs = 15_000, scroll = false } = {}) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const xml = dumpUi(stage);
    const control = controlCenter(xml, attribute, label);
    if (control) return { control, xml };
    if (scroll) {
      const container = scrollableCenter(xml);
      if (container) scrollUp(container);
    }
    execFileSync('sleep', ['1']);
  }
  throw new Error(`Timed out waiting for ${attribute}=${JSON.stringify(label)}`);
}

function relevantLogs() {
  return adb(['logcat', '-d', '-v', 'brief', '-t', '1500'], { allowFailure: true })
    .split('\n')
    .filter((line) => /NotesStore|AndroidRuntime|FutoBridgeDBG|FutoStartup/.test(line))
    .slice(-250)
    .join('\n');
}

function listVaultFiles() {
  return adb(['shell', 'find', EXTERNAL_VAULT, '-maxdepth', '1', '-type', 'f'], {
    allowFailure: true,
  })
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .sort();
}

function waitForCreateOutcome() {
  const deadline = Date.now() + 10_000;
  let afterCreate = '';
  let logs = '';
  while (Date.now() < deadline) {
    afterCreate = dumpUi('after-create');
    logs = relevantLogs();
    if (
      controlCenter(afterCreate, 'text', 'Untitled') ||
      /NotesStore\([^)]*\): createNote failed/.test(logs)
    ) {
      return { afterCreate, logs };
    }
    execFileSync('sleep', ['1']);
  }
  return { afterCreate, logs };
}

async function main() {
  const result = {
    platform: 'android',
    package: PACKAGE,
    serial: values.serial,
    steps: [],
    verdict: 'unknown',
  };

  try {
    adb(['shell', 'pm', 'clear', PACKAGE]);
    result.steps.push('cleared claimed debug emulator package');
    adb(['shell', 'am', 'start', '-n', `${PACKAGE}/${ACTIVITY}`]);
    result.steps.push('launched debug native app');

    const appStorage = waitForControl('text', 'App storage', 'storage-choice', { scroll: true });
    tap(appStorage.control);
    result.steps.push('selected App storage from accessibility tree');
    const continueButton = waitForControl('text', 'Continue', 'storage-selected', { scroll: true });
    tap(continueButton.control);
    result.steps.push('confirmed App storage');

    const create = waitForControl('content-desc', 'Create', 'list');
    tap(create.control);
    result.steps.push('opened Create menu');
    const newNote = waitForControl('text', 'New note', 'create-menu');

    adb(['logcat', '-c']);
    tap(newNote.control);
    result.steps.push('activated New note');
    const { afterCreate, logs } = waitForCreateOutcome();
    const editorVisible = Boolean(controlCenter(afterCreate, 'text', 'Untitled'));
    result.logs = logs;
    result.vaultFiles = listVaultFiles();
    result.editorVisible = editorVisible;
    result.createError = /NotesStore\([^)]*\): createNote failed/.test(result.logs);
    result.notePersisted = result.vaultFiles.some((file) => file.endsWith('/Untitled.md'));
    result.verdict =
      editorVisible && result.notePersisted && !result.createError ? 'passed' : 'failed';
    result.failure =
      result.verdict === 'failed'
        ? 'New note did not reach a persisted Untitled.md editor state.'
        : null;
  } catch (error) {
    result.verdict = 'blocked';
    result.failure = error instanceof Error ? error.message : String(error);
    result.logs = relevantLogs();
    result.vaultFiles = listVaultFiles();
  }

  writeFileSync(outputPath, JSON.stringify(result, null, 2) + '\n');
  console.log(JSON.stringify(result, null, 2));
  if (result.verdict !== 'passed') process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  ({ values } = parseArgs({
    options: {
      serial: { type: 'string' },
      output: { type: 'string' },
    },
  }));
  if (!values.serial || !values.output) {
    console.error(
      'Usage: node qa/nightly/android-smoke.mjs --serial emulator-N --output result.json',
    );
    process.exit(1);
  }
  if (!values.serial.startsWith('emulator-')) {
    console.error(`Refusing to reset non-emulator target ${JSON.stringify(values.serial)}`);
    process.exit(1);
  }
  adbPrefix = ['-s', values.serial];
  outputPath = resolve(values.output);
  artifactDir = dirname(outputPath);
  mkdirSync(artifactDir, { recursive: true });
  main();
}
