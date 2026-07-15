import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { spawn, type ChildProcess } from 'node:child_process';
import { resolve } from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';
import { getCasesDir, loadSpecCases } from '../../../markdown-spec/loader';
import type { SpecCase } from '../../../markdown-spec/schema';
import type { Driver, DriverState } from '../../obsidian-factory/driver/protocol';
import type { RichTextDriver, RichTextState } from '../protocol';
import { diffRichTextStates, type RichTextDivergence } from './diff';
import { viteCommandArgs } from './server';

interface Options {
  filter?: string;
  max?: number;
  headed: boolean;
  visual: boolean;
}

interface ScenarioReport {
  name: string;
  complexity: number;
  satisfaction: number;
  divergences: RichTextDivergence[];
  futoNotes?: DriverState;
  richText?: RichTextState;
  error?: string;
}

function parseArgs(argv: string[]): Options {
  const options: Options = { headed: false, visual: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--filter') options.filter = argv[++index];
    else if (arg === '--max') options.max = Number(argv[++index]);
    else if (arg === '--headed') options.headed = true;
    else if (arg === '--visual') options.visual = true;
    else if (arg === '--help') {
      console.log('Usage: just rich-text-factory [--filter text] [--max N] [--headed] [--visual]');
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

function slotPort(root: string): number {
  const slot = Number.parseInt(createHash('md5').update(root).digest('hex').slice(0, 8), 16) % 50;
  return 5350 + slot;
}

async function waitForServer(url: string, child: ChildProcess): Promise<void> {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`Vite exited early with code ${child.exitCode}`);
    try {
      const response = await fetch(url);
      if (response.ok) return;
    } catch {
      // Server is still starting.
    }
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

function loadCases(options: Options): SpecCase[] {
  let cases = loadSpecCases(getCasesDir()).filter((specCase) => !specCase.moves?.length);
  if (options.filter) {
    const needle = options.filter.toLocaleLowerCase();
    cases = cases.filter((specCase) => specCase.name.toLocaleLowerCase().includes(needle));
  }
  if (options.max !== undefined) cases = cases.slice(0, options.max);
  return cases;
}

async function prepareFuto(page: Page, baseUrl: string): Promise<void> {
  await page.addInitScript({ content: 'window.__name = (fn) => fn;' });
  await page.goto(`${baseUrl}/#/note/new`);
  await page.waitForSelector('.cm-editor');
  await page.waitForFunction(() => Boolean((window as any).__driver));
}

async function prepareReference(page: Page, baseUrl: string): Promise<void> {
  await page.goto(`${baseUrl}/factories/rich-text-factory/reference.html`);
  await page.waitForSelector('.tiptap');
  await page.waitForFunction(() => Boolean((window as any).__richTextDriver));
}

async function futoState(page: Page, specCase: SpecCase): Promise<DriverState> {
  return page.evaluate(async ({ markdown, cursor }) => {
    const driver = (window as any).__driver as Driver;
    await driver.setDoc(markdown);
    if (cursor) await driver.dispatch([{ type: 'place_cursor', line: cursor.line, ch: cursor.ch }]);
    else await driver.dispatch([{ type: 'blur' }]);
    const state = await driver.state();

    // The Obsidian driver intentionally ignores most cm-line containers, so
    // line-level fenced-code styling and task widgets aren't represented in
    // its decoration list. Add those two semantics only when their rendered
    // DOM hooks are actually present; source parsing alone must never claim a
    // feature rendered successfully.
    const lineStarts: number[] = [];
    let offset = 0;
    for (const line of state.doc.split('\n')) {
      lineStarts.push(offset);
      offset += line.length + 1;
    }
    const position = (pos: number) => {
      let line = 0;
      while (line + 1 < lineStarts.length && lineStarts[line + 1] <= pos) line += 1;
      return { line, ch: pos - lineStarts[line], pos };
    };

    if (document.querySelector('.cm-line.cm-md-code-block')) {
      const lines = state.doc.split('\n');
      let open: { start: number; contentStart: number } | null = null;
      for (let line = 0; line < lines.length; line += 1) {
        if (!/^\s*(`{3,}|~{3,})/.test(lines[line])) continue;
        if (!open) {
          open = {
            start: lineStarts[line],
            contentStart: lineStarts[line] + lines[line].length + 1,
          };
        } else {
          const contentEnd = lineStarts[line];
          state.decorations.push({
            from: position(open.start),
            to: position(lineStarts[line] + lines[line].length),
            kind: 'code-block',
            replaced: false,
            classes: ['cm-md-code-block'],
            text: state.doc.slice(open.contentStart, contentEnd).replace(/\n$/, ''),
          });
          open = null;
        }
      }
    }

    if (document.querySelector('.cm-md-task-checkbox')) {
      for (const [line, text] of state.doc.split('\n').entries()) {
        const match = text.match(/^\s*(?:[-+*]|\d+[.)])\s+\[[ xX]\]\s*(.*)$/);
        if (!match) continue;
        const contentStart = lineStarts[line] + text.length - match[1].length;
        state.decorations.push({
          from: position(contentStart),
          to: position(lineStarts[line] + text.length),
          kind: 'list-task-text',
          replaced: false,
          classes: ['cm-md-task'],
          text: match[1],
        });
      }
    }

    return state;
  }, { markdown: specCase.markdown, cursor: specCase.cursor ?? null });
}

async function richTextState(page: Page, markdown: string): Promise<RichTextState> {
  return page.evaluate(async (source) => {
    const driver = (window as any).__richTextDriver as RichTextDriver;
    await driver.setMarkdown(source);
    return driver.state();
  }, markdown);
}

function safeName(name: string): string {
  return name.replace(/[^a-z0-9_-]+/gi, '-').replace(/^-|-$/g, '');
}

async function capturePair(futoPage: Page, richPage: Page, name: string, capturesDir: string): Promise<void> {
  const screenshotDir = resolve(capturesDir, 'screenshots');
  mkdirSync(screenshotDir, { recursive: true });
  await futoPage.locator('.cm-editor').screenshot({ path: resolve(screenshotDir, `${safeName(name)}.futo.png`) });
  await richPage.locator('.tiptap').screenshot({ path: resolve(screenshotDir, `${safeName(name)}.rich.png`) });
}

async function installVisualTheme(futoPage: Page, richPage: Page): Promise<void> {
  const css = `
    html, body { background: #111 !important; color: #f4f4f4 !important; }
    .cm-editor, .tiptap {
      width: 740px !important;
      min-height: 0 !important;
      background: #111 !important;
      color: #f4f4f4 !important;
      font-family: Barlow, system-ui, sans-serif !important;
      font-size: 18px !important;
      line-height: 1.55 !important;
    }
    .cm-editor *, .cm-scroller, .cm-content {
      background: #111 !important;
      color: #f4f4f4 !important;
    }
    .cm-editor .cm-content, .tiptap { padding: 16px !important; }
    .cm-md-link, .cm-md-code { color: #ff7a2f !important; }
  `;
  await Promise.all([
    futoPage.addStyleTag({ content: css }),
    richPage.addStyleTag({ content: css }),
  ]);
}

function summarize(reports: ScenarioReport[]) {
  const passed = reports.filter((report) => !report.error && report.divergences.length === 0).length;
  const errored = reports.filter((report) => report.error).length;
  const buckets: Record<string, number> = {};
  for (const report of reports) {
    for (const divergence of report.divergences) {
      buckets[divergence.kind] = (buckets[divergence.kind] ?? 0) + 1;
    }
  }
  return {
    total: reports.length,
    passed,
    errored,
    satisfaction: reports.length === 0 ? 0 : passed / reports.length,
    buckets,
  };
}

async function main(): Promise<void> {
  const options = parseArgs(process.argv.slice(2));
  const root = process.cwd();
  const port = slotPort(root);
  const baseUrl = `http://127.0.0.1:${port}`;
  const capturesDir = resolve(root, 'factories/rich-text-factory/captures');
  const cases = loadCases(options);
  if (cases.length === 0) throw new Error('No static markdown-spec cases matched');

  const vite = spawn('pnpm', viteCommandArgs(port), {
    cwd: root,
    env: { ...process.env, VITE_WHATS_A_MARKDOWN: 'true' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let serverOutput = '';
  vite.stdout?.on('data', (chunk) => { serverOutput += String(chunk); });
  vite.stderr?.on('data', (chunk) => { serverOutput += String(chunk); });

  let browser: Browser | undefined;
  try {
    await waitForServer(baseUrl, vite);
    browser = await chromium.launch({ headless: !options.headed });
    const context = await browser.newContext({ viewport: { width: 1100, height: 900 } });
    const futoPage = await context.newPage();
    const richPage = await context.newPage();
    await Promise.all([prepareFuto(futoPage, baseUrl), prepareReference(richPage, baseUrl)]);
    if (options.visual) await installVisualTheme(futoPage, richPage);

    const reports: ScenarioReport[] = [];
    for (const [index, specCase] of cases.entries()) {
      try {
        const [futoNotes, richText] = await Promise.all([
          futoState(futoPage, specCase),
          richTextState(richPage, specCase.markdown),
        ]);
        const divergences = diffRichTextStates(futoNotes, richText);
        reports.push({
          name: specCase.name,
          complexity: specCase.complexity,
          satisfaction: divergences.length === 0 ? 1 : 0,
          divergences,
          futoNotes,
          richText,
        });
        if (options.visual) await capturePair(futoPage, richPage, specCase.name, capturesDir);
        const detail = divergences[0] ? ` — ${divergences[0].kind}: ${divergences[0].detail}` : '';
        console.log(`[${String(index + 1).padStart(3)}/${cases.length}] ${specCase.name.padEnd(42)} ${divergences.length ? `${divergences.length} div` : 'OK'}${detail}`);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        reports.push({
          name: specCase.name,
          complexity: specCase.complexity,
          satisfaction: 0,
          divergences: [],
          error: message,
        });
        console.log(`[${String(index + 1).padStart(3)}/${cases.length}] ${specCase.name.padEnd(42)} ERROR — ${message}`);
      }
    }

    const summary = summarize(reports);
    mkdirSync(capturesDir, { recursive: true });
    writeFileSync(resolve(capturesDir, 'last-run.json'), `${JSON.stringify({ summary, reports }, null, 2)}\n`);
    console.log(`\n${summary.passed}/${summary.total} exact semantic matches · satisfaction ${summary.satisfaction.toFixed(3)} · ${summary.errored} errors`);
    console.log(`Report: ${resolve(capturesDir, 'last-run.json')}`);
    process.exitCode = summary.satisfaction === 1 ? 0 : 1;
  } catch (error) {
    console.error(error);
    if (serverOutput) console.error(serverOutput.slice(-4000));
    process.exitCode = 2;
  } finally {
    await browser?.close();
    vite.kill('SIGTERM');
  }
}

await main();
