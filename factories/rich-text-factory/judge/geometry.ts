import type { Page } from '@playwright/test';
import type {
  RichTextGeometryObservation,
  RichTextGeometryPoint,
} from '../protocol';

export interface GeometryWord {
  text: string;
  occurrence: number;
  start: number;
  end: number;
}

export interface GeometrySurfaceSnapshot {
  visibleText: string;
  words: GeometryWord[];
  listRanges: Array<{ start: number; end: number; gutterSelectable?: boolean }>;
}

export interface GeometryProbeTarget {
  word: string;
  occurrence: number;
  offset: number;
  dx: number;
}

export interface GeometryProbe {
  name: string;
  kind: 'click' | 'drag';
  targets: GeometryProbeTarget[];
}

type SurfaceKind = 'futo' | 'rich';

const ROOT_SELECTORS: Record<SurfaceKind, string> = {
  futo: '.cm-content[data-factory-target="true"]',
  rich: '.tiptap',
};

const FUTO_IGNORED_SELECTOR =
  '.cm-md-bullet, .cm-md-number, .cm-md-task-checkbox-wrapper, .cm-md-quote-marker-hidden, .cm-md-code-lang-label, .cm-md-table-wrapper, .sf-table, [aria-hidden="true"]';
const RICH_IGNORED_SELECTOR = 'table';

function ignoredSelector(kind: SurfaceKind): string {
  return kind === 'futo' ? FUTO_IGNORED_SELECTOR : RICH_IGNORED_SELECTOR;
}

function wordKey(word: Pick<GeometryWord, 'text' | 'occurrence'>): string {
  return `${word.text}\u0000${word.occurrence}`;
}

function safeLabel(text: string): string {
  return text.replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-|-$/g, '').slice(0, 28) || 'word';
}

function target(word: GeometryWord, edge: 'start' | 'middle' | 'end', dx = 0): GeometryProbeTarget {
  const offset = edge === 'start'
    ? 0
    : edge === 'end'
      ? word.text.length
      : Math.floor(word.text.length / 2);
  return { word: word.text, occurrence: word.occurrence, offset, dx };
}

export function buildGeometryProbes(
  futo: GeometrySurfaceSnapshot,
  rich: GeometrySurfaceSnapshot,
): GeometryProbe[] {
  const richWords = new Set(rich.words.map(wordKey));
  const common = (word: GeometryWord): boolean => richWords.has(wordKey(word));
  const probes: GeometryProbe[] = [];

  for (const [index, word] of futo.words.filter(common).entries()) {
    probes.push({
      name: `click-${String(index + 1).padStart(3, '0')}-${safeLabel(word.text)}-${word.occurrence + 1}`,
      kind: 'click',
      targets: [target(word, 'middle')],
    });
  }

  const listEntries = futo.listRanges.map((range) => ({
    range,
    words: futo.words.filter((word) => common(word) && word.start >= range.start && word.end <= range.end),
  })).filter((entry) => entry.words.length > 0);

  for (const [index, { words }] of listEntries.entries()) {
    const first = words[0];
    const last = words[words.length - 1];
    const number = index + 1;
    probes.push(
      {
        name: `drag-list-${number}-text-forward`,
        kind: 'drag',
        targets: [target(first, 'start'), target(last, 'end')],
      },
      {
        name: `drag-list-${number}-text-backward`,
        kind: 'drag',
        targets: [target(last, 'end'), target(first, 'start')],
      },
    );
    if (listEntries[index].range.gutterSelectable !== false) probes.push(
      {
        name: `drag-list-${number}-gutter-forward`,
        kind: 'drag',
        targets: [target(first, 'start', -14), target(last, 'end')],
      },
      {
        name: `drag-list-${number}-gutter-backward`,
        kind: 'drag',
        targets: [target(last, 'end'), target(first, 'start', -14)],
      },
    );
  }

  for (let index = 0; index + 1 < listEntries.length; index += 1) {
    const current = listEntries[index];
    const next = listEntries[index + 1];
    // Flat visible offsets have no synthetic block separators. Consecutive
    // list rows therefore touch exactly; a gap means unrelated lists with
    // intervening content, which cannot be covered by one viewport drag and
    // would turn an off-screen mouse move into a false finding.
    if (current.range.end !== next.range.start) continue;
    if (current.range.gutterSelectable === false) continue;
    const first = current.words[0];
    const nextWords = next.words;
    const last = nextWords[nextWords.length - 1];
    probes.push(
      {
        name: `drag-list-${index + 1}-to-${index + 2}-gutter-forward`,
        kind: 'drag',
        targets: [target(first, 'start', -14), target(last, 'end')],
      },
      {
        name: `drag-list-${index + 1}-to-${index + 2}-gutter-backward`,
        kind: 'drag',
        targets: [target(last, 'end'), target(first, 'start', -14)],
      },
    );
  }

  return probes;
}

