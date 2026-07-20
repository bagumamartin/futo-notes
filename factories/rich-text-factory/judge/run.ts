import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { spawn, type ChildProcess } from 'node:child_process';
import { resolve } from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';
import { getCasesDir, loadSpecCases } from '../../../markdown-spec/loader';
import type { SpecCase } from '../../../markdown-spec/schema';
import type { Driver, DriverState } from '../../obsidian-factory/driver/protocol';
import { RICH_TEXT_INTERACTIONS } from '../interactions';
import type {
  RichTextDriver,
  RichTextGeometryObservation,
  RichTextInteractionScenario,
  RichTextInteractionState,
  RichTextState,
} from '../protocol';
import {
  diffRichTextInteractionStates,
  diffRichTextGeometryObservations,
  diffRichTextStates,
  futoSemanticKeys,
  richSemanticKeys,
  type RichTextDivergence,
  type RichTextInteractionDivergence,
  type RichTextGeometryDivergence,
} from './diff';
import {
  buildGeometryProbes,
  readGeometrySurface,
  runGeometryProbe,
  setGeometryMarkdown,
} from './geometry';
import { viteCommandArgs } from './server';

interface Options {
  filter?: string;
  max?: number;
  headed: boolean;
  visual: boolean;
  interactionsOnly: boolean;
  staticOnly: boolean;
  geometryFile?: string;
}

interface ScenarioReport {
  kind: 'static' | 'interaction' | 'geometry';
  name: string;
  complexity: number;
  satisfaction: number;
  divergences: Array<RichTextDivergence | RichTextInteractionDivergence | RichTextGeometryDivergence>;
  futoNotes?: DriverState;
  richText?: RichTextState;
  futoInteraction?: RichTextInteractionState;
  richInteraction?: RichTextInteractionState;
  futoGeometry?: RichTextGeometryObservation;
  richGeometry?: RichTextGeometryObservation;
  error?: string;
}

