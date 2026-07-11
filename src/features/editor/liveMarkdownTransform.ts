import {
  ViewPlugin,
  PluginValue,
  EditorView,
  Decoration,
  DecorationSet,
  WidgetType,
  ViewUpdate,
} from '@codemirror/view';
import { StateEffect, type Text } from '@codemirror/state';
import { syntaxTree, ensureSyntaxTree } from '@codemirror/language';
import { scanTags } from '$lib/rules';
import { shortestUniqueSuffix, resolveWikilink, WIKILINK_RE } from './wikilinks';
import { getAllNotes } from '$features/notes/notes.svelte';
import { ImageWidget, imageCacheUpdated } from './live-preview/images';
import {
  CodeLanguageLabelWidget,
  ExternalLinkWidget,
  HorizontalRuleWidget,
  TaskCheckboxWidget,
  WikilinkDisplayWidget,
  formatCodeLanguage,
} from './live-preview/widgets';
import {
  isBlockRevealSensitive,
  selectionTouchesRange,
  selectionWithinMarkerRange,
  shouldRevealInlineMarkers,
  shouldRevealMarkdownSyntax,
  shouldSkipBlockDecorations,
} from './live-preview/selectionReveal';

export {
  clearLocalImageUrlCache,
  imageCacheUpdated,
  preloadImages,
  registerLocalImageUrl,
  resolveImageSrc,
  setLocalImageBaseUrl,
} from './live-preview/images';
export {
  clearSelectionRevealFreeze,
  freezeSelectionReveal,
  getCursorLinesForReveal,
  isBlockRevealSensitive,
  isInlineRevealSensitive,
  isMarkdownSelectionRevealSuppressed,
  selectionIntersectsRange,
  selectionTouchesRange,
  selectionWithinMarkerRange,
  setSuppressSelectionReveal,
  shouldHideHeaderTagBlock,
  shouldRevealInlineMarkers,
  shouldRevealMarkdownSyntax,
  shouldSkipBlockDecorations,
  shouldSkipInlineDecorations,
  type SelectionRangeLike,
} from './live-preview/selectionReveal';

export const liveMarkdownRefresh = StateEffect.define<null>();

const TAG_LINE_RE = /^\s*#[a-zA-Z][a-zA-Z0-9_-]{0,49}(\s+#[a-zA-Z][a-zA-Z0-9_-]{0,49})*\s*$/;

class BulletWidget extends WidgetType {
  constructor(private indent: number = 0) {
    super();
  }

  toDOM(): HTMLElement {
    const span = document.createElement('span');
    span.className = 'cm-md-bullet';
    const glyphs = ['•', '◦', '▪'];
    span.textContent = glyphs[this.indent % 3];
    span.style.cssText = `padding-right: 4px; color: #666;`;
    return span;
  }

  get estimatedHeight(): number {
    return 0;
  }