export async function setGeometryMarkdown(
  futoPage: Page,
  richPage: Page,
  markdown: string,
): Promise<void> {
  await Promise.all([
    futoPage.evaluate(async (source) => {
      const driver = (window as any).__driver;
      if (!driver) throw new Error('FUTO driver not found');
      await driver.setDoc(source);
    }, markdown),
    richPage.evaluate(async (source) => {
      const driver = (window as any).__richTextDriver;
      if (!driver) throw new Error('TipTap driver not found');
      await driver.setMarkdown(source);
    }, markdown),
  ]);
  await Promise.all([futoPage.waitForTimeout(50), richPage.waitForTimeout(50)]);
}

export async function readGeometrySurface(
  page: Page,
  kind: SurfaceKind,
): Promise<GeometrySurfaceSnapshot> {
  return page.evaluate(({ rootSelector, ignoredSelector, surfaceKind }) => {
    const root = document.querySelector(rootSelector);
    if (!(root instanceof HTMLElement)) throw new Error(`Geometry root not found: ${rootSelector}`);
    const ignored = (node: Node): boolean => Boolean(
      ignoredSelector &&
      (node.parentElement ?? (node instanceof Element ? node : null))?.closest(ignoredSelector),
    );
    const nodes: Text[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      if (!ignored(node)) nodes.push(node as Text);
      node = walker.nextNode();
    }
    const visibleText = nodes.map((textNode) => textNode.data).join('');
    const counts = new Map<string, number>();
    let nodeStart = 0;
    const words = nodes.flatMap((textNode) => {
      const matches = [...textNode.data.matchAll(/[\p{L}\p{N}]+/gu)].map((match) => {
        const text = match[0];
        const occurrence = counts.get(text) ?? 0;
        counts.set(text, occurrence + 1);
        return {
          text,
          occurrence,
          start: nodeStart + match.index,
          end: nodeStart + match.index + text.length,
        };
      });
      nodeStart += textNode.length;
      return matches;
    });
    const offsetTo = (boundaryNode: Node, boundaryOffset: number): number => {
      const range = document.createRange();
      range.setStart(root, 0);
      range.setEnd(boundaryNode, boundaryOffset);
      const fragment = range.cloneContents();
      if (ignoredSelector) fragment.querySelectorAll(ignoredSelector).forEach((element) => element.remove());
      return fragment.textContent?.length ?? 0;
    };
    const listSelector = surfaceKind === 'futo'
      ? '.cm-line.cm-md-list-line'
      : 'li > p, li[data-type="taskItem"] > div > p';
    const listRanges = [...root.querySelectorAll(listSelector)].flatMap((element) => {
      const start = offsetTo(element, 0);
      const end = offsetTo(element, element.childNodes.length);
      const gutterSelectable = surfaceKind !== 'futo' || !element.querySelector('.cm-md-task-checkbox-wrapper');
      return end > start ? [{ start, end, gutterSelectable }] : [];
    });
    return { visibleText, words, listRanges };
  }, {
    rootSelector: ROOT_SELECTORS[kind],
    ignoredSelector: ignoredSelector(kind),
    surfaceKind: kind,
  });
}