function parseArgs(argv: string[]): Options {
  const options: Options = {
    headed: false,
    visual: false,
    interactionsOnly: false,
    staticOnly: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--filter') options.filter = argv[++index];
    else if (arg === '--max') options.max = Number(argv[++index]);
    else if (arg === '--headed') options.headed = true;
    else if (arg === '--visual') options.visual = true;
    else if (arg === '--interactions-only') options.interactionsOnly = true;
    else if (arg === '--static-only') options.staticOnly = true;
    else if (arg === '--geometry') options.geometryFile = 'factories/rich-text-factory/fixtures/pointer-playground.md';
    else if (arg === '--geometry-file') {
      const pathParts: string[] = [];
      while (index + 1 < argv.length && !argv[index + 1].startsWith('--')) {
        pathParts.push(argv[++index]);
      }
      if (pathParts.length === 0) throw new Error('--geometry-file requires a path');
      // The justfile's variadic recipe is expanded by the shell, so a path
      // containing spaces may arrive as several argv entries even when the
      // caller quoted it. Reassemble those entries before resolving the file.
      options.geometryFile = pathParts.join(' ');
    }
    else if (arg === '--help') {
      console.log('Usage: just rich-text-factory [--filter text] [--max N] [--headed] [--visual] [--interactions-only|--static-only] [--geometry|--geometry-file path]');
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  if (options.interactionsOnly && options.staticOnly) {
    throw new Error('--interactions-only and --static-only are mutually exclusive');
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
  if (options.geometryFile) return [];
  if (options.interactionsOnly) return [];
  let cases = loadSpecCases(getCasesDir()).filter((specCase) => !specCase.moves?.length);
  if (options.filter) {
    const needle = options.filter.toLocaleLowerCase();
    cases = cases.filter((specCase) => specCase.name.toLocaleLowerCase().includes(needle));
  }
  if (options.max !== undefined) cases = cases.slice(0, options.max);
  return cases;
}

function loadInteractionCases(options: Options): RichTextInteractionScenario[] {
  if (options.geometryFile) return [];
  if (options.staticOnly) return [];
  if (!options.filter) return RICH_TEXT_INTERACTIONS;
  const needle = options.filter.toLocaleLowerCase();
  return RICH_TEXT_INTERACTIONS.filter((scenario) => scenario.name.toLocaleLowerCase().includes(needle));
}

async function prepareFuto(page: Page, baseUrl: string): Promise<void> {
  await page.addInitScript({ content: 'window.__name = (fn) => fn;' });
  await page.goto(`${baseUrl}/#/note/new`);
  await page.waitForSelector('.cm-editor');
  await page.waitForFunction(() => Boolean((window as any).__driver));
}

async function prepareReference(page: Page, baseUrl: string): Promise<void> {
  await page.addInitScript({ content: 'window.__name = (fn) => fn;' });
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

async function placeFutoCaretInText(page: Page, text: string, offset: number): Promise<void> {
  await page.evaluate(({ needle, caretOffset }) => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    const walker = document.createTreeWalker(view.contentDOM, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      const value = node.nodeValue ?? '';
      const start = value.indexOf(needle);
      if (start >= 0) {
        if (caretOffset < 0 || caretOffset > needle.length) {
          throw new Error(`Invalid caret offset ${caretOffset} for ${needle}`);
        }
        const position = view.posAtDOM(node, start + caretOffset);
        view.dispatch({ selection: { anchor: position, head: position } });
        view.focus();
        return;
      }
      node = walker.nextNode();
    }
    throw new Error(`Rendered text not found: ${needle}`);
  }, { needle: text, caretOffset: offset });
  await page.waitForTimeout(20);
}

async function placeFutoCaretInBlock(
  page: Page,
  kind: NonNullable<RichTextInteractionScenario['blockCaret']>['kind'],
  index: number,
  edge: 'start' | 'end',
): Promise<void> {
  await page.evaluate(({ blockKind, blockIndex, blockEdge }) => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    const selectors = {
      paragraph: '.cm-line:not(.cm-md-list-line):not(.cm-md-quote):not(.cm-md-code-block):not([class*="cm-md-h"])',
      'list-item': '.cm-line.cm-md-list-line',
      blockquote: '.cm-line.cm-md-quote',
      heading: '.cm-line[class*="cm-md-h"]',
    } as const;
    const block = view.contentDOM.querySelectorAll(selectors[blockKind]).item(blockIndex);
    if (!(block instanceof HTMLElement)) throw new Error(`Rendered ${blockKind} block ${blockIndex} not found`);
    const domOffset = blockEdge === 'start' ? 0 : block.childNodes.length;
    const position = view.posAtDOM(block, domOffset);
    view.dispatch({ selection: { anchor: position } });
    view.focus();
  }, { blockKind: kind, blockIndex: index, blockEdge: edge });
  await page.waitForTimeout(20);
}

async function selectFutoText(
  page: Page,
  anchorText: string,
  anchorOffset: number,
  headText: string,
  headOffset: number,
): Promise<void> {
  await page.evaluate(({ anchorNeedle, anchorAt, headNeedle, headAt }) => {
    const view = (window as any).__cmGetView?.();
    if (!view) throw new Error('CM EditorView not found');
    const find = (needle: string, offset: number): number => {
      const walker = document.createTreeWalker(view.contentDOM, NodeFilter.SHOW_TEXT);
      let node = walker.nextNode();
      while (node) {
        const value = node.nodeValue ?? '';
        const start = value.indexOf(needle);
        if (start >= 0) {
          if (offset < 0 || offset > needle.length) {
            throw new Error(`Invalid selection offset ${offset} for ${needle}`);
          }
          return view.posAtDOM(node, start + offset);
        }
        node = walker.nextNode();
      }
      throw new Error(`Rendered text not found: ${needle}`);
    };
    view.dispatch({
      selection: {
        anchor: find(anchorNeedle, anchorAt),
        head: find(headNeedle, headAt),
      },
    });
    view.focus();
  }, { anchorNeedle: anchorText, anchorAt: anchorOffset, headNeedle: headText, headAt: headOffset });
  await page.waitForTimeout(20);
}

async function applyInteractionActions(
  page: Page,
  actions: RichTextInteractionScenario['actions'],
): Promise<void> {
  const pointForText = async (text: string, offset: number): Promise<{ x: number; y: number }> => (
    page.evaluate(({ needle, caretOffset }) => {
      const root = document.querySelector('.cm-content[data-factory-target="true"], .tiptap');
      if (!(root instanceof HTMLElement)) throw new Error('Editable root not found for pointer action');
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      let node = walker.nextNode();
      while (node) {
        const value = node.nodeValue ?? '';
        const start = value.indexOf(needle);
        if (start >= 0) {
          if (caretOffset < 0 || caretOffset > needle.length) {
            throw new Error(`Invalid pointer offset ${caretOffset} for ${needle}`);
          }
          const range = document.createRange();
          if (caretOffset < needle.length) {
            range.setStart(node, start + caretOffset);
            range.setEnd(node, start + caretOffset + 1);
            const rect = range.getBoundingClientRect();
            return { x: rect.left + 0.5, y: rect.top + rect.height / 2 };
          }
          range.setStart(node, start + caretOffset - 1);
          range.setEnd(node, start + caretOffset);
          const rect = range.getBoundingClientRect();
          return { x: rect.right - 0.5, y: rect.top + rect.height / 2 };
        }
        node = walker.nextNode();
      }
      throw new Error(`Rendered text not found for pointer action: ${needle}`);
    }, { needle: text, caretOffset: offset })
  );

  for (const action of actions) {
    if (action.type === 'key') await page.keyboard.press(action.key);
    else if (action.type === 'type') await page.keyboard.type(action.text);
    else if (action.type === 'paste') {
      await page.evaluate(async (text) => navigator.clipboard.writeText(text), action.text);
      await page.keyboard.press('Meta+v');
    } else if (action.type === 'pasteHtml') {
      await page.evaluate(async ({ html, plain }) => {
        await navigator.clipboard.write([new ClipboardItem({
          'text/html': new Blob([html], { type: 'text/html' }),
          'text/plain': new Blob([plain], { type: 'text/plain' }),
        })]);
      }, { html: action.html, plain: action.text });
      await page.keyboard.press('Meta+v');
    } else if (action.type === 'compose') {
      const session = await page.context().newCDPSession(page);
      await session.send('Input.imeSetComposition', {
        text: action.text,
        selectionStart: action.text.length,
        selectionEnd: action.text.length,
      });
      await session.send('Input.insertText', { text: action.text });
      await session.detach();
    } else if (action.type === 'click') {
      const point = await pointForText(action.text, action.offset);
      await page.mouse.click(point.x, point.y, { clickCount: action.count ?? 1 });
    } else if (action.type === 'clickPastEnd') {
      const point = await pointForText(action.text, action.text.length);
      await page.mouse.click(point.x + (action.pixels ?? 32), point.y);
    } else if (action.type === 'drag') {
      const [anchor, head] = await Promise.all([
        pointForText(action.anchor.text, action.anchor.offset),
        pointForText(action.head.text, action.head.offset),
      ]);
      await page.mouse.move(anchor.x, anchor.y);
      await page.mouse.down();
      await page.mouse.move(head.x, head.y, { steps: 8 });
      await page.mouse.up();
    } else {
      const selector = page.locator(
        '.cm-content[data-factory-target="true"] .cm-md-task-checkbox, .tiptap input[type="checkbox"]',
      ).nth(action.index ?? 0);
      await selector.click();
    }
    await page.waitForTimeout(20);
  }
}

async function futoInteractionState(page: Page): Promise<RichTextInteractionState> {
  const capture = await page.evaluate(async () => {
    const driver = (window as any).__driver as Driver;
    const state = await driver.state();
    const root = document.querySelector('.cm-content[data-factory-target="true"]');
    if (!(root instanceof HTMLElement)) throw new Error('FUTO editor content root not found');
    const selection = window.getSelection();
    if (!selection?.anchorNode || !selection.focusNode) throw new Error('FUTO DOM selection not found');
    const ignoredSelector =
      '.cm-md-bullet, .cm-md-number, .cm-md-task-checkbox-wrapper, .cm-md-quote-marker-hidden, [aria-hidden="true"]';
    const ignoredWidget = (node: Node): boolean => Boolean(
      (node.parentElement ?? (node instanceof Element ? node : null))?.closest(
        ignoredSelector,
      ),
    );
    const textNodes: Text[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();
    while (current) {
      if (!ignoredWidget(current)) textNodes.push(current as Text);
      current = walker.nextNode();
    }
    const offsetTo = (node: Node, offset: number): number => {
      if (!root.contains(node) && node !== root) return 0;
      // Decoration rebuilds can leave the native selection on an element
      // boundary rather than in a text node. Clone the DOM prefix up to that
      // exact boundary, remove non-editable widget text, and measure what a
      // user can actually see. This works for both text and element anchors.
      const range = document.createRange();
      range.setStart(root, 0);
      range.setEnd(node, offset);
      const fragment = range.cloneContents();
      fragment.querySelectorAll(ignoredSelector).forEach((element) => element.remove());
      return fragment.textContent?.length ?? 0;
    };
    return {
      driverState: state,
      hasTaskWidgets: Boolean(document.querySelector('.cm-md-task-checkbox')),
      visibleText: textNodes.map((node) => node.data).join(''),
      visibleSelection: {
        anchor: offsetTo(selection.anchorNode, selection.anchorOffset),
        head: offsetTo(selection.focusNode, selection.focusOffset),
      },
    };
  });
  if (capture.hasTaskWidgets) {
    const lineStarts: number[] = [];
    let documentOffset = 0;
    for (const line of capture.driverState.doc.split('\n')) {
      lineStarts.push(documentOffset);
      documentOffset += line.length + 1;
    }
    const position = (pos: number) => {
      let line = 0;
      while (line + 1 < lineStarts.length && lineStarts[line + 1] <= pos) line += 1;
      return { line, ch: pos - lineStarts[line], pos };
    };
    for (const [line, text] of capture.driverState.doc.split('\n').entries()) {
      const match = text.match(/^\s*(?:[-+*]|\d+[.)])\s+\[[ xX]\]\s*(.*)$/);
      if (!match) continue;
      const contentStart = lineStarts[line] + text.length - match[1].length;
      capture.driverState.decorations.push({
        from: position(contentStart),
        to: position(lineStarts[line] + text.length),
        kind: 'list-task-text',
        replaced: false,
        classes: ['cm-md-task'],
        text: match[1],
      });
    }
  }
  const semanticKeys = futoSemanticKeys(capture.driverState);
  // Empty headings have no text span for the decoration driver to classify,
  // but the line-level heading block remains live editor structure.
  for (const line of capture.driverState.doc.split('\n')) {
    const emptyHeading = line.match(/^\s{0,3}(#{1,6})\s*$/);
    if (emptyHeading) semanticKeys.add(`heading-${emptyHeading[1].length}:`);
  }
  return {
    markdown: capture.driverState.doc,
    visibleText: capture.visibleText,
    visibleSelection: capture.visibleSelection,
    semanticKeys: [...semanticKeys].sort(),
  };
}

async function runFutoInteraction(
  page: Page,
  scenario: RichTextInteractionScenario,
): Promise<RichTextInteractionState> {
  await page.evaluate(async (markdown) => {
    const driver = (window as any).__driver as Driver;
    await driver.setDoc(markdown);
  }, scenario.markdown);
  if (scenario.selection) {
    await selectFutoText(
      page,
      scenario.selection.anchor.text,
      scenario.selection.anchor.offset,
      scenario.selection.head.text,
      scenario.selection.head.offset,
    );
  } else if (scenario.caret) {
    await placeFutoCaretInText(page, scenario.caret.text, scenario.caret.offset);
  } else if (scenario.blockCaret) {
    await placeFutoCaretInBlock(
      page,
      scenario.blockCaret.kind,
      scenario.blockCaret.index ?? 0,
      scenario.blockCaret.edge ?? 'end',
    );
  } else {
    throw new Error(`Interaction ${scenario.name} has no initial selection`);
  }
  await applyInteractionActions(page, scenario.actions);
  return futoInteractionState(page);
}

async function runFutoInteractionResilient(
  page: Page,
  baseUrl: string,
  scenario: RichTextInteractionScenario,
): Promise<RichTextInteractionState> {
  try {
    return await runFutoInteraction(page, scenario);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    const editorRemounted =
      message.includes('Execution context was destroyed') ||
      message.includes("reading 'setDoc'") ||
      message.includes("reading 'state'") ||
      message.includes('CM EditorView not found');
    if (!editorRemounted) throw error;

    // Editing the shared app's `/note/new` surface can trigger its normal
    // autosave route replacement. Re-establish a fresh factory editor and
    // retry only the interrupted scenario; never carry partial state forward.
    await prepareFuto(page, baseUrl);
    return runFutoInteraction(page, scenario);
  }
}

async function runRichInteraction(
  page: Page,
  scenario: RichTextInteractionScenario,
): Promise<RichTextInteractionState> {
  await page.evaluate(async ({ markdown, caret, blockCaret, selection }) => {
    const driver = (window as any).__richTextDriver as RichTextDriver;
    await driver.setMarkdown(markdown);
    if (selection) {
      await driver.selectBetween(
        selection.anchor.text,
        selection.anchor.offset,
        selection.head.text,
        selection.head.offset,
      );
    }
    else if (caret) await driver.placeCaretInText(caret.text, caret.offset);
    else if (blockCaret) {
      await driver.placeCaretInBlock(
        blockCaret.kind,
        blockCaret.index ?? 0,
        blockCaret.edge ?? 'end',
      );
    }
    else throw new Error('Interaction has no initial selection');
  }, {
    markdown: scenario.markdown,
    caret: scenario.caret,
    blockCaret: scenario.blockCaret,
    selection: scenario.selection,
  });
  await applyInteractionActions(page, scenario.actions);
  const state = await page.evaluate(async () => {
    const driver = (window as any).__richTextDriver as RichTextDriver;
    return driver.state();
  });
  return {
    markdown: state.markdown,
    visibleText: state.visibleText,
    visibleSelection: state.visibleSelection,
    semanticKeys: [...richSemanticKeys(state)].sort(),
  };
}

function safeName(name: string): string {
  return name.replace(/[^a-z0-9_-]+/gi, '-').replace(/^-|-$/g, '');
}

async function capturePair(futoPage: Page, richPage: Page, name: string, capturesDir: string): Promise<void> {
  const screenshotDir = resolve(capturesDir, 'screenshots');
  mkdirSync(screenshotDir, { recursive: true });
  // FUTO owns reading insets outside `.cm-content`. Crop an equivalent 16px
  // reading inset around the real content box without capturing the flex
  // container's remaining viewport height.
  const contentBox = await futoPage.locator('.cm-content[data-factory-target="true"]').boundingBox();
  if (!contentBox) throw new Error('FUTO content box not found for visual capture');
  await futoPage.screenshot({
    path: resolve(screenshotDir, `${safeName(name)}.futo.png`),
    clip: {
      x: Math.max(0, contentBox.x - 16),
      y: Math.max(0, contentBox.y - 16),
      width: contentBox.width + 32,
      height: contentBox.height + 32,
    },
  });
  await richPage.locator('.tiptap').screenshot({ path: resolve(screenshotDir, `${safeName(name)}.rich.png`) });
}

async function captureGeometryPair(
  futoPage: Page,
  richPage: Page,
  name: string,
  capturesDir: string,
): Promise<void> {
  const screenshotDir = resolve(capturesDir, 'screenshots');
  mkdirSync(screenshotDir, { recursive: true });
  await Promise.all([
    futoPage.screenshot({ path: resolve(screenshotDir, `${safeName(name)}.futo.png`) }),
    richPage.screenshot({ path: resolve(screenshotDir, `${safeName(name)}.rich.png`) }),
  ]);
}

async function installVisualTheme(futoPage: Page, richPage: Page): Promise<void> {
  const css = `
    html {
      --color-text: #f4f4f4;
      --color-muted: #aaa;
      --color-primary: #ff7a2f;
      --color-primary-hover: #ff955d;
      --ink-rgb: 244, 244, 244;
      --font-sans: Barlow, system-ui, sans-serif;
      --font-serif: Barlow, system-ui, sans-serif;
    }
    html, body { background: #111 !important; color: #f4f4f4 !important; }
    .cm-content, .tiptap {
      width: 740px !important;
      min-height: 0 !important;
      background: #111 !important;
      color: #f4f4f4 !important;
      font-family: Barlow, system-ui, sans-serif !important;
      font-size: 18px !important;
      line-height: 1.55 !important;
    }
    .cm-editor, .cm-scroller, .cm-content {
      background: #111 !important;
      color: #f4f4f4 !important;
    }
    .editor-container, .tiptap {
      padding: 16px !important;
      box-sizing: border-box !important;
      width: 740px !important;
      max-width: 740px !important;
    }
    .editor-container {
      min-height: 0 !important;
      height: auto !important;
      background: #111 !important;
    }
    .cm-content[data-factory-target="true"] {
      width: auto !important;
      padding: 0 !important;
    }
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
  const interactionCases = loadInteractionCases(options);
  const geometryMarkdown = options.geometryFile
    ? readFileSync(resolve(root, options.geometryFile), 'utf8')
    : undefined;
  if (cases.length === 0 && interactionCases.length === 0 && geometryMarkdown === undefined) {
    throw new Error('No rich-text cases matched');
  }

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
    await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: baseUrl });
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
          kind: 'static',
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
          kind: 'static',
          name: specCase.name,
          complexity: specCase.complexity,
          satisfaction: 0,
          divergences: [],
          error: message,
        });
        console.log(`[${String(index + 1).padStart(3)}/${cases.length}] ${specCase.name.padEnd(42)} ERROR — ${message}`);
      }
    }

    for (const [index, scenario] of interactionCases.entries()) {
      try {
        const futoInteraction = await runFutoInteractionResilient(futoPage, baseUrl, scenario);
        const richInteraction = await runRichInteraction(richPage, scenario);
        const divergences = diffRichTextInteractionStates(
          futoInteraction,
          richInteraction,
          scenario.expectedMarkdown,
        );
        reports.push({
          kind: 'interaction',
          name: scenario.name,
          complexity: 1,
          satisfaction: divergences.length === 0 ? 1 : 0,
          divergences,
          futoInteraction,
          richInteraction,
        });
        const detail = divergences[0] ? ` — ${divergences[0].kind}: ${divergences[0].detail}` : '';
        console.log(`[I ${String(index + 1).padStart(2)}/${interactionCases.length}] ${scenario.name.padEnd(42)} ${divergences.length ? `${divergences.length} div` : 'OK'}${detail}`);
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        reports.push({
          kind: 'interaction',
          name: scenario.name,
          complexity: 1,
          satisfaction: 0,
          divergences: [],
          error: message,
        });
        console.log(`[I ${String(index + 1).padStart(2)}/${interactionCases.length}] ${scenario.name.padEnd(42)} ERROR — ${message}`);
      }
    }

    if (geometryMarkdown !== undefined) {
      await setGeometryMarkdown(futoPage, richPage, geometryMarkdown);
      const [futoSurface, richSurface] = await Promise.all([
        readGeometrySurface(futoPage, 'futo'),
        readGeometrySurface(richPage, 'rich'),
      ]);
      let probes = buildGeometryProbes(futoSurface, richSurface);
      if (options.filter) {
        const needle = options.filter.toLocaleLowerCase();
        probes = probes.filter((probe) => probe.name.toLocaleLowerCase().includes(needle));
      }
      if (options.max !== undefined) probes = probes.slice(0, options.max);
      if (probes.length === 0) throw new Error('No pointer geometry probes matched');
      console.log(
        `\nGeometry sweep: ${probes.length} probes · ` +
        `${futoSurface.words.length} FUTO words · ${richSurface.words.length} TipTap words · ` +
        `${futoSurface.listRanges.length} rendered FUTO list rows`,
      );

      for (const [index, probe] of probes.entries()) {
        try {
          const futoGeometry = await runGeometryProbe(futoPage, 'futo', probe);
          const richGeometry = await runGeometryProbe(richPage, 'rich', probe);
          const divergences = diffRichTextGeometryObservations(futoGeometry, richGeometry);
          reports.push({
            kind: 'geometry',
            name: probe.name,
            complexity: 1,
            satisfaction: divergences.length === 0 ? 1 : 0,
            divergences,
            futoGeometry,
            richGeometry,
          });
          if (options.visual && divergences.length > 0) {
            await captureGeometryPair(futoPage, richPage, probe.name, capturesDir);
          }
          const detail = divergences[0] ? ` — ${divergences[0].kind}: ${divergences[0].detail}` : '';
          console.log(
            `[G ${String(index + 1).padStart(3)}/${probes.length}] ` +
            `${probe.name.padEnd(52)} ${divergences.length ? `${divergences.length} div` : 'OK'}${detail}`,
          );
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          reports.push({
            kind: 'geometry',
            name: probe.name,
            complexity: 1,
            satisfaction: 0,
            divergences: [],
            error: message,
          });
          console.log(`[G ${String(index + 1).padStart(3)}/${probes.length}] ${probe.name.padEnd(52)} ERROR — ${message}`);
        }
      }
    }

    const summary = summarize(reports);
    mkdirSync(capturesDir, { recursive: true });
    writeFileSync(resolve(capturesDir, 'last-run.json'), `${JSON.stringify({
      summary,
      geometryFile: options.geometryFile ? resolve(root, options.geometryFile) : null,
      reports,
    }, null, 2)}\n`);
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
