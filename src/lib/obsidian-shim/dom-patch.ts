// Obsidian patches DOM prototypes with helper methods plugins rely on.
// This module installs the same patches so plugins-in-the-wild like
// Tag Wrangler that call `document.on(...)` or `el.addClass(...)` find them.
// Idempotent — safe to import multiple times.

type SelectorCallback = (this: HTMLElement, evt: Event, target: HTMLElement | null) => unknown;

let installed = false;

export function installDomPatches(): void {
  if (installed) return;
  if (typeof window === 'undefined' || typeof Document === 'undefined') return;
  installed = true;

  // ── Event-delegation .on / .off on Document / HTMLElement ────────────
  // Signature: el.on(event, selector, callback[, options]). Real Obsidian
  // implements event delegation: only fires the callback when the event
  // target matches the selector.
  function on(this: EventTarget, event: string, selector: string, callback: SelectorCallback, options?: AddEventListenerOptions): EventTarget {
    const listener = (evt: Event) => {
      const target = (evt.target as Element | null)?.closest?.(selector) as HTMLElement | null;
      if (target) callback.call(target, evt, target);
    };
    // Store the listener on the callback so .off() can find it.
    const map = ((callback as unknown as Record<string, unknown>).__obsListeners ??= new Map<string, EventListener>()) as Map<string, EventListener>;
    map.set(`${event}:${selector}`, listener as EventListener);
    this.addEventListener(event, listener, options);
    return this;
  }
  function off(this: EventTarget, event: string, selector: string, callback: SelectorCallback): EventTarget {
    const map = (callback as unknown as { __obsListeners?: Map<string, EventListener> }).__obsListeners;
    const listener = map?.get(`${event}:${selector}`);
    if (listener) {
      this.removeEventListener(event, listener);
      map!.delete(`${event}:${selector}`);
    }
    return this;
  }
  for (const proto of [Document.prototype, HTMLElement.prototype, Window.prototype]) {
    if (!('on' in proto)) Object.defineProperty(proto, 'on', { value: on, configurable: true, writable: true });
    if (!('off' in proto)) Object.defineProperty(proto, 'off', { value: off, configurable: true, writable: true });
  }

  // ── HTMLElement helpers ──────────────────────────────────────────────
  const elProto = HTMLElement.prototype;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  function define(name: string, fn: (this: any, ...args: any[]) => unknown): void {
    if (!(name in elProto)) Object.defineProperty(elProto, name, { value: fn, configurable: true, writable: true });
  }
  define('addClass', function (this: HTMLElement, ...names: string[]) { this.classList.add(...names); return this; });
  define('addClasses', function (this: HTMLElement, names: string[]) { this.classList.add(...names); return this; });
  define('removeClass', function (this: HTMLElement, ...names: string[]) { this.classList.remove(...names); return this; });
  define('removeClasses', function (this: HTMLElement, names: string[]) { this.classList.remove(...names); return this; });
  define('toggleClass', function (this: HTMLElement, name: string, force?: boolean) { this.classList.toggle(name, force); return this; });
  define('hasClass', function (this: HTMLElement, name: string) { return this.classList.contains(name); });
  define('setText', function (this: HTMLElement, text: string | DocumentFragment) {
    if (typeof text === 'string') this.textContent = text;
    else this.replaceChildren(text);
    return this;
  });
  define('empty', function (this: HTMLElement) { while (this.firstChild) this.removeChild(this.firstChild); return this; });
  define('detach', function (this: HTMLElement) { this.remove(); return this; });
  define('show', function (this: HTMLElement) { this.style.display = ''; return this; });
  define('hide', function (this: HTMLElement) { this.style.display = 'none'; return this; });
  define('setCssProps', function (this: HTMLElement, props: Record<string, string | null | undefined>) {
    for (const [k, v] of Object.entries(props)) {
      if (v === null || v === undefined) this.style.removeProperty(k);
      else this.style.setProperty(k, String(v));
    }
    return this;
  });
  define('setCssStyles', function (this: HTMLElement, styles: Record<string, string | null | undefined>) {
    for (const [k, v] of Object.entries(styles)) {
      if (v === null || v === undefined) this.style.removeProperty(k);
      else (this.style as unknown as Record<string, string>)[k] = String(v);
    }
    return this;
  });
  define('appendText', function (this: HTMLElement, text: string) { this.appendChild(document.createTextNode(text)); return this; });
  define('insertAfter', function (this: HTMLElement, node: Node, ref: Node) { (this as ParentNode).insertBefore(node, ref.nextSibling); return this; });
  define('matchParent', function (this: HTMLElement, selector: string): HTMLElement | null { return this.closest(selector) as HTMLElement | null; });
  define('find', function (this: HTMLElement, selector: string): HTMLElement | null { return this.querySelector(selector); });
  define('findAll', function (this: HTMLElement, selector: string): HTMLElement[] { return Array.from(this.querySelectorAll(selector)) as HTMLElement[]; });
  define('findAllSelf', function (this: HTMLElement, selector: string): HTMLElement[] {
    const out = Array.from(this.querySelectorAll(selector)) as HTMLElement[];
    if (this.matches(selector)) out.unshift(this);
    return out;
  });

  function createChild(this: ParentNode, tag: string, attrs?: ElCreateOptions | string, cb?: (el: HTMLElement) => void): HTMLElement {
    const el = document.createElement(tag);
    if (typeof attrs === 'string') {
      el.textContent = attrs;
    } else if (attrs) {
      if (attrs.cls) el.className = Array.isArray(attrs.cls) ? attrs.cls.join(' ') : attrs.cls;
      if (attrs.text != null) el.textContent = String(attrs.text);
      if (attrs.attr) {
        for (const [k, v] of Object.entries(attrs.attr)) {
          if (v != null) el.setAttribute(k, String(v));
        }
      }
      if (attrs.title) el.title = attrs.title;
      if (attrs.href !== undefined && el instanceof HTMLAnchorElement) el.href = attrs.href;
      if (attrs.type !== undefined && el instanceof HTMLInputElement) el.type = attrs.type;
      if (attrs.value !== undefined && el instanceof HTMLInputElement) el.value = String(attrs.value);
      if (attrs.placeholder !== undefined && el instanceof HTMLInputElement) el.placeholder = attrs.placeholder;
    }
    this.appendChild(el);
    cb?.(el);
    return el;
  }
  interface ElCreateOptions { cls?: string | string[]; text?: string | number; attr?: Record<string, string | number | boolean | null | undefined>; title?: string; href?: string; type?: string; value?: string | number; placeholder?: string }

  for (const proto of [elProto, Document.prototype, DocumentFragment.prototype]) {
    if (!('createEl' in proto)) Object.defineProperty(proto, 'createEl', { value: createChild, configurable: true, writable: true });
    if (!('createDiv' in proto)) Object.defineProperty(proto, 'createDiv', {
      value: function (this: ParentNode, attrs?: ElCreateOptions | string, cb?: (el: HTMLDivElement) => void) {
        return createChild.call(this, 'div', attrs, cb as (el: HTMLElement) => void) as HTMLDivElement;
      },
      configurable: true, writable: true,
    });
    if (!('createSpan' in proto)) Object.defineProperty(proto, 'createSpan', {
      value: function (this: ParentNode, attrs?: ElCreateOptions | string, cb?: (el: HTMLSpanElement) => void) {
        return createChild.call(this, 'span', attrs, cb as (el: HTMLElement) => void) as HTMLSpanElement;
      },
      configurable: true, writable: true,
    });
  }

  // ── Standalone createDiv/createSpan/createEl on global scope ─────────
  // Obsidian also exposes these as global functions for use outside DOM context.
  const w = window as unknown as Record<string, unknown>;
  if (typeof w.createDiv !== 'function') {
    w.createDiv = (attrs?: ElCreateOptions | string) => {
      const el = document.createElement('div');
      if (typeof attrs === 'string') el.textContent = attrs;
      return el;
    };
  }
  if (typeof w.createEl !== 'function') {
    w.createEl = (tag: string, attrs?: ElCreateOptions | string) => {
      const el = document.createElement(tag);
      if (typeof attrs === 'string') el.textContent = attrs;
      return el;
    };
  }
  // Obsidian globals: `activeWindow` and `activeDocument` point to the
  // currently-focused window/document, which in pop-out windows differs
  // from `window`/`document`. FUTO has only one window, so they map 1:1.
  if (!('activeWindow' in w)) Object.defineProperty(w, 'activeWindow', { get: () => window, configurable: true });
  if (!('activeDocument' in w)) Object.defineProperty(w, 'activeDocument', { get: () => document, configurable: true });
  // `createFragment` — Obsidian global returning a DocumentFragment built
  // by a callback. Used by Admonition, Linter, etc.
  if (typeof w.createFragment !== 'function') {
    w.createFragment = (cb?: (frag: DocumentFragment) => void): DocumentFragment => {
      const frag = document.createDocumentFragment();
      cb?.(frag);
      return frag;
    };
  }
  // `requestUrl` is sometimes accessed as a global too. We re-export from
  // the obsidian module already; expose on window for legacy plugins.
}