async function resolveTargetPoints(
  page: Page,
  kind: SurfaceKind,
  targets: GeometryProbeTarget[],
): Promise<RichTextGeometryPoint[]> {
  return page.evaluate(async ({ rootSelector, ignoredSelector, requestedTargets }) => {
    const root = document.querySelector(rootSelector);
    if (!(root instanceof HTMLElement)) throw new Error(`Geometry root not found: ${rootSelector}`);
    const ignored = (node: Node): boolean => Boolean(
      ignoredSelector &&
      (node.parentElement ?? (node instanceof Element ? node : null))?.closest(ignoredSelector),
    );
    const textNodes = (): Text[] => {
      const result: Text[] = [];
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      let node = walker.nextNode();
      while (node) {
        if (!ignored(node)) result.push(node as Text);
        node = walker.nextNode();
      }
      return result;
    };
    const targetOffsets = (): number[] => {
      const nodes = textNodes();
      const counts = new Map<string, number>();
      let nodeStart = 0;
      const matches = nodes.flatMap((node) => {
        const nodeMatches = [...node.data.matchAll(/[\p{L}\p{N}]+/gu)].map((match) => {
          const occurrence = counts.get(match[0]) ?? 0;
          counts.set(match[0], occurrence + 1);
          return { text: match[0], occurrence, start: nodeStart + match.index };
        });
        nodeStart += node.length;
        return nodeMatches;
      });
      return requestedTargets.map((target) => {
        const match = matches.find((candidate) => (
          candidate.text === target.word && candidate.occurrence === target.occurrence
        ));
        if (!match) throw new Error(`Geometry word not found: ${target.word}#${target.occurrence + 1}`);
        if (target.offset < 0 || target.offset > target.word.length) {
          throw new Error(`Invalid geometry offset ${target.offset} for ${target.word}`);
        }
        return match.start + target.offset;
      });
    };
    const nodeAtCharacter = (nodes: Text[], character: number): { node: Text; offset: number } => {
      let consumed = 0;
      for (const node of nodes) {
        if (character < consumed + node.length) return { node, offset: character - consumed };
        consumed += node.length;
      }
      const last = nodes[nodes.length - 1];
      if (!last) throw new Error('Geometry surface has no visible text');
      return { node: last, offset: Math.max(0, last.length - 1) };
    };
    const scrollNodes = textNodes();
    const scrollOffsets = targetOffsets();
    const scrollCharacter = Math.min(
      Math.max(0, scrollOffsets[0]),
      Math.max(0, scrollNodes.reduce((sum, node) => sum + node.length, 0) - 1),
    );
    nodeAtCharacter(scrollNodes, scrollCharacter).node.parentElement?.scrollIntoView({
      block: 'center',
      inline: 'nearest',
    });
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

    const nodes = textNodes();
    const visibleLength = nodes.reduce((sum, node) => sum + node.length, 0);
    return targetOffsets().map((offset, index) => {
      const usePrevious = offset >= visibleLength || requestedTargets[index].offset === requestedTargets[index].word.length;
      const character = usePrevious ? Math.max(0, offset - 1) : offset;
      const located = nodeAtCharacter(nodes, character);
      const range = document.createRange();
      range.setStart(located.node, located.offset);
      range.setEnd(located.node, located.offset + 1);
      const rect = range.getBoundingClientRect();
      const x = (usePrevious ? rect.right - 0.75 : rect.left + 0.75) + requestedTargets[index].dx;
      const y = rect.top + rect.height / 2;
      return {
        offset,
        x,
        y,
        documentX: x + window.scrollX,
        documentY: y + window.scrollY,
        height: rect.height,
      };
    });
  }, {
    rootSelector: ROOT_SELECTORS[kind],
    ignoredSelector: ignoredSelector(kind),
    requestedTargets: targets,
  });
}