  eq(other: any): boolean {
    return other instanceof BulletWidget && other.indent === this.indent;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class NumberWidget extends WidgetType {
  constructor(
    private num: number,
    private indent: number = 0,
  ) {
    super();
  }

  toDOM(): HTMLElement {
    const span = document.createElement('span');
    span.className = 'cm-md-number';
    span.textContent = `${this.num}.`;
    span.style.cssText = `padding-right: 8px; color: #666; font-weight: 500;`;
    return span;
  }

  get estimatedHeight(): number {
    return 0;
  }

  eq(other: any): boolean {
    return other instanceof NumberWidget && other.num === this.num && other.indent === this.indent;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

const INDENT_STEP = 24; // extra indent per nesting level

function listLineStyle(indentLevel: number): string {
  return `text-indent: ${indentLevel * INDENT_STEP}px;`;
}

class MarkdownParser {
  static isHeading(nodeName: string): boolean {
    return /^ATXHeading[1-6]$/.test(nodeName);
  }

  static getHeadingLevel(nodeName: string): number {
    const match = nodeName.match(/ATXHeading(\d)/);
    return match ? parseInt(match[1]) : 0;
  }

  static isEmphasis(nodeName: string): boolean {
    return nodeName === 'Emphasis' || nodeName === 'StrongEmphasis';
  }

  static isCode(nodeName: string): boolean {
    return nodeName === 'InlineCode' || nodeName === 'CodeBlock' || nodeName === 'FencedCode';
  }

  static isLink(nodeName: string): boolean {
    return nodeName === 'Link';
  }

  static isImage(nodeName: string): boolean {
    return nodeName === 'Image';
  }

  static isListItem(nodeName: string): boolean {
    return nodeName === 'ListItem';
  }

  static isBlockQuote(nodeName: string): boolean {
    return nodeName === 'Blockquote';
  }

  static isStrikethrough(nodeName: string): boolean {
    return nodeName === 'Strikethrough';
  }

  static isTask(nodeName: string): boolean {
    return nodeName === 'Task';
  }

  static isHorizontalRule(nodeName: string): boolean {
    return nodeName === 'HorizontalRule';
  }
}

class LiveMarkdownPlugin implements PluginValue {
  decorations: DecorationSet = Decoration.none;
  lastTreeLength: number = 0;
  lastCursorLine: number = -1;
  lastCursorPos: number = -1;
  compositionSuspended = false;
  pendingRefresh: ReturnType<typeof setTimeout> | null = null;
  destroyed = false;
  private cachedHeaderDoc: Text | null = null;
  private cachedHeaderEndOffset: number = 0;

  constructor(view: EditorView) {
    ensureSyntaxTree(view.state, view.state.doc.length, 200);
    this.lastTreeLength = syntaxTree(view.state).length;
    this.decorations = this.buildDecorations(view);
    this.lastCursorPos = view.state.selection.main.head;
    this.lastCursorLine = view.state.doc.lineAt(this.lastCursorPos).number;
    this.scheduleParseRefresh(view);
  }

  update(update: ViewUpdate): void {
    if (update.view.composing || update.view.compositionStarted) {
      this.compositionSuspended = true;
      if (update.docChanged) {
        this.decorations = this.decorations.map(update.changes);
        const doc = update.state.doc;
        this.decorations = this.decorations.update({
          filter: (from, to, value) => !value.point || from === to || to <= doc.lineAt(from).to,
        });
      }
      return;
    }

    if (this.compositionSuspended) {
      this.compositionSuspended = false;
      this.decorations = this.buildDecorations(update.view);
      this.lastTreeLength = syntaxTree(update.state).length;
      this.lastCursorPos = update.state.selection.main.head;
      this.lastCursorLine = update.state.doc.lineAt(this.lastCursorPos).number;
      return;
    }

    const tree = syntaxTree(update.state);
    const treeGrew = tree.length > this.lastTreeLength;
    const imageCacheChanged = update.transactions.some((tr) =>
      tr.effects.some((e) => e.is(imageCacheUpdated)),
    );
    const refreshRequested = update.transactions.some((tr) =>
      tr.effects.some((e) => e.is(liveMarkdownRefresh)),
    );

    if (treeGrew) {
      this.lastTreeLength = tree.length;
    }

    let cursorLineChanged = false;
    let selectionMovedWithinLine = false;
    if (update.selectionSet) {
      const curPos = update.state.selection.main.head;
      const curLine = update.state.doc.lineAt(curPos).number;
      if (curLine !== this.lastCursorLine) {
        this.lastCursorLine = curLine;
        cursorLineChanged = true;
      } else if (!update.docChanged && curPos !== this.lastCursorPos) {
        selectionMovedWithinLine = true;
      }
      this.lastCursorPos = curPos;
    }

    const shouldRebuild =
      update.docChanged ||
      cursorLineChanged ||
      selectionMovedWithinLine ||
      update.focusChanged ||
      treeGrew ||
      imageCacheChanged ||
      refreshRequested;

    if (shouldRebuild) {
      this.decorations = this.buildDecorations(update.view);
      this.scheduleParseRefresh(update.view);
    }
  }

  destroy(): void {
    this.destroyed = true;
    if (this.pendingRefresh !== null) {
      clearTimeout(this.pendingRefresh);
      this.pendingRefresh = null;
    }
  }

  private quoteLinesProcessed: Set<number> = new Set();
  private wikilinkRanges: Array<{ from: number; to: number }> = [];

  private buildDecorations(view: EditorView): DecorationSet {
    if (view.composing || view.compositionStarted) {
      return Decoration.none;
    }

    const decorations: Array<{ from: number; to: number; value: any }> = [];
    const selectionRanges = view.state.selection.ranges;
    this.quoteLinesProcessed = new Set();
    this.wikilinkRanges = this.collectWikilinkRanges(view.state.doc);

    const headerEndOffset = this.getHeaderEndOffset(view.state.doc);

    const tree = syntaxTree(view.state);

    tree.iterate({
      enter: (node) => {
        const nodeName = node.name;
        const from = node.from;
        const to = node.to;

        if (headerEndOffset > 0 && from < headerEndOffset) return;

        if (nodeName !== 'Document' && this.isInsideWikilink(from, to)) return;

        const blockSyntaxRevealed =
          this.isBlockElement(nodeName) &&
          shouldSkipBlockDecorations(nodeName, from, to, view.hasFocus, selectionRanges);

        if (blockSyntaxRevealed && !MarkdownParser.isHeading(nodeName)) {
          if (nodeName === 'ListItem') {
            this.processListItemIndentOnly(from, view, decorations);
          }
          return;
        }

        if (this.isInlineElement(nodeName) && this.isCursorInside(view, from, to)) {
          return;
        }

        this.processElement(nodeName, from, to, view, decorations);
      },
    });

    this.processWikilinks(view, decorations);

    this.processInlineTags(view, decorations, headerEndOffset);

    const replaceRanges: Array<{ from: number; to: number }> = [];
    for (const d of decorations) {
      if (d.value.replace === true && d.value.widget === undefined && d.from < d.to) {
        if (!d.value.wrapInsideMark) replaceRanges.push({ from: d.from, to: d.to });
      } else if (d.value.widget !== undefined && d.from < d.to) {
        const w = d.value.widget;
        const wname = w?.constructor?.name ?? '';
        const wrapInsideMark =
          wname === 'BulletWidget' ||
          wname === 'NumberWidget' ||
          wname === 'TaskCheckboxWidget' ||
          wname === 'HorizontalRuleWidget' ||
          wname === 'ImageWidget' ||
          wname === 'CodeLanguageLabelWidget' ||
          wname === 'ExternalLinkWidget';
        if (!wrapInsideMark) {
          replaceRanges.push({ from: d.from, to: d.to });
        }
      }
    }
    replaceRanges.sort((a, b) => a.from - b.from);
    const clipMark = (d: {
      from: number;
      to: number;
      value: any;
    }): Array<{ from: number; to: number; value: any }> => {
      let pieces: Array<{ from: number; to: number }> = [{ from: d.from, to: d.to }];
      for (const r of replaceRanges) {
        if (r.to <= d.from || r.from >= d.to) continue;
        const next: Array<{ from: number; to: number }> = [];
        for (const p of pieces) {
          if (r.to <= p.from || r.from >= p.to) {
            next.push(p);
            continue;
          }
          if (r.from > p.from) next.push({ from: p.from, to: r.from });
          if (r.to < p.to) next.push({ from: r.to, to: p.to });
        }
        pieces = next;
      }
      return pieces.map((p) => ({ from: p.from, to: p.to, value: d.value }));
    };

    const ranges: any[] = [];
    for (const d of decorations) {
      try {
        if (d.value.startSide !== undefined || d.value.endSide !== undefined) {
          ranges.push(Decoration.line(d.value).range(d.from));
        } else if (d.value.replace === true && d.value.widget === undefined) {
          if (d.from !== d.to) {
            ranges.push(Decoration.replace({}).range(d.from, d.to));
          }
        } else if (d.value.class !== undefined && d.value.widget === undefined) {
          if (d.from !== d.to) {
            for (const piece of clipMark(d)) {
              if (piece.from < piece.to) {
                ranges.push(Decoration.mark(piece.value).range(piece.from, piece.to));
              }
            }
          }
        } else if (d.value.widget !== undefined && d.from === d.to) {
          const widgetSpec: any = { widget: d.value.widget };
          if (d.value.side !== undefined) widgetSpec.side = d.value.side;
          ranges.push(Decoration.widget(widgetSpec).range(d.from));
        } else if (d.value.widget !== undefined && d.from !== d.to) {
          ranges.push(Decoration.replace({ widget: d.value.widget }).range(d.from, d.to));
        }
      } catch (e) {
        console.warn('Invalid decoration:', d, e);
      }
    }

    if (headerEndOffset > 0) {
      const doc = view.state.doc;
      if (!shouldRevealMarkdownSyntax(view.hasFocus, selectionRanges, 0, headerEndOffset)) {
        const blockLastLine = doc.lineAt(
          Math.max(0, Math.min(headerEndOffset - 1, doc.length)),
        ).number;
        for (let l = 1; l <= blockLastLine; l++) {
          const line = doc.line(l);
          ranges.push(Decoration.line({ class: 'cm-header-tag-hidden' }).range(line.from));
        }
      }
    }

    return Decoration.set(ranges, true);
  }

  private scheduleParseRefresh(view: EditorView): void {
    if (this.pendingRefresh !== null) {
      clearTimeout(this.pendingRefresh);
      this.pendingRefresh = null;
    }

    if (view.composing || view.compositionStarted) return;
    const docLength = view.state.doc.length;
    if (docLength === 0) return;

    const tree = syntaxTree(view.state);
    if (tree.length >= docLength) return;

    this.pendingRefresh = setTimeout(() => {
      this.pendingRefresh = null;
      if (this.destroyed) return;
      ensureSyntaxTree(view.state, view.state.doc.length, 200);
      view.dispatch({ effects: liveMarkdownRefresh.of(null) });
    }, 16);
  }

  private isBlockElement(nodeName: string): boolean {
    return isBlockRevealSensitive(nodeName);
  }

  private isInlineElement(nodeName: string): boolean {
    return /^(Image|Task)/.test(nodeName);
  }

  private isCursorInside(view: EditorView, from: number, to: number): boolean {
    return selectionTouchesRange(view.hasFocus, view.state.selection.ranges, from, to);
  }

  private processElement(
    nodeName: string,
    from: number,
    to: number,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const doc = view.state.doc;
    const text = doc.sliceString(from, to);

    if (MarkdownParser.isHeading(nodeName)) {
      this.processHeading(nodeName, from, to, text, view, decorations);
    } else if (MarkdownParser.isEmphasis(nodeName)) {
      this.processEmphasis(nodeName, from, to, text, view, decorations);
    } else if (MarkdownParser.isCode(nodeName)) {
      this.processCode(nodeName, from, to, text, view, decorations);
    } else if (MarkdownParser.isStrikethrough(nodeName)) {
      this.processStrikethrough(from, to, view, decorations);
    } else if (MarkdownParser.isLink(nodeName)) {
      this.processLink(from, to, text, view, decorations);
    } else if (MarkdownParser.isImage(nodeName)) {
      this.processImage(from, to, text, decorations);
    } else if (MarkdownParser.isBlockQuote(nodeName)) {
      this.processBlockQuote(from, to, view, decorations);
    } else if (MarkdownParser.isListItem(nodeName)) {
      this.processListItem(from, to, text, view, decorations);
    } else if (MarkdownParser.isHorizontalRule(nodeName)) {
      this.processHorizontalRule(from, to, decorations);
    }
  }

  private processHeading(
    nodeName: string,
    from: number,
    to: number,
    text: string,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const level = MarkdownParser.getHeadingLevel(nodeName);
    const markerMatch = text.match(/^#+/);

    if (markerMatch) {
      const markerLength = markerMatch[0].length;
      const hasSpace = text[markerLength] === ' ';
      const markerEnd = from + markerLength + (hasSpace ? 1 : 0);
      const revealMarkers = shouldRevealMarkdownSyntax(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        to,
      );

      if (!revealMarkers) {
        decorations.push({
          from,
          to: markerEnd,
          value: { replace: true },
        });
      } else {
        decorations.push({
          from,
          to: markerEnd,
          value: { class: `cm-md-inline-marker cm-md-h${level}-marker` },
        });
        decorations.push({
          from,
          to: markerEnd,
          value: { class: `cm-md-h${level}` },
        });
      }

      decorations.push({
        from: markerEnd,
        to: to,
        value: {
          class: `cm-md-h${level}`,
          attributes: { 'data-heading-level': level.toString() },
        },
      });

      const doc = view.state.doc;
      const line = doc.lineAt(from);
      decorations.push({
        from: line.from,
        to: line.from,
        value: {
          class: `cm-md-h${level}-line`,
          startSide: 0,
          endSide: 0,
        },
      });
    }
  }

  private processEmphasis(
    nodeName: string,
    from: number,
    to: number,
    text: string,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const isStrong = nodeName === 'StrongEmphasis';
    const cssClass = isStrong ? 'cm-md-strong' : 'cm-md-emphasis';
    const markerLength = isStrong ? 2 : 1;
    const revealMarkers = shouldRevealInlineMarkers(view, from, to);

    if (text.length >= markerLength * 2) {
      if (!revealMarkers) {
        decorations.push({
          from,
          to: from + markerLength,
          value: { replace: true },
        });

        decorations.push({
          from: to - markerLength,
          to,
          value: { replace: true },
        });
      } else {
        const markerClass = isStrong
          ? 'cm-md-inline-marker cm-md-strong-marker'
          : 'cm-md-inline-marker cm-md-emphasis-marker';
        decorations.push({
          from,
          to: from + markerLength,
          value: { class: markerClass },
        });
        decorations.push({
          from: to - markerLength,
          to,
          value: { class: markerClass },
        });
        decorations.push({
          from,
          to: from + markerLength,
          value: { class: cssClass },
        });
        decorations.push({
          from: to - markerLength,
          to,
          value: { class: cssClass },
        });
      }

      decorations.push({
        from: from + markerLength,
        to: to - markerLength,
        value: { class: cssClass },
      });
    }
  }

  private processCode(
    nodeName: string,
    from: number,
    to: number,
    text: string,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    if (nodeName === 'InlineCode') {
      const backticks = text.match(/^`+/)?.[0].length ?? 1;
      const revealMarkers = shouldRevealInlineMarkers(view, from, to);

      if (!revealMarkers) {
        decorations.push({
          from,
          to: from + backticks,
          value: { replace: true },
        });

        decorations.push({
          from: to - backticks,
          to,
          value: { replace: true },
        });
      } else {
        decorations.push({
          from,
          to: from + backticks,
          value: { class: 'cm-md-inline-marker cm-md-code-marker' },
        });
        decorations.push({
          from: to - backticks,
          to,
          value: { class: 'cm-md-inline-marker cm-md-code-marker' },
        });
      }

      decorations.push({
        from: from + backticks,
        to: to - backticks,
        value: { class: 'cm-md-code' },
      });
    } else {
      const doc = view.state.doc;
      const startLine = doc.lineAt(from);
      const endLine = doc.lineAt(to);
      const hasClosingFence =
        endLine.number !== startLine.number && /^\s*(`{3,}|~{3,})\s*$/.test(endLine.text);
      const contentStartLine = nodeName === 'FencedCode' ? startLine.number + 1 : startLine.number;
      const contentEndLine =
        nodeName === 'FencedCode' && hasClosingFence ? endLine.number - 1 : endLine.number;
      const contentLineCount = Math.max(0, contentEndLine - contentStartLine + 1);
      const cursorInBlock = selectionTouchesRange(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        to,
      );

      for (let lineNum = startLine.number; lineNum <= endLine.number; lineNum++) {
        const line = doc.line(lineNum);
        const openingMatch =
          lineNum === startLine.number &&
          line.text.match(/^\s*(`{3,}|~{3,})\s*([A-Za-z0-9_+-]*)\s*$/);
        const isOpening = !!openingMatch;
        const isClosing = lineNum === endLine.number && hasClosingFence;

        if ((isOpening || isClosing) && !cursorInBlock && line.from < line.to) {
          if (isOpening && openingMatch && openingMatch[2]) {
            decorations.push({
              from: line.from,
              to: line.to,
              value: { widget: new CodeLanguageLabelWidget(formatCodeLanguage(openingMatch[2])) },
            });
          } else {
            decorations.push({
              from: line.from,
              to: line.to,
              value: { replace: true },
            });
          }
        }

        let posClass = 'cm-md-code-block';
        if ((isOpening || isClosing) && !cursorInBlock) {
          posClass += ' cm-md-code-block-fence';
          if (isOpening) posClass += ' cm-md-code-block-opening-fence';
          if (isClosing) posClass += ' cm-md-code-block-closing-fence';
        } else if (contentLineCount <= 1) {
          posClass += ' cm-md-code-block-single';
        } else if (lineNum === contentStartLine) {
          posClass += ' cm-md-code-block-first';
        } else if (lineNum === contentEndLine) {
          posClass += ' cm-md-code-block-last';
        } else {
          posClass += ' cm-md-code-block-middle';
        }

        decorations.push({
          from: line.from,
          to: line.from,
          value: { class: posClass, startSide: 0, endSide: 0 },
        });
      }
    }
  }

  private processStrikethrough(
    from: number,
    to: number,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const revealMarkers = shouldRevealInlineMarkers(view, from, to);

    if (!revealMarkers) {
      decorations.push({
        from,
        to: from + 2,
        value: { replace: true },
      });

      decorations.push({
        from: to - 2,
        to,
        value: { replace: true },
      });
    } else {
      decorations.push({
        from,
        to: from + 2,
        value: { class: 'cm-md-inline-marker cm-md-strikethrough-marker' },
      });
      decorations.push({
        from: to - 2,
        to,
        value: { class: 'cm-md-inline-marker cm-md-strikethrough-marker' },
      });
      decorations.push({
        from,
        to: from + 2,
        value: { class: 'cm-md-strikethrough' },
      });
      decorations.push({
        from: to - 2,
        to,
        value: { class: 'cm-md-strikethrough' },
      });
    }

    decorations.push({
      from: from + 2,
      to: to - 2,
      value: { class: 'cm-md-strikethrough' },
    });
  }

  private processLink(
    from: number,
    to: number,
    text: string,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const closeBracket = text.indexOf('](');
    if (text[0] !== '[' || closeBracket === -1) return;

    const textStart = from + 1;
    const textEnd = from + closeBracket;
    const urlStart = textEnd + 2; // after ](
    const urlEnd = to - 1; // before )
    const reveal = shouldRevealInlineMarkers(view, from, to);

    if (!reveal) {
      decorations.push({
        from,
        to: from + 1,
        value: { replace: true },
      });
      decorations.push({
        from: textEnd,
        to,
        value: { replace: true },
      });
      decorations.push({
        from: textStart,
        to: textEnd,
        value: { class: 'cm-md-link' },
      });
    } else {
      decorations.push({
        from,
        to: from + 1,
        value: { class: 'cm-md-inline-marker cm-md-link-marker cm-md-link' },
      });
      decorations.push({
        from: textStart,
        to: textEnd,
        value: { class: 'cm-md-link' },
      });
      decorations.push({
        from: textEnd,
        to: textEnd + 1,
        value: { class: 'cm-md-inline-marker cm-md-link-marker cm-md-link' },
      });
      decorations.push({
        from: textEnd + 1,
        to: urlStart,
        value: { class: 'cm-md-link-url' },
      });
      if (urlStart < urlEnd) {
        decorations.push({
          from: urlStart,
          to: urlEnd,
          value: { class: 'cm-md-link-url' },
        });
      }
      decorations.push({
        from: urlEnd,
        to,
        value: { class: 'cm-md-link-url' },
      });
    }

    const url = view.state.doc.sliceString(urlStart, urlEnd);
    if (/^[a-z][a-z0-9+.-]*:/i.test(url)) {
      const enclosingClasses: string[] = [];
      const tree = syntaxTree(view.state);
      const cursor = tree.cursorAt(to);
      do {
        if (cursor.name === 'StrongEmphasis' && cursor.from < to && cursor.to > to)
          enclosingClasses.push('cm-md-strong');
        else if (cursor.name === 'Emphasis' && cursor.from < to && cursor.to > to)
          enclosingClasses.push('cm-md-emphasis');
        else if (cursor.name === 'Strikethrough' && cursor.from < to && cursor.to > to)
          enclosingClasses.push('cm-md-strikethrough');
      } while (cursor.parent());

      decorations.push({
        from: to,
        to: to,
        value: {
          widget: new ExternalLinkWidget(enclosingClasses.join(' ')),
          side: 1,
        },
      });
    }
  }

  private processImage(
    from: number,
    to: number,
    text: string,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    if (!text.startsWith('![')) return;
    const altEnd = text.indexOf('](');
    if (altEnd === -1) return;

    const alt = text.slice(2, altEnd);
    let url = text.slice(altEnd + 2, text.length - 1);
    const titleMatch = url.match(/\s+"[^"]*"$/);
    if (titleMatch) url = url.slice(0, -titleMatch[0].length);

    decorations.push({
      from,
      to,
      value: { widget: new ImageWidget(alt, url, to) },
    });
  }

  private processBlockQuote(
    from: number,
    to: number,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const doc = view.state.doc;
    const startLine = doc.lineAt(from).number;
    const endLine = doc.lineAt(to).number;
    const selectionRanges = view.state.selection.ranges;

    const quoteLines: { lineNum: number; nestLevel: number }[] = [];

    for (let i = startLine; i <= endLine; i++) {
      if (this.quoteLinesProcessed.has(i)) continue;
      const line = doc.line(i);
      const lineText = line.text;

      const segments: { from: number; to: number; level: number }[] = [];
      let nestLevel = 0;
      let pos = 0;
      while (pos < lineText.length && lineText[pos] === '>') {
        nestLevel++;
        const start = pos;
        pos++;
        if (lineText[pos] === ' ') pos++;
        segments.push({ from: line.from + start, to: line.from + pos, level: nestLevel });
      }

      if (nestLevel > 0) {
        const revealMarker = shouldRevealMarkdownSyntax(
          view.hasFocus,
          selectionRanges,
          line.from,
          line.to,
        );
        for (const seg of segments) {
          if (seg.from === seg.to) continue;
          decorations.push({
            from: seg.from,
            to: seg.to,
            value: {
              class: revealMarker
                ? `cm-md-quote-marker cm-md-quote-marker-${seg.level}`
                : `cm-md-quote-marker-hidden cm-md-quote-marker-${seg.level}`,
            },
          });
        }
        if (line.from + pos < line.to) {
          decorations.push({
            from: line.from + pos,
            to: line.to,
            value: { class: `cm-md-quote-text cm-md-quote-text-${nestLevel}` },
          });
        }

        quoteLines.push({ lineNum: i, nestLevel });
        this.quoteLinesProcessed.add(i);
      }
    }

    for (let i = 0; i < quoteLines.length; i++) {
      const { lineNum, nestLevel } = quoteLines[i];
      const line = doc.line(lineNum);

      let posClass = `cm-md-quote cm-md-quote-level-${nestLevel}`;
      if (quoteLines.length === 1) {
        posClass += ' cm-md-quote-single';
      } else if (i === 0) {
        posClass += ' cm-md-quote-first';
      } else if (i === quoteLines.length - 1) {
        posClass += ' cm-md-quote-last';
      } else {
        posClass += ' cm-md-quote-middle';
      }

      decorations.push({
        from: line.from,
        to: line.from,
        value: { class: posClass, startSide: 0, endSide: 0 },
      });
    }
  }

  private processListItemIndentOnly(
    from: number,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const doc = view.state.doc;
    const line = doc.lineAt(from);
    const text = doc.sliceString(from, line.to);
    const realIndent = from - line.from;
    const indentLevel = Math.floor(realIndent / 2);

    let markerSourceLen = 0;
    const taskMatch = text.match(/^([-*+])\s+\[([ xX])\]\s*/);
    const orderedTaskMatch = text.match(/^(\d+)\.\s+\[([ xX])\]\s*/);
    const orderedMatch = text.match(/^(\d+)\.\s+/);
    const bulletMatch = text.match(/^([-*+])\s+/);
    if (taskMatch) {
      markerSourceLen = taskMatch[0].length;
    } else if (orderedTaskMatch) {
      markerSourceLen = orderedTaskMatch[0].length;
    } else if (orderedMatch) {
      markerSourceLen = orderedMatch[0].length;
    } else if (bulletMatch) {
      markerSourceLen = bulletMatch[0].length;
    }

    decorations.push({
      from: line.from,
      to: line.from,
      value: {
        class: 'cm-md-list-line',
        attributes: { style: listLineStyle(indentLevel) },
        startSide: 0,
        endSide: 0,
      },
    });

    if (markerSourceLen > 0) {
      decorations.push({
        from,
        to: from + markerSourceLen,
        value: { class: 'cm-md-bullet cm-md-list-marker' },
      });
    }
  }

  private processListItem(
    from: number,
    _to: number,
    text: string,
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const doc = view.state.doc;
    const line = doc.lineAt(from);
    const lineEnd = line.to;

    const realIndent = from - line.from;
    const indentLevel = Math.floor(realIndent / 2);

    const unorderedTaskMatch = text.match(/^([-*+])\s+\[([ xX])\]\s*/);
    if (unorderedTaskMatch) {
      const checked = unorderedTaskMatch[2];
      const fullMarkerLen = unorderedTaskMatch[0].length;
      const contentStart = from + fullMarkerLen;
      const revealed = selectionWithinMarkerRange(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        contentStart,
      );

      if (revealed) {
        decorations.push({
          from,
          to: contentStart,
          value: { class: 'cm-md-inline-marker' },
        });
      } else {
        decorations.push({
          from,
          to: contentStart,
          value: { replace: true, wrapInsideMark: true },
        });

        const checkbox = new TaskCheckboxWidget(checked === 'x' || checked === 'X');
        decorations.push({
          from,
          to: from,
          value: {
            widget: checkbox,
            side: -1,
          },
        });
      }

      if (contentStart < lineEnd) {
        decorations.push({
          from: contentStart,
          to: lineEnd,
          value: { class: 'cm-md-task' },
        });
      }

      decorations.push({
        from: line.from,
        to: line.from,
        value: {
          class: 'cm-md-list-line',
          attributes: { style: listLineStyle(indentLevel) },
          startSide: 0,
          endSide: 0,
        },
      });
      return;
    }

    const orderedTaskMatch = text.match(/^(\d+)\.\s+\[([ xX])\]\s*/);
    if (orderedTaskMatch) {
      const num = parseInt(orderedTaskMatch[1]);
      const checked = orderedTaskMatch[2];
      const fullMarkerLen = orderedTaskMatch[0].length;
      const contentStart = from + fullMarkerLen;
      const revealed = selectionWithinMarkerRange(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        contentStart,
      );

      if (revealed) {
        decorations.push({
          from,
          to: contentStart,
          value: { class: 'cm-md-inline-marker' },
        });
      } else {
        decorations.push({
          from,
          to: contentStart,
          value: { replace: true, wrapInsideMark: true },
        });

        decorations.push({
          from,
          to: from,
          value: {
            widget: new NumberWidget(num, indentLevel),
            side: -1,
          },
        });

        const checkbox = new TaskCheckboxWidget(checked === 'x' || checked === 'X');
        decorations.push({
          from,
          to: from,
          value: {
            widget: checkbox,
            side: -1,
          },
        });
      }

      if (contentStart < lineEnd) {
        decorations.push({
          from: contentStart,
          to: lineEnd,
          value: { class: 'cm-md-task' },
        });
      }

      decorations.push({
        from: line.from,
        to: line.from,
        value: {
          class: 'cm-md-list-line',
          attributes: { style: listLineStyle(indentLevel) },
          startSide: 0,
          endSide: 0,
        },
      });
      return;
    }

    const bulletMatch = text.match(/^([-*+])\s+/);
    if (bulletMatch) {
      const fullMarkerLen = bulletMatch[0].length;
      const contentStart = from + fullMarkerLen;
      const revealed = selectionWithinMarkerRange(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        contentStart,
      );

      if (revealed) {
        decorations.push({
          from,
          to: from + 1,
          value: { class: 'cm-md-inline-marker' },
        });
      } else {
        decorations.push({
          from,
          to: from + 1,
          value: {
            widget: new BulletWidget(indentLevel),
          },
        });
      }

      if (contentStart < lineEnd) {
        decorations.push({
          from: contentStart,
          to: lineEnd,
          value: { class: 'cm-md-ul-item' },
        });
      }

      decorations.push({
        from: line.from,
        to: line.from,
        value: {
          class: 'cm-md-list-line',
          attributes: { style: listLineStyle(indentLevel) },
          startSide: 0,
          endSide: 0,
        },
      });
      return;
    }

    const orderedMatch = text.match(/^(\d+)\.\s+/);
    if (orderedMatch) {
      const num = parseInt(orderedMatch[1]);
      const fullMarkerLen = orderedMatch[0].length;
      const contentStart = from + fullMarkerLen;
      const revealed = selectionWithinMarkerRange(
        view.hasFocus,
        view.state.selection.ranges,
        from,
        contentStart,
      );

      if (revealed) {
        decorations.push({
          from,
          to: contentStart,
          value: { class: 'cm-md-inline-marker' },
        });
      } else {
        decorations.push({
          from,
          to: contentStart,
          value: { widget: new NumberWidget(num, indentLevel) },
        });
      }

      if (contentStart < lineEnd) {
        decorations.push({
          from: contentStart,
          to: lineEnd,
          value: { class: 'cm-md-ol-item' },
        });
      }

      decorations.push({
        from: line.from,
        to: line.from,
        value: {
          class: 'cm-md-list-line',
          attributes: { style: listLineStyle(indentLevel) },
          startSide: 0,
          endSide: 0,
        },
      });
    }
  }

  private collectWikilinkRanges(doc: Text): Array<{ from: number; to: number }> {
    const ranges: Array<{ from: number; to: number }> = [];
    const regex = new RegExp(WIKILINK_RE.source, 'g');
    for (let i = 1; i <= doc.lines; i++) {
      const line = doc.line(i);
      regex.lastIndex = 0;
      let m;
      while ((m = regex.exec(line.text)) !== null) {
        ranges.push({ from: line.from + m.index, to: line.from + m.index + m[0].length });
      }
    }
    return ranges;
  }

  private isInsideWikilink(from: number, to: number): boolean {
    for (const r of this.wikilinkRanges) {
      if (r.from <= from && to <= r.to) return true;
    }
    return false;
  }

  private processWikilinks(
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    const doc = view.state.doc;
    const tree = syntaxTree(view.state);
    const regex = new RegExp(WIKILINK_RE.source, 'g');

    const allNoteIds = getAllNotes().map((n) => n.id);

    for (let i = 1; i <= doc.lines; i++) {
      const line = doc.line(i);
      let match;
      regex.lastIndex = 0;

      while ((match = regex.exec(line.text)) !== null) {
        const from = line.from + match.index;
        const to = from + match[0].length;
        const title = match[1];
        const reveal = selectionTouchesRange(view.hasFocus, view.state.selection.ranges, from, to);

        let inCode = false;
        tree.iterate({
          from,
          to: from + 1,
          enter: (node) => {
            if (MarkdownParser.isCode(node.name)) inCode = true;
          },
        });
        if (inCode) continue;

        const resolvedId = resolveWikilink(title, allNoteIds);
        const displayText =
          resolvedId !== null ? shortestUniqueSuffix(resolvedId, allNoteIds) : title;
        const isBroken = resolvedId === null;

        if (!reveal) {
          decorations.push({
            from,
            to: from + 2,
            value: { replace: true },
          });
          decorations.push({
            from: to - 2,
            to,
            value: { replace: true },
          });

          if (displayText !== title) {
            decorations.push({
              from: from + 2,
              to: to - 2,
              value: {
                widget: new WikilinkDisplayWidget(displayText, title, isBroken),
              },
            });
            continue;
          }
        }

        const wikilinkClass = isBroken
          ? 'cm-md-link cm-md-wikilink cm-md-wikilink-broken'
          : 'cm-md-link cm-md-wikilink';
        decorations.push({
          from: from + 2,
          to: to - 2,
          value: {
            class: wikilinkClass,
            attributes: { 'data-wikilink': title },
          },
        });
      }
    }
  }

  private getHeaderEndOffset(doc: Text): number {
    if (doc === this.cachedHeaderDoc) return this.cachedHeaderEndOffset;

    let endLineNum = 0;
    for (let i = 1; i <= doc.lines; i++) {
      if (TAG_LINE_RE.test(doc.line(i).text)) {
        endLineNum = i;
      } else {
        break;
      }
    }

    let offset = 0;
    if (endLineNum > 0) {
      offset = doc.line(endLineNum).to + 1;
      if (endLineNum < doc.lines) {
        const nextLine = doc.line(endLineNum + 1);
        if (nextLine.text.trim() === '') {
          offset = nextLine.to + 1;
        }
      }
      offset = Math.min(offset, doc.length);
    }

    this.cachedHeaderDoc = doc;
    this.cachedHeaderEndOffset = offset;
    return offset;
  }

  private processInlineTags(
    view: EditorView,
    decorations: Array<{ from: number; to: number; value: any }>,
    _headerEndOffset: number,
  ): void {
    const doc = view.state.doc;
    const tree = syntaxTree(view.state);

    const startLineNum = 1;

    for (let i = startLineNum; i <= doc.lines; i++) {
      const line = doc.line(i);
      if (!line.text.includes('#')) continue;

      for (const m of scanTags(line.text)) {
        const from = line.from + m.start;
        const to = line.from + m.end;

        let inCode = false;
        tree.iterate({
          from,
          to: from + 1,
          enter: (node) => {
            if (MarkdownParser.isCode(node.name)) inCode = true;
          },
        });
        if (inCode) continue;

        decorations.push({
          from,
          to: from + 1,
          value: { class: 'cm-md-tag cm-md-tag-marker' },
        });
        if (to > from + 1) {
          decorations.push({
            from: from + 1,
            to,
            value: { class: 'cm-md-tag cm-md-tag-text' },
          });
        }
      }
    }
  }

  private processHorizontalRule(
    from: number,
    to: number,
    decorations: Array<{ from: number; to: number; value: any }>,
  ): void {
    decorations.push({
      from,
      to,
      value: { widget: new HorizontalRuleWidget() },
    });
  }
}

export const liveMarkdownTransform = ViewPlugin.fromClass(LiveMarkdownPlugin, {
  decorations: (v) => v.decorations,
});
