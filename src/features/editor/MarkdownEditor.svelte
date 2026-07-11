<script lang="ts">
  import { EditorView, keymap, drawSelection } from '@codemirror/view';
  import type { ViewUpdate } from '@codemirror/view';
  import { EditorState, EditorSelection, Transaction } from '@codemirror/state';
  import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
  import { syntaxTree } from '@codemirror/language';
  import { onMount } from 'svelte';
  import { markdownEditorLanguageExtensions } from './codeMirrorMarkdown';
  import { listContinuationKeymap, orderedListRenumber } from './listContinuation';
  import { cursorMotionKeymap } from './cursorMotion';
  import { warmHeightMap } from './heightMapWarm';
  import { interactiveTableEditor } from './editorUX/tableEditor';
  import { selectionToolbar } from './editorUX/selectionToolbar';
  import { slashMenu } from './editorUX/slashMenu';
  import {
    liveMarkdownTransform,
    preloadImages,
    clearSelectionRevealFreeze,
    freezeSelectionReveal,
    liveMarkdownRefresh,
    setSuppressSelectionReveal,
  } from './liveMarkdownTransform';
  import { getImageWebPath } from '$features/images/imageFiles';
  import {
    buildSetContentTransaction,
    readDocContent,
    type SetEditorContentOptions,
    type SetContentResult,
  } from './editorContentSync';
  import { hasFileSystem, isIOS } from '$lib/platform';
  import { toggleBold, toggleItalic, toggleStrikethrough, isListLine } from './markdownToolbar';
  import { imagePasteHandler } from './imagePaste';
  import { openUrl } from './openUrl';
  import { wikilinkAutocomplete } from './wikilinkAutocomplete';
  import { iosTapFocus } from './iosTapFocus';
  import { acceptCompletion, completionKeymap } from '@codemirror/autocomplete';
  import { autoLinkHighlight, findUrlAtPosition } from './links/autolinks';

  interface Props {
    content?: string;
    onchange?: (content: string) => void;
    onfocuschange?: (focused: boolean) => void;
    oncursorcontext?: (ctx: { onListLine: boolean }) => void;
    scrollParent?: HTMLElement | null;
    nativeShell?: boolean;
    onopenlink: (title: string, event: MouseEvent) => void;
    onopenurl?: (url: string) => void;
  }

  let {
    content = '',
    onchange,
    onfocuschange,
    oncursorcontext,
    scrollParent = null,
    nativeShell = false,
    onopenlink,
    onopenurl,
  }: Props = $props();

  let container: HTMLDivElement;
  let view: EditorView | null = $state(null);

  let editorOwnsContent = false;

  let onchangeRafId = 0;

  const EXTERNAL_UPDATE_OPTS: SetEditorContentOptions = {
    preserveSelection: true,
    annotations: [Transaction.addToHistory.of(false)],
  };

  let anchorPos = -1;
  let anchorBlockTop = 0;
  let compensating = false;
  let userScrolling = false;
  let scrollTimer: number | null = null;

  function editorHasDomFocus(v: EditorView): boolean {
    const active = document.activeElement;
    return v.hasFocus || active === v.contentDOM || v.dom.contains(active);
  }

  function openExternalUrl(url: string): void {
    if (onopenurl) {
      onopenurl(url);
    } else {
      openUrl(url);
    }
  }

  const INLINE_STYLED_SELECTOR =
    '.cm-md-emphasis, .cm-md-strong, .cm-md-strikethrough, .cm-md-code';
  const EXTERNAL_LINK_SELECTOR = '.cm-md-link:not(.cm-md-wikilink)';
  const VISIBLE_LINE_EDGE_SELECTOR = [
    '.cm-md-wikilink',
    EXTERNAL_LINK_SELECTOR,
    INLINE_STYLED_SELECTOR,
    '.cm-md-tag',
    '.cm-md-task-checkbox-wrapper',
    '.cm-md-image-wrapper',
  ].join(', ');

  function findExternalLinkElementAtPoint(
    target: Element | null,
    x: number,
    y: number,
  ): Element | null {
    const line = target?.closest('.cm-line');
    if (!line) return null;

    for (const candidate of line.querySelectorAll(EXTERNAL_LINK_SELECTOR)) {
      const rect = candidate.getBoundingClientRect();
      if (x >= rect.left - 1 && x <= rect.right + 1 && y >= rect.top - 1 && y <= rect.bottom + 1) {
        return candidate;
      }
    }

    return null;
  }

  function getRenderedLineRight(line: HTMLElement): number | null {
    let right: number | null = null;

    for (const candidate of line.querySelectorAll(VISIBLE_LINE_EDGE_SELECTOR)) {
      const rect = (candidate as HTMLElement).getBoundingClientRect();
      if (rect.width <= 0 && rect.height <= 0) continue;
      right = right === null ? rect.right : Math.max(right, rect.right);
    }

    const walker = document.createTreeWalker(line, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();

    while (current) {
      if (current instanceof HTMLElement) {
        if (current === line || current.classList.contains('cm-md-marker-widget')) {
          current = walker.nextNode();
          continue;
        }

        const rect = current.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0) {
          right = right === null ? rect.right : Math.max(right, rect.right);
        }
      } else if (current instanceof Text) {
        const parent = current.parentElement;
        if (current.textContent && parent && !parent.closest('.cm-md-marker-widget')) {
          const range = document.createRange();
          range.selectNodeContents(current);
          for (const rect of range.getClientRects()) {
            if (rect.width <= 0 && rect.height <= 0) continue;
            right = right === null ? rect.right : Math.max(right, rect.right);
          }
        }
      }

      current = walker.nextNode();
    }

    return right;
  }

  function dispatchWikilinkOpen(title: string, event: MouseEvent): void {
    onopenlink(title, event);
  }

  let wikilinkTouch: { x: number; y: number } | null = null;

  const wikilinkClickHandler = EditorView.domEventHandlers({
    touchstart: (event) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('.cm-md-wikilink')) {
        const t = event.touches[0];
        wikilinkTouch = t ? { x: t.clientX, y: t.clientY } : null;
      } else {
        wikilinkTouch = null;
      }
      return false;
    },
    touchend: (event) => {
      const start = wikilinkTouch;
      wikilinkTouch = null;
      if (!start) return false;
      const t = event.changedTouches[0];
      if (!t || Math.hypot(t.clientX - start.x, t.clientY - start.y) > 8) return false;
      const target = event.target as HTMLElement | null;
      const wikilink = target?.closest('.cm-md-wikilink') as HTMLElement | null;
      const title = wikilink?.getAttribute('data-wikilink');
      if (!title) return false;
      event.preventDefault();
      event.stopPropagation();
      dispatchWikilinkOpen(title, event as unknown as MouseEvent);
      return true;
    },
    mousedown: (event) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest('.cm-md-wikilink')) {
        event.preventDefault();
        return true;
      }
      return false;
    },
    click: (event) => {
      const target = event.target as HTMLElement | null;
      const wikilink = target?.closest('.cm-md-wikilink') as HTMLElement | null;
      const title = wikilink?.getAttribute('data-wikilink');
      if (!title) return false;
      event.preventDefault();
      event.stopPropagation();
      dispatchWikilinkOpen(title, event);
      return true;
    },
    auxclick: (event) => {
      if (event.button !== 1) return false;
      const target = event.target as HTMLElement | null;
      const wikilink = target?.closest('.cm-md-wikilink') as HTMLElement | null;
      const title = wikilink?.getAttribute('data-wikilink');
      if (!title) return false;
      event.preventDefault();
      event.stopPropagation();
      dispatchWikilinkOpen(title, event);
      return true;
    },
  });

  function getLineHitAtPoint(
    clientX: number,
    clientY: number,
    v: EditorView,
    targetNode?: Node | null,
  ) {
    const target = targetNode instanceof Element ? targetNode : (targetNode?.parentElement ?? null);
    const hit = document.elementFromPoint(clientX, clientY);
    const lineCandidate = (hit?.closest('.cm-line') ??
      target?.closest('.cm-line')) as HTMLElement | null;
    if (!lineCandidate) return null;

    let linePos: number | null = null;
    try {
      linePos = v.posAtDOM(lineCandidate, 0);
    } catch {
      try {
        linePos = v.posAtCoords({ x: clientX, y: clientY });
      } catch {
        linePos = null;
      }
    }
    if (linePos === null) return null;

    return { line: v.state.doc.lineAt(linePos), lineEl: lineCandidate };
  }

  function getLineAtPoint(
    clientX: number,
    clientY: number,
    v: EditorView,
    targetNode?: Node | null,
  ) {
    return getLineHitAtPoint(clientX, clientY, v, targetNode)?.line ?? null;
  }

  function getLineAtMouseEvent(event: MouseEvent, v: EditorView) {
    return getLineAtPoint(event.clientX, event.clientY, v, event.target as Node | null);
  }

  function selectLineFromMouseEvent(event: MouseEvent, v: EditorView): boolean {
    if (event.button !== 0 || event.detail !== 3) return false;

    const line = getLineAtMouseEvent(event, v);
    if (!line) return false;

    event.preventDefault();
    event.stopPropagation();
    v.focus();
    window.setTimeout(() => {
      if (!view) return;
      v.dispatch({ selection: { anchor: line.from, head: line.to } });
    }, 0);
    return true;
  }

  const tripleClickLineSelectionHandler = EditorView.domEventHandlers({
    mousedown: selectLineFromMouseEvent,
    click: selectLineFromMouseEvent,
  });

  let lineEndPending: {
    clientX: number;
    clientY: number;
    visibleRight: number;
    lineTo: number;
  } | null = null;

  const lineEndClickHandler = EditorView.domEventHandlers({
    mousedown: (event, v) => {
      lineEndPending = null;
      if (event.button !== 0 || event.detail !== 1) return false;

      const targetNode = event.target as Node | null;
      const target =
        targetNode instanceof Element ? targetNode : (targetNode?.parentElement ?? null);
      const lineEl = target?.closest('.cm-line') as HTMLElement | null;
      const hit = document.elementFromPoint(event.clientX, event.clientY);
      const lineCandidate = (hit?.closest('.cm-line') ?? lineEl) as HTMLElement | null;
      if (!lineCandidate) return false;

      let linePos: number | null = null;
      try {
        linePos = v.posAtDOM(lineCandidate, 0);
      } catch {
        try {
          linePos = v.posAtCoords({ x: event.clientX, y: event.clientY });
        } catch {
          linePos = null;
        }
      }
      if (linePos === null) return false;

      const line = v.state.doc.lineAt(linePos);
      const visibleRight = getRenderedLineRight(lineCandidate);
      if (visibleRight === null || event.clientX <= visibleRight + 1) return false;

      lineEndPending = {
        clientX: event.clientX,
        clientY: event.clientY,
        visibleRight,
        lineTo: line.to,
      };
      return false;
    },
    click: (event, v) => {
      const pending = lineEndPending;
      lineEndPending = null;
      if (!pending) return false;
      if (event.button !== 0 || event.detail !== 1) return false;
      if (!v.state.selection.main.empty) return false;
      if (
        Math.abs(event.clientX - pending.clientX) > 2 ||
        Math.abs(event.clientY - pending.clientY) > 2
      ) {
        return false;
      }

      event.preventDefault();
      v.dispatch({ selection: { anchor: pending.lineTo } });
      return true;
    },
  });

  function resolveTapPositionAt(
    clientX: number,
    clientY: number,
    v: EditorView,
    targetNode?: Node | null,
    requireLine = false,
  ): number | null {
    const hit = getLineHitAtPoint(clientX, clientY, v, targetNode);
    if (!hit) return requireLine ? null : v.posAtCoords({ x: clientX, y: clientY }, false);
    const { line, lineEl } = hit;
    if (line.from === line.to) return line.from;
    const rect = lineEl.getBoundingClientRect();
    const x = Math.min(Math.max(clientX, rect.left + 1), rect.right - 1);
    const y = Math.min(Math.max(clientY, rect.top + 1), rect.bottom - 1);
    const pos = v.posAtCoords({ x, y }, false);
    if (pos !== null && pos >= line.from && pos <= line.to) return pos;

    const visibleRight = getRenderedLineRight(lineEl);
    if (visibleRight !== null && clientX > visibleRight + 1) return line.to;
    return line.from;
  }

  function resolveTapPosition(event: MouseEvent, v: EditorView): number | null {
    return resolveTapPositionAt(event.clientX, event.clientY, v, event.target as Node | null);
  }

  // svelte-ignore state_referenced_locally
  const mobileTapCaretCorrection =
    nativeShell && !isIOS
      ? [
          EditorView.domEventHandlers({
            click: (event, v) => {
              if (event.button !== 0 || event.detail !== 1) return false;
              if (pendingLinkUrl !== null || lineEndPending !== null) return false;
              const sel = v.state.selection.main;
              if (!sel.empty) return false;
              const desired = resolveTapPosition(event, v);
              if (desired === null || desired === sel.head) return false;
              v.dispatch({ selection: { anchor: desired }, scrollIntoView: false });
              return false;
            },
          }),
        ]
      : [];

  function resolveLinkUrlFromElement(v: EditorView, link: Element): string | null {
    try {
      const offsetStart = v.posAtDOM(link, 0);
      const offsetEnd = v.posAtDOM(link, link.childNodes.length);
      const pos = Math.floor((offsetStart + offsetEnd) / 2);
      return findUrlAtPosition(v, pos);
    } catch {
      return null;
    }
  }

  let pendingLinkUrl: string | null = null;

  let externalLinkTouch: { x: number; y: number } | null = null;

  const linkClickHandler = EditorView.domEventHandlers({
    touchstart: (event) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest(EXTERNAL_LINK_SELECTOR) && !target.closest('.cm-md-wikilink')) {
        const t = event.touches[0];
        externalLinkTouch = t ? { x: t.clientX, y: t.clientY } : null;
      } else {
        externalLinkTouch = null;
      }
      return false;
    },
    touchend: (event, v) => {
      const start = externalLinkTouch;
      externalLinkTouch = null;
      if (!start) return false;
      const t = event.changedTouches[0];
      if (!t || Math.hypot(t.clientX - start.x, t.clientY - start.y) > 8) return false;
      const target = event.target as HTMLElement | null;
      const hit = document.elementFromPoint(t.clientX, t.clientY);
      const link =
        findExternalLinkElementAtPoint(hit, t.clientX, t.clientY) ??
        findExternalLinkElementAtPoint(target, t.clientX, t.clientY) ??
        hit?.closest(EXTERNAL_LINK_SELECTOR) ??
        target?.closest(EXTERNAL_LINK_SELECTOR);
      if (!link || link.closest('.cm-md-wikilink')) return false;
      const url = resolveLinkUrlFromElement(v, link);
      if (!url) return false;
      event.preventDefault();
      event.stopPropagation();
      openExternalUrl(url);
      return true;
    },
    mousedown: (event, v) => {
      pendingLinkUrl = null;
      const targetNode = event.target as Node | null;
      const target =
        targetNode instanceof Element ? targetNode : (targetNode?.parentElement ?? null);
      if (target?.closest('a.cm-md-table-link')) return false;
      const hit = document.elementFromPoint(event.clientX, event.clientY);
      const link =
        findExternalLinkElementAtPoint(hit, event.clientX, event.clientY) ??
        findExternalLinkElementAtPoint(target, event.clientX, event.clientY) ??
        hit?.closest(EXTERNAL_LINK_SELECTOR) ??
        target?.closest(EXTERNAL_LINK_SELECTOR);
      if (!link) return false;
      const url = resolveLinkUrlFromElement(v, link);
      if (!url) return false;
      pendingLinkUrl = url;
      event.preventDefault();
      return true;
    },
    click: (event) => {
      const url = pendingLinkUrl;
      pendingLinkUrl = null;
      if (!url) return false;
      event.preventDefault();
      event.stopPropagation();
      openExternalUrl(url);
      return true;
    },
  });

  function updateScrollAnchor(v: EditorView) {
    const sp = scrollParent;
    if (!sp || compensating) return;
    const vpTop = sp.getBoundingClientRect().top - v.dom.getBoundingClientRect().top;
    if (vpTop > 0) {
      try {
        const block = v.lineBlockAtHeight(vpTop);
        anchorPos = block.from;
        anchorBlockTop = block.top;
      } catch {
        anchorPos = -1;
      }
    } else {
      anchorPos = -1;
    }
  }

  let pointerSelectionSettleTimer: number | null = null;

  function clearPointerSelectionSettleTimer(): void {
    if (pointerSelectionSettleTimer !== null) {
      clearTimeout(pointerSelectionSettleTimer);
      pointerSelectionSettleTimer = null;
    }
  }

  function snapSelectionPastMarkdownMarkers(v: EditorView, wasDragging: boolean): void {
    const main = v.state.selection.main;
    if (main.empty) return;

    const forward = main.anchor <= main.head;
    const origFrom = forward ? main.anchor : main.head;
    const origTo = forward ? main.head : main.anchor;

    const doc = v.state.doc;
    const tree = syntaxTree(v.state);

    let from = origFrom;
    let to = origTo;

    tree.iterate({
      enter: (node) => {
        if (node.to < origFrom || node.from > origTo) return;

        if (/^ATXHeading[1-6]$/.test(node.name)) {
          if (!wasDragging) return;
          const head = doc.sliceString(node.from, Math.min(node.to, node.from + 8));
          const marker = head.match(/^#+ ?/)?.[0] ?? '';
          if (!marker) return;
          const markerEnd = node.from + marker.length;
          if (origFrom === markerEnd && origTo > markerEnd) {
            from = Math.min(from, node.from);
          }
          return;
        }

        let markerLen = 0;
        if (node.name === 'StrongEmphasis' || node.name === 'Strikethrough') markerLen = 2;
        else if (node.name === 'Emphasis') markerLen = 1;
        else if (node.name === 'InlineCode') {
          const head = doc.sliceString(node.from, Math.min(node.to, node.from + 10));
          markerLen = head.match(/^`+/)?.[0].length ?? 0;
        } else {
          return;
        }
        if (markerLen === 0) return;

        const outerFrom = node.from;
        const outerTo = node.to;
        const innerFrom = outerFrom + markerLen;
        const innerTo = outerTo - markerLen;
        if (innerFrom >= innerTo) return;

        if (origFrom > innerFrom || origTo < innerTo) return;

        if (origFrom <= outerFrom && origTo === innerTo) {
          to = Math.max(to, outerTo);
        }
        if (origTo >= outerTo && origFrom === innerFrom) {
          from = Math.min(from, outerFrom);
        }
        if (wasDragging && origFrom === innerFrom && origTo === innerTo) {
          from = Math.min(from, outerFrom);
          to = Math.max(to, outerTo);
        }
      },
    });

    if (from === origFrom && to === origTo) return;

    v.dispatch({
      selection: EditorSelection.single(forward ? from : to, forward ? to : from),
    });
  }

  function schedulePointerSelectionSettle(v: EditorView, wasDragging: boolean): void {
    clearPointerSelectionSettleTimer();
    pointerSelectionSettleTimer = window.setTimeout(() => {
      pointerSelectionSettleTimer = null;
      snapSelectionPastMarkdownMarkers(v, wasDragging);
    }, 0);
  }

  function setPointerSelectionRevealSuppressed(v: EditorView, suppressed: boolean): void {
    setSuppressSelectionReveal(suppressed);
    v.dom.toggleAttribute('data-selection-reveal-suppressed', suppressed);
  }

  // svelte-ignore state_referenced_locally
  const cmOwnsScroller = nativeShell;

  let warmRafId = 0;
  function scheduleWarm(): void {
    if (!cmOwnsScroller || warmRafId) return;
    if (
      typeof window !== 'undefined' &&
      (window as { __futoDisableScrollWarm?: boolean }).__futoDisableScrollWarm
    )
      return;
    warmRafId = requestAnimationFrame(() => {
      warmRafId = 0;
      if (view) warmHeightMap(view);
    });
  }

  onMount(() => {
    preloadImages(content, hasFileSystem ? getImageWebPath : undefined, () => view);

    anchorPos = -1;
    anchorBlockTop = 0;
    compensating = false;

    const extensions = [
      drawSelection(),
      cursorMotionKeymap,
      listContinuationKeymap,
      orderedListRenumber,
      history(),
      keymap.of([
        {
          key: 'Mod-b',
          run: (v) => {
            toggleBold(v);
            return true;
          },
        },
        {
          key: 'Mod-i',
          run: (v) => {
            toggleItalic(v);
            return true;
          },
        },
        {
          key: 'Mod-Shift-s',
          run: (v) => {
            toggleStrikethrough(v);
            return true;
          },
        },
        { key: 'Tab', run: acceptCompletion },
        indentWithTab,
        ...completionKeymap,
        ...defaultKeymap,
        ...historyKeymap,
      ]),
      ...markdownEditorLanguageExtensions(),
      liveMarkdownTransform,
      autoLinkHighlight,
      interactiveTableEditor,
      ...(nativeShell ? [] : selectionToolbar),
      slashMenu,
      wikilinkAutocomplete(),
      imagePasteHandler,
      tripleClickLineSelectionHandler,
      lineEndClickHandler,
      ...iosTapFocus({
        enabled: isIOS,
        resolveTapPosition: ({ clientX, clientY, target }, v) =>
          resolveTapPositionAt(clientX, clientY, v, target instanceof Node ? target : null, true),
        shouldIgnoreTap: (target) => {
          const el =
            target instanceof Element ? target : ((target as Node | null)?.parentElement ?? null);
          if (!el) return false;
          const wikilink = el.closest('.cm-md-wikilink');
          if (wikilink) return !wikilink.classList.contains('cm-md-wikilink-broken');
          return !!el.closest('.cm-md-link');
        },
      }),
      ...mobileTapCaretCorrection,
      wikilinkClickHandler,
      linkClickHandler,
      EditorView.contentAttributes.of({
        autocorrect: 'on',
        autocapitalize: 'sentences',
        spellcheck: 'false',
        enterkeyhint: 'return',
      }),
      EditorView.lineWrapping,
      EditorView.theme({
        '&': { height: 'auto', fontSize: '18px' },
        '.cm-content': {
          padding: '0',
          fontFamily: "'Barlow', system-ui, sans-serif",
        },
        '.cm-focused': { outline: 'none' },
      }),
      EditorView.updateListener.of((update) => {
        const sp = scrollParent;
        if (!sp) return;

        if (
          update.heightChanged &&
          !update.docChanged &&
          !userScrolling &&
          anchorPos >= 0 &&
          anchorPos <= update.state.doc.length
        ) {
          try {
            const block = update.view.lineBlockAt(anchorPos);
            const delta = block.top - anchorBlockTop;
            if (Math.abs(delta) > 0.5) {
              compensating = true;
              sp.scrollTop += delta;
              anchorBlockTop = block.top;
              requestAnimationFrame(() => {
                compensating = false;
              });
            }
          } catch {
            /* anchor position might be invalid after large edits */
          }
        }

        updateScrollAnchor(update.view);
      }),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && onchange) {
          editorOwnsContent = true;
          if (document.visibilityState === 'hidden') {
            if (onchangeRafId) {
              cancelAnimationFrame(onchangeRafId);
              onchangeRafId = 0;
            }
            onchange(update.state.doc.toString());
          } else if (!onchangeRafId) {
            onchangeRafId = requestAnimationFrame(() => {
              onchangeRafId = 0;
              if (view) onchange(view.state.doc.toString());
            });
          }
        }
      }),
      EditorView.updateListener.of((update) => {
        if (update.focusChanged) {
          onfocuschange?.(editorHasDomFocus(update.view));
        }
      }),
      EditorView.updateListener.of(
        (() => {
          let lastOnList = false;
          return (update: ViewUpdate) => {
            if (!update.selectionSet && !update.docChanged) return;
            const line = update.state.doc.lineAt(update.state.selection.main.head);
            const onList = isListLine(line.text);
            if (onList !== lastOnList) {
              lastOnList = onList;
              oncursorcontext?.({ onListLine: onList });
            }
          };
        })(),
      ),
    ];

    const v = new EditorView({
      state: EditorState.create({
        doc: content,
        extensions,
      }),
      parent: container,
    });

    view = v;

    let warmResizeObserver: ResizeObserver | null = null;
    if (cmOwnsScroller) {
      scheduleWarm();
      let lastWarmWidth = v.scrollDOM.clientWidth;
      warmResizeObserver = new ResizeObserver(() => {
        const w = v.scrollDOM.clientWidth;
        if (w !== lastWarmWidth) {
          lastWarmWidth = w;
          scheduleWarm();
        }
      });
      warmResizeObserver.observe(v.scrollDOM);
    }

    if (!nativeShell) {
      requestAnimationFrame(() => {
        if (!view) return;
        view.focus();
        if (!view.hasFocus) {
          view.contentDOM.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
        }
        onfocuschange?.(editorHasDomFocus(view));
      });
    }

    let mouseDownInEditor = false;
    let dragMoved = false;
    let mouseDownX = 0;
    let mouseDownY = 0;
    const onEditorMouseDown = (event: MouseEvent) => {
      if (event.button !== 0) return;
      mouseDownInEditor = true;
      dragMoved = false;
      mouseDownX = event.clientX;
      mouseDownY = event.clientY;
      freezeSelectionReveal(v.hasFocus, v.state.selection.ranges);
      setPointerSelectionRevealSuppressed(v, false);
    };
    const onGlobalPointerMove = (event: MouseEvent) => {
      if (!mouseDownInEditor) return;
      if (!dragMoved) {
        const dx = event.clientX - mouseDownX;
        const dy = event.clientY - mouseDownY;
        if (dx * dx + dy * dy < 9) return;
      }
      dragMoved = true;
      setPointerSelectionRevealSuppressed(v, true);
    };
    const onGlobalMouseUp = () => {
      if (!mouseDownInEditor) return;
      const wasDragging = mouseDownInEditor && dragMoved;
      mouseDownInEditor = false;
      dragMoved = false;
      clearSelectionRevealFreeze();
      setPointerSelectionRevealSuppressed(v, false);
      v.dispatch({ effects: liveMarkdownRefresh.of(null) });
      schedulePointerSelectionSettle(v, wasDragging);
    };
    const onGlobalBlur = () => {
      mouseDownInEditor = false;
      dragMoved = false;
      clearSelectionRevealFreeze();
      setPointerSelectionRevealSuppressed(v, false);
      clearPointerSelectionSettleTimer();
      onfocuschange?.(false);
    };
    if (!nativeShell) {
      v.dom.addEventListener('mousedown', onEditorMouseDown, true);
      window.addEventListener('mousemove', onGlobalPointerMove, true);
      window.addEventListener('mouseup', onGlobalMouseUp, true);
      window.addEventListener('blur', onGlobalBlur);
    }

    if (import.meta.env.DEV) {
      const w = window as any;
      w.__cmToggle = (v: EditorView, name: string) => {
        const fns: Record<string, (v: EditorView) => void> = {
          bold: toggleBold,
          italic: toggleItalic,
          strikethrough: toggleStrikethrough,
        };
        fns[name]?.(v);
      };
      w.__cmGetView = () => view;
      import('../../../factory/driver/futoNotes').then(({ installDriver }) => {
        if (view) installDriver(view);
      });
    }

    return () => {
      if (onchangeRafId) {
        cancelAnimationFrame(onchangeRafId);
        onchangeRafId = 0;
      }
      if (warmRafId) {
        cancelAnimationFrame(warmRafId);
        warmRafId = 0;
      }
      warmResizeObserver?.disconnect();
      clearPointerSelectionSettleTimer();
      v.dom.removeEventListener('mousedown', onEditorMouseDown, true);
      window.removeEventListener('mousemove', onGlobalPointerMove, true);
      window.removeEventListener('mouseup', onGlobalMouseUp, true);
      window.removeEventListener('blur', onGlobalBlur);
      clearSelectionRevealFreeze();
      setPointerSelectionRevealSuppressed(v, false);
      view?.destroy();
      view = null;
    };
  });

  $effect(() => {
    if (!view) return;
    const c = content;
    if (editorOwnsContent) {
      editorOwnsContent = false;
      if (view.state.doc.length === c.length) return;
    }
    setContent(c, EXTERNAL_UPDATE_OPTS);
  });

  $effect(() => {
    const v = view;
    const sp = scrollParent;
    if (!v || !sp) return;

    const onScroll = () => {
      userScrolling = true;
      if (scrollTimer !== null) clearTimeout(scrollTimer);
      scrollTimer = window.setTimeout(() => {
        userScrolling = false;
        scrollTimer = null;
      }, 150);
      updateScrollAnchor(v);
    };
    sp.addEventListener('scroll', onScroll, { passive: true });

    return () => {
      sp.removeEventListener('scroll', onScroll);
      if (scrollTimer !== null) {
        clearTimeout(scrollTimer);
        scrollTimer = null;
      }
    };
  });

  export function setContent(text: string, options: SetEditorContentOptions = {}): void {
    if (!view) return;
    const result = buildSetContentTransaction(view.state, text, options);
    if (!result) return;
    if (!options.preserveSelection) {
      anchorPos = -1;
      anchorBlockTop = 0;
      compensating = false;
    }
    view.dispatch(result.spec);
    if (!options.preserveSelection) scheduleWarm();
    const preloadText = result.insertedText;
    if (preloadText) {
      const getImageFn = hasFileSystem ? getImageWebPath : undefined;
      const viewRef = view;
      queueMicrotask(() => preloadImages(preloadText, getImageFn, () => viewRef));
    }
  }

  export function focus(): void {
    if (!view) return;
    view.focus();
    if (!view.hasFocus) {
      view.contentDOM.dispatchEvent(new FocusEvent('focus', { bubbles: true }));
    }
  }

  export function refreshDecorations(): void {
    if (!view) return;
    view.dispatch({ effects: liveMarkdownRefresh.of(null) });
  }

  export function placeCaretAtEnd(): void {
    if (!view) return;
    view.dispatch({
      selection: { anchor: view.state.doc.length },
      scrollIntoView: true,
    });
  }

  export function blur(): void {
    if (view) {
      view.contentDOM.blur();
      view.dom.blur();
    }
  }

  export function getContent(): string | undefined {
    return readDocContent(view);
  }

  export function hasFocus(): boolean {
    return view?.hasFocus ?? false;
  }

  export function isComposing(): boolean {
    return Boolean(view?.composing || view?.compositionStarted);
  }

  export function getView(): EditorView | null {
    return view;
  }

  export function warmScroll(): { grew: number; steps: number } | null {
    if (!view) return null;
    view.measure();
    return warmHeightMap(view);
  }

  export function getSelection(): { from: number; to: number } | null {
    if (!view) return null;
    const sel = view.state.selection.main;
    return { from: sel.from, to: sel.to };
  }

  export function setSelection(from: number, to: number): void {
    if (!view) return;
    const len = view.state.doc.length;
    const clampedFrom = Math.max(0, Math.min(from, len));
    const clampedTo = Math.max(0, Math.min(to, len));
    view.dispatch({
      selection: { anchor: clampedFrom, head: clampedTo },
    });
  }
</script>

<div bind:this={container}></div>
