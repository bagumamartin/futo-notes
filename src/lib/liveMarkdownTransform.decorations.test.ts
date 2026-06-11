// @vitest-environment jsdom
/**
 * Regression tests for liveMarkdownTransform decoration correctness and
 * performance-sensitive hot paths. Guards against:
 * - Wikilink/tag decoration regressions (hiding, styling, code-block skipping)
 * - Full-document string materializations in wikilink processing (must use line-by-line)
 * - Stale syntax trees after ensureSyntaxTree removal from selection-only paths
 */

import { describe, it, expect, afterEach, vi } from 'vitest';
import { Text } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { markdown } from '@codemirror/lang-markdown';
import { liveMarkdownTransform, liveMarkdownRefresh } from './liveMarkdownTransform';
import { _replaceTestNotesForBench } from './notes.svelte';
import type { NotePreview } from '../types';

interface DecoInfo {
  from: number;
  to: number;
  class?: string;
  attributes?: Record<string, string>;
}

const views: EditorView[] = [];

afterEach(() => {
  for (const v of views) v.destroy();
  views.length = 0;
  _replaceTestNotesForBench([]);
  vi.restoreAllMocks();
});

function setup(doc: string): EditorView {
  const view = new EditorView({
    doc,
    extensions: [markdown(), liveMarkdownTransform],
    parent: document.body,
  });
  views.push(view);
  return view;
}

function note(id: string): NotePreview {
  return {
    id,
    title: id.split('/').pop() ?? id,
    preview: '',
    modificationTime: Date.now(),
    tags: [],
  };
}

/** Collect all decorations from the plugin's DecorationSet. */
function collectDecos(view: EditorView): DecoInfo[] {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const plugin: any = view.plugin(liveMarkdownTransform);
  if (!plugin) throw new Error('liveMarkdownTransform plugin not found');
  const result: DecoInfo[] = [];
  const cur = plugin.decorations.iter();
  while (cur.value) {
    const spec = cur.value.spec;
    const info: DecoInfo = { from: cur.from, to: cur.to };
    if (spec.class) info.class = spec.class;
    if (spec.attributes) info.attributes = spec.attributes;
    result.push(info);
    cur.next();
  }
  return result;
}

function withClass(decos: DecoInfo[], cls: string): DecoInfo[] {
  return decos.filter(d => d.class?.includes(cls));
}

function withClassToken(decos: DecoInfo[], cls: string): DecoInfo[] {
  return decos.filter(d => d.class?.split(/\s+/).includes(cls));
}

function hasClasslessRange(decos: DecoInfo[], from: number, to: number): boolean {
  return decos.some(d => d.from === from && d.to === to && d.class === undefined);
}

function forceFocused(view: EditorView): void {
  Object.defineProperty(view, 'hasFocus', {
    configurable: true,
    get: () => true,
  });
  view.contentDOM.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
}

function pluginDecorationSet(view: EditorView): unknown {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const plugin: any = view.plugin(liveMarkdownTransform);
  if (!plugin) throw new Error('liveMarkdownTransform plugin not found');
  return plugin.decorations;
}

function firstWidget(view: EditorView): unknown {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const plugin: any = view.plugin(liveMarkdownTransform);
  if (!plugin) throw new Error('liveMarkdownTransform plugin not found');
  const cur = plugin.decorations.iter();
  while (cur.value) {
    const widget = cur.value.spec.widget;
    if (widget) return widget;
    cur.next();
  }
  return null;
}

function firstWidgetRange(view: EditorView): { from: number; to: number; widget: unknown } | null {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const plugin: any = view.plugin(liveMarkdownTransform);
  if (!plugin) throw new Error('liveMarkdownTransform plugin not found');
  const cur = plugin.decorations.iter();
  while (cur.value) {
    const widget = cur.value.spec.widget;
    if (widget) return { from: cur.from, to: cur.to, widget };
    cur.next();
  }
  return null;
}

function lastWidgetRange(view: EditorView): { from: number; to: number; widget: unknown } | null {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const plugin: any = view.plugin(liveMarkdownTransform);
  if (!plugin) throw new Error('liveMarkdownTransform plugin not found');
  let result: { from: number; to: number; widget: unknown } | null = null;
  const cur = plugin.decorations.iter();
  while (cur.value) {
    const widget = cur.value.spec.widget;
    if (widget) result = { from: cur.from, to: cur.to, widget };
    cur.next();
  }
  return result;
}