async function captureGeometryObservation(
  page: Page,
  kind: SurfaceKind,
  probe: GeometryProbe,
  targetPoints: RichTextGeometryPoint[],
): Promise<RichTextGeometryObservation> {
  const capture = await page.evaluate(({ rootSelector, ignoredSelector }) => {
    const root = document.querySelector(rootSelector);
    if (!(root instanceof HTMLElement)) throw new Error(`Geometry root not found: ${rootSelector}`);
    const ignored = (node: Node): boolean => Boolean(
      ignoredSelector &&
      (node.parentElement ?? (node instanceof Element ? node : null))?.closest(ignoredSelector),
    );
    const nodes: Text[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();
    while (current) {
      if (!ignored(current)) nodes.push(current as Text);
      current = walker.nextNode();
    }
    const visibleText = nodes.map((node) => node.data).join('');
    const selection = window.getSelection();
    if (!selection?.anchorNode || !selection.focusNode) throw new Error('Geometry selection not found');
    const offsetTo = (boundaryNode: Node, boundaryOffset: number): number => {
      if (!root.contains(boundaryNode) && boundaryNode !== root) return 0;
      const range = document.createRange();
      range.setStart(root, 0);
      range.setEnd(boundaryNode, boundaryOffset);
      const fragment = range.cloneContents();
      if (ignoredSelector) fragment.querySelectorAll(ignoredSelector).forEach((element) => element.remove());
      return fragment.textContent?.length ?? 0;
    };
    const anchor = offsetTo(selection.anchorNode, selection.anchorOffset);
    const head = offsetTo(selection.focusNode, selection.focusOffset);
    return { visibleText, anchor, head };
  }, {
    rootSelector: ROOT_SELECTORS[kind],
    ignoredSelector: ignoredSelector(kind),
  });
  const actualTargets: GeometryProbeTarget[] = [capture.anchor, capture.head].map((offset) => ({
    word: '',
    occurrence: 0,
    offset,
    dx: 0,
  }));
  const actualPoints = await page.evaluate(({ rootSelector, ignoredSelector, offsets }) => {
    const root = document.querySelector(rootSelector);
    if (!(root instanceof HTMLElement)) throw new Error(`Geometry root not found: ${rootSelector}`);
    const ignored = (node: Node): boolean => Boolean(
      ignoredSelector &&
      (node.parentElement ?? (node instanceof Element ? node : null))?.closest(ignoredSelector),
    );
    const nodes: Text[] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();
    while (current) {
      if (!ignored(current)) nodes.push(current as Text);
      current = walker.nextNode();
    }
    const length = nodes.reduce((sum, node) => sum + node.length, 0);
    const locate = (character: number): { node: Text; offset: number } => {
      let consumed = 0;
      for (const node of nodes) {
        if (character < consumed + node.length) return { node, offset: character - consumed };
        consumed += node.length;
      }
      const last = nodes[nodes.length - 1];
      if (!last) throw new Error('Geometry surface has no visible text');
      return { node: last, offset: Math.max(0, last.length - 1) };
    };
    return offsets.map((offset) => {
      const usePrevious = offset >= length;
      const character = usePrevious ? Math.max(0, offset - 1) : Math.max(0, offset);
      const found = locate(character);
      const range = document.createRange();
      range.setStart(found.node, found.offset);
      range.setEnd(found.node, found.offset + 1);
      const rect = range.getBoundingClientRect();
      const x = usePrevious ? rect.right - 0.75 : rect.left + 0.75;
      const y = rect.top + rect.height / 2;
      return {
        offset,
        x,
        y,
        documentX: x + window.scrollX,
        documentY: y + window.scrollY,
        height: rect.height,
      };
    });
  }, {
    rootSelector: ROOT_SELECTORS[kind],
    ignoredSelector: ignoredSelector(kind),
    offsets: actualTargets.map((item) => item.offset),
  });
  const expectedSelection = probe.kind === 'click'
    ? { anchor: targetPoints[0].offset, head: targetPoints[0].offset }
    : { anchor: targetPoints[0].offset, head: targetPoints[1].offset };
  const from = Math.min(capture.anchor, capture.head);
  const to = Math.max(capture.anchor, capture.head);
  return {
    name: probe.name,
    kind: probe.kind,
    visibleText: capture.visibleText,
    expectedSelection,
    actualSelection: { anchor: capture.anchor, head: capture.head },
    selectedText: capture.visibleText.slice(from, to),
    targetPoints,
    actualPoints: probe.kind === 'click' ? [actualPoints[0]] : actualPoints,
  };
}

export async function runGeometryProbe(
  page: Page,
  kind: SurfaceKind,
  probe: GeometryProbe,
): Promise<RichTextGeometryObservation> {
  const points = await resolveTargetPoints(page, kind, probe.targets);
  if (probe.kind === 'click') {
    await page.mouse.click(points[0].x, points[0].y);
  } else {
    await page.mouse.move(points[0].x, points[0].y);
    await page.mouse.down();
    await page.mouse.move(points[1].x, points[1].y, { steps: 12 });
    await page.mouse.up();
  }
  await page.waitForTimeout(30);
  return captureGeometryObservation(page, kind, probe, points);
}