describe('liveMarkdownTransform decorations', () => {
  // ── Wikilinks ─────────────────────────────────────────────────────

  describe('wikilinks', () => {
    it('hides [[ and ]] and styles content as wikilink', () => {
      // positions: text·[[foo]]·more
      //            0123456789...
      const view = setup('text [[foo]] more');
      const all = collectDecos(view);

      // [[ and ]] are removed from the DOM via Decoration.replace, so no
      // class-bearing decoration should cover those ranges.
      const classDecosOverBrackets = all.filter(
        (d) => d.class && ((d.from === 5 && d.to === 7) || (d.from === 10 && d.to === 12))
      );
      expect(classDecosOverBrackets).toEqual([]);

      // styled content at 7-10
      const wikilinks = withClass(all, 'cm-md-wikilink');
      expect(wikilinks).toHaveLength(1);
      // The link is broken (no notes are loaded in this isolated test view),
      // so the class includes the cm-md-wikilink-broken modifier.
      expect(wikilinks[0]).toMatchObject({ from: 7, to: 10 });
      expect(wikilinks[0].class).toContain('cm-md-wikilink');
      expect(wikilinks[0].attributes).toEqual({ 'data-wikilink': 'foo' });
    });

    it('decorates multiple wikilinks on a single line', () => {
      // [[a]](0-5) and [[bc]](10-16)
      const view = setup('[[a]] and [[bc]]');
      const wikilinks = withClass(collectDecos(view), 'cm-md-wikilink');
      expect(wikilinks).toHaveLength(2);
      expect(wikilinks[0]).toMatchObject({ from: 2, to: 3 });
      expect(wikilinks[1]).toMatchObject({ from: 12, to: 14 });
    });

    it('decorates wikilinks on different lines', () => {
      const view = setup('line1 [[a]]\nline2 [[b]]');
      const wikilinks = withClass(collectDecos(view), 'cm-md-wikilink');
      expect(wikilinks).toHaveLength(2);
    });

    it('skips wikilinks inside inline code', () => {
      const view = setup('before `[[not]]` after');
      expect(withClass(collectDecos(view), 'cm-md-wikilink')).toHaveLength(0);
    });

    it('skips wikilinks inside fenced code blocks', () => {
      const view = setup('before\n\n```\n[[not a link]]\n```\n\nafter');
      expect(withClass(collectDecos(view), 'cm-md-wikilink')).toHaveLength(0);
    });

    it('refreshes cached wikilink resolution when the note index changes', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('[[Target]]');
      let wikilink = withClass(collectDecos(view), 'cm-md-wikilink')[0];
      expect(wikilink.class).not.toContain('cm-md-wikilink-broken');

      _replaceTestNotesForBench([]);
      view.dispatch({ effects: liveMarkdownRefresh.of(null) });
      wikilink = withClass(collectDecos(view), 'cm-md-wikilink')[0];
      expect(wikilink.class).toContain('cm-md-wikilink-broken');
    });
  });

  // ── Inline tags ───────────────────────────────────────────────────

  describe('inline tags', () => {
    it('applies cm-md-tag class to hashtags', () => {
      // #project at positions 6-14. Each tag emits two cm-md-tag
      // decorations: the `#` marker (6..7) and the text (7..14), to
      // mirror Obsidian's `cm-hashtag-begin` / `cm-hashtag-end` split.
      const view = setup('hello #project world');
      const tags = withClass(collectDecos(view), 'cm-md-tag');
      expect(tags).toHaveLength(2);
      expect(tags[0]).toMatchObject({ from: 6, to: 7 });
      expect(tags[1]).toMatchObject({ from: 7, to: 14 });
    });

    it('decorates header-block tags and still hides those lines', () => {
      // Header block tags get the same cm-md-tag styling as inline tags
      // — matches Obsidian's behavior. The header block lines get an
      // additional cm-header-tag-hidden line decoration to hide them.
      const view = setup('#tag1 #tag2\n\nhello #tag3 world');
      const all = collectDecos(view);

      // 3 tags × 2 decorations each (marker + text) = 6 cm-md-tag.
      const tags = withClass(all, 'cm-md-tag');
      expect(tags).toHaveLength(6);

      // header block lines get cm-header-tag-hidden line decorations
      const hiddenLines = withClass(all, 'cm-header-tag-hidden');
      expect(hiddenLines).toHaveLength(2);
      expect(hiddenLines[0]).toMatchObject({ from: 0, to: 0 });   // line 1
      expect(hiddenLines[1]).toMatchObject({ from: 12, to: 12 }); // line 2 (separator)
    });

    it('skips tags inside inline code', () => {
      const view = setup('before `#notag` after');
      expect(withClass(collectDecos(view), 'cm-md-tag')).toHaveLength(0);
    });

    it('skips tags inside fenced code blocks', () => {
      const view = setup('before #real\n\n```\n#notag\n```\n\nafter #also');
      const tags = withClass(collectDecos(view), 'cm-md-tag');
      expect(tags).toHaveLength(4);
      expect(tags.map((d) => [d.from, d.to])).toEqual([
        [7, 8],
        [8, 12],
        [36, 37],
        [37, 41],
      ]);
    });

    it('decorates multiple tags on one line', () => {
      // 2 tags × 2 decorations (marker + text) = 4 cm-md-tag.
      const view = setup('hello #a #bc world');
      expect(withClass(collectDecos(view), 'cm-md-tag')).toHaveLength(4);
    });
  });

  // ── Hot-path regression guards ────────────────────────────────────

  describe('hot-path regression guards', () => {
    it('wikilink processing does not add full-doc toString calls', () => {
      // Baseline: plain text with no wikilinks
      const plain = setup('just some plain text here today');
      const spy = vi.spyOn(Text.prototype, 'toString');
      plain.dispatch({ effects: liveMarkdownRefresh.of(null) });
      const baselineCalls = spy.mock.calls.length;
      spy.mockClear();

      // With wikilinks: should have the same toString count
      const wiki = setup('text [[foo]] and [[bar]] here');
      spy.mockClear();
      wiki.dispatch({ effects: liveMarkdownRefresh.of(null) });
      const wikiCalls = spy.mock.calls.length;

      // Line-by-line wikilink iteration must not add full-doc materializations.
      // If wikiCalls > baselineCalls, processWikilinks regressed to doc.toString().
      expect(wikiCalls).toBe(baselineCalls);
    });

    it('decoration rebuild has at most 2 full-doc toString calls', () => {
      const view = setup('text [[wiki]] #tag and more');
      const spy = vi.spyOn(Text.prototype, 'toString');
      view.dispatch({ effects: liveMarkdownRefresh.of(null) });

      // Current baseline: 2 calls per build (header-tag-block + inline-tag regex).
      // If optimizations reduce this, update the bound downward.
      expect(spy.mock.calls.length).toBeLessThanOrEqual(2);
    });

    it('decorations remain correct after selection-only updates', () => {
      // Guards: removing ensureSyntaxTree from selection-only paths
      // must not leave a stale tree that breaks decorations.
      const view = setup('text [[foo]] and #tag here');

      const check = () => {
        expect(withClass(collectDecos(view), 'cm-md-wikilink')).toHaveLength(1);
        // 1 tag × (marker + text) = 2 cm-md-tag decorations.
        expect(withClass(collectDecos(view), 'cm-md-tag')).toHaveLength(2);
      };

      check(); // initial
      view.dispatch({ selection: { anchor: 0 } });
      check(); // after cursor move
      view.dispatch({ selection: { anchor: 15 } });
      check(); // after second cursor move
    });

    it('reuses decorations for collapsed same-line cursor moves outside reveal-sensitive ranges', () => {
      const view = setup(
        'plain cursor movement line\n' +
        Array.from({ length: 100 }, (_, i) => `line ${i} with **bold** [[wiki-${i}]] #tag${i}`).join('\n')
      );

      view.dispatch({ selection: { anchor: 3 } });
      const before = pluginDecorationSet(view);

      view.dispatch({ selection: { anchor: 4 } });
      expect(pluginDecorationSet(view)).toBe(before);
    });

    it('reuses decorations for collapsed cross-line cursor moves outside reveal-sensitive ranges', () => {
      const view = setup(
        'first plain cursor line\n' +
        'second plain cursor line\n' +
        Array.from({ length: 100 }, (_, i) => `line ${i} with **bold** [[wiki-${i}]] #tag${i}`).join('\n')
      );

      const first = view.state.doc.line(1);
      const second = view.state.doc.line(2);
      view.dispatch({ selection: { anchor: first.from + 3 } });
      const before = pluginDecorationSet(view);

      view.dispatch({ selection: { anchor: second.from + 3 } });
      expect(pluginDecorationSet(view)).toBe(before);
    });

    it('rebuilds when a same-line cursor move enters reveal-sensitive markdown', () => {
      const view = setup('text [[foo]] more');
      view.focus();
      view.contentDOM.dispatchEvent(new FocusEvent('focus', { bubbles: true }));

      view.dispatch({ selection: { anchor: 0 } });
      const before = pluginDecorationSet(view);

      view.dispatch({ selection: { anchor: 7 } });
      expect(pluginDecorationSet(view)).not.toBe(before);
    });

    it('rebuilds when a cross-line cursor move enters reveal-sensitive markdown', () => {
      const view = setup('plain cursor line\n# Heading');
      forceFocused(view);

      const first = view.state.doc.line(1);
      const heading = view.state.doc.line(2);
      view.dispatch({ selection: { anchor: first.from + 3 } });
      const before = pluginDecorationSet(view);

      view.dispatch({ selection: { anchor: heading.from + 2 } });
      expect(pluginDecorationSet(view)).not.toBe(before);
    });

    it('reveals blockquote markers when the cursor moves onto a quote line', () => {
      const view = setup('plain\n> quoted');
      forceFocused(view);

      const quote = view.state.doc.line(2);
      view.dispatch({ selection: { anchor: quote.from + 2 } });

      const all = collectDecos(view);
      expect(withClassToken(all, 'cm-md-quote-marker-hidden')).toHaveLength(0);
      expect(withClassToken(all, 'cm-md-quote-marker')).toHaveLength(1);
    });

    it('re-hides a header tag block when the cursor leaves the reveal boundary', () => {
      const view = setup('#tag\n\nbody');
      forceFocused(view);

      const body = view.state.doc.line(3);
      view.dispatch({ selection: { anchor: body.from } });
      expect(withClassToken(collectDecos(view), 'cm-header-tag-hidden')).toHaveLength(0);

      view.dispatch({ selection: { anchor: body.from + 1 } });
      expect(withClassToken(collectDecos(view), 'cm-header-tag-hidden')).toHaveLength(2);
    });

    it('maps existing decorations through neutral plain-text edits', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('plain line\n[[Folder/Target]]');
      const beforeWidget = firstWidget(view);
      expect(beforeWidget).not.toBeNull();

      view.dispatch({ changes: { from: 5, insert: 'x' } });

      expect(firstWidget(view)).toBe(beforeWidget);
      expect(firstWidgetRange(view)).toMatchObject({ from: 14, to: 27 });
    });

    it('maps plain edits on decorated lines when the edit stays outside source ranges', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 3, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain insertions exactly after a wikilink source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 'prefix [[Folder/Target]]'.length, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from);
      expect(after?.to).toBe(before!.to);
    });

    it('maps plain insertions exactly after a markdown link source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('[label](https://example.com) [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '[label](https://example.com)'.length, insert: 'x' } });

      const after = lastWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain insertions exactly after an emphasis source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('**bold** [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '**bold**'.length, insert: 'x' } });

      const after = lastWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain edits inside blockquote body text after the marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('> prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '> prefix'.length, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('keeps wikilink positions correct after edits inside heading body text', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('## prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '## prefix'.length, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain edits inside list item body text after the marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('- prefix [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '- prefix'.length, insert: 'x' } });

      const after = lastWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain insertions exactly after a blockquote marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('> prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '> '.length, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('keeps wikilink positions correct after insertions after a heading marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('## prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '## '.length, insert: 'x' } });

      const after = firstWidgetRange(view);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('maps plain insertions exactly after a list marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('- prefix [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: '- '.length, insert: 'x' } });

      const after = lastWidgetRange(view);
      expect(after?.widget).toBe(before!.widget);
      expect(after?.from).toBe(before!.from + 1);
      expect(after?.to).toBe(before!.to + 1);
    });

    it('rebuilds when a plain edit touches a decorated source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: before!.from, insert: 'x' } });

      expect(firstWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain edit touches a markdown link source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('[label](https://example.com) [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 1, insert: 'x' } });

      expect(lastWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain edit touches an emphasis source range', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('**bold** [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 2, insert: 'x' } });

      expect(lastWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain edit touches a blockquote marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('> prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 0, insert: 'x' } });

      expect(firstWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain edit touches a heading marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('## prefix [[Folder/Target]] suffix');
      const before = firstWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 0, insert: 'x' } });

      expect(firstWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain edit touches a list marker', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('- prefix [[Folder/Target]] suffix');
      const before = lastWidgetRange(view);
      expect(before).not.toBeNull();

      view.dispatch({ changes: { from: 0, insert: 'x' } });

      expect(lastWidgetRange(view)?.widget).not.toBe(before!.widget);
    });

    it('rebuilds when a plain-text edit creates markdown syntax', () => {
      _replaceTestNotesForBench([note('Folder/Target')]);
      const view = setup('plain line\n[[Folder/Target]]');
      const beforeWidget = firstWidget(view);
      expect(beforeWidget).not.toBeNull();

      view.dispatch({ changes: { from: 5, insert: ' #' } });

      expect(firstWidget(view)).not.toBe(beforeWidget);
    });

    it('rebuilds when typing past a revealed wikilink hides its markers again', () => {
      const view = setup('text [[foo]] more');
      forceFocused(view);

      view.dispatch({ selection: { anchor: 12 } });
      expect(hasClasslessRange(collectDecos(view), 5, 7)).toBe(false);

      view.dispatch({
        changes: { from: 12, insert: 'x' },
        selection: { anchor: 13 },
      });
      const all = collectDecos(view);
      expect(hasClasslessRange(all, 5, 7)).toBe(true);
      expect(hasClasslessRange(all, 10, 12)).toBe(true);
    });

    it('rebuilds when a space creates an indented code block', () => {
      const view = setup('   indented text\nplain');
      expect(withClassToken(collectDecos(view), 'cm-md-code-block')).toHaveLength(0);

      view.dispatch({ changes: { from: 0, insert: ' ' } });

      expect(withClassToken(collectDecos(view), 'cm-md-code-block')).toHaveLength(1);
    });

    it('rebuilds when deleting whitespace invalidates a tag boundary', () => {
      const view = setup('word #tag');
      expect(withClassToken(collectDecos(view), 'cm-md-tag')).toHaveLength(2);

      view.dispatch({ changes: { from: 4, to: 5 } });

      expect(withClassToken(collectDecos(view), 'cm-md-tag')).toHaveLength(0);
    });

    it('rebuilds heading text marks so typed characters keep heading styling', () => {
      const view = setup('# Heading');
      const end = view.state.doc.length;

      view.dispatch({ changes: { from: end, insert: '!' } });

      const all = collectDecos(view);
      expect(withClassToken(all, 'cm-md-h1')).toContainEqual(
        expect.objectContaining({ from: 2, to: end + 1 })
      );
    });

    it('skips tag and wikilink false positives in code using cached code ranges', () => {
      _replaceTestNotesForBench([note('Real')]);
      const view = setup(
        'outside #real [[Real]] `#skip-inline [[Skip]]`\n\n```\n#skip-block [[Skip]]\n```'
      );

      const check = () => {
        const tags = withClass(collectDecos(view), 'cm-md-tag');
        expect(tags).toHaveLength(2);
        expect(tags.map((d) => [d.from, d.to])).toEqual([
          [8, 9],
          [9, 13],
        ]);

        const wikilinks = withClass(collectDecos(view), 'cm-md-wikilink');
        expect(wikilinks).toHaveLength(1);
        expect(wikilinks[0]).toMatchObject({ from: 16, to: 20 });
      };

      check();
      view.dispatch({ selection: { anchor: 1 } });
      check();
    });
  });
});
