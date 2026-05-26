// Misc utility exports Obsidian's `obsidian` module ships. Real plugins
// import { debounce, setIcon, normalizePath } and similar from 'obsidian'.

export function debounce<A extends unknown[]>(
  fn: (...args: A) => unknown,
  wait: number,
  _resetTimer = false,
): ((...args: A) => void) & { cancel: () => void } {
  let t: ReturnType<typeof setTimeout> | null = null;
  let pendingArgs: A | null = null;
  const debounced = (...args: A) => {
    pendingArgs = args;
    if (t) clearTimeout(t);
    t = setTimeout(() => {
      const a = pendingArgs!;
      t = null;
      pendingArgs = null;
      fn(...a);
    }, wait);
  };
  debounced.cancel = () => {
    if (t) { clearTimeout(t); t = null; pendingArgs = null; }
  };
  return debounced as ((...args: A) => void) & { cancel: () => void };
}

export function normalizePath(path: string): string {
  return path.replace(/\\/g, '/').replace(/\/+$/, '').replace(/^\/+/, '');
}

export function setIcon(parent: HTMLElement, _iconId: string): void {
  // Real implementation would mount a lucide SVG. v1: leave empty — plugins
  // that depend on the visible icon will still function without it.
  parent.classList.add('obsidian-shim-icon');
}

export function getIcon(_iconId: string): SVGSVGElement | null {
  return null;
}

export function addIcon(_iconId: string, _svgContent: string): void {
  /* no-op */
}

/** Returns the list of registered icon ids. Used by Admonition's icon picker. */
export function getIconIds(): string[] {
  // We don't actually wire a lucide icon set yet; return common Obsidian
  // icon names so plugins that filter the list see something.
  return [
    'document', 'folder', 'tag', 'star', 'search', 'edit', 'trash',
    'check-circle', 'alert-circle', 'info', 'help-circle', 'lightbulb',
    'pin', 'bookmark', 'link', 'image', 'paperclip', 'list', 'list-ordered',
  ];
}

/** Returns the SVG string for an icon id, or empty string if unknown. */
export function getIconString(_id: string): string {
  return '';
}

/** Obsidian's i18n locale probe. Returns e.g. "en" or "en-us". */
export function getLanguage(): string {
  if (typeof navigator !== 'undefined' && navigator.language) return navigator.language;
  return 'en';
}

/** Obsidian's running-version probe. We claim 1.4.0 — covers every top-25
 *  plugin's minAppVersion as of 2026 and avoids gating off newer features. */
export function requireApiVersion(version: string): boolean {
  const parts = version.split('.').map((n) => parseInt(n, 10) || 0);
  const ours = [1, 4, 0];
  for (let i = 0; i < parts.length; i++) {
    const a = ours[i] ?? 0;
    const b = parts[i];
    if (a > b) return true;
    if (a < b) return false;
  }
  return true;
}

/** Match Obsidian's apiVersion / app.version constants. */
export const apiVersion = '1.4.0';

/** Module-level `moment` reference — Obsidian re-exports moment.js. Plugins
 * read `obsidian.moment(...)` for date math. v1 stubs it as a noop function;
 * if a real plugin needs date math, we can bundle moment. */
export const moment = ((..._args: unknown[]) => {
  console.warn('[obsidian-shim] moment() called but moment.js is not bundled. Returning a stub.');
  return {
    format: (_f?: string) => '',
    isValid: () => false,
    toDate: () => new Date(),
    valueOf: () => Date.now(),
  };
}) as unknown as ((...args: unknown[]) => unknown) & Record<string, unknown>;
// Common helpers plugins reach for: locale/etc.
moment.locale = () => 'en';
moment.localeData = () => ({ longDateFormat: () => '', months: () => [], weekdays: () => [] });

export class Component {
  private children: Component[] = [];
  load(): void { this.onload(); }
  unload(): void {
    for (const c of this.children.splice(0)) c.unload();
    this.onunload();
  }
  addChild<T extends Component>(c: T): T { this.children.push(c); c.load(); return c; }
  removeChild<T extends Component>(c: T): T {
    const i = this.children.indexOf(c);
    if (i >= 0) { this.children.splice(i, 1); c.unload(); }
    return c;
  }
  onload(): void { /* override */ }
  onunload(): void { /* override */ }
}

export class MarkdownRenderer {
  static async render(
    _app: unknown,
    markdown: string,
    el: HTMLElement,
    _sourcePath: string,
    _component: unknown,
  ): Promise<void> {
    // Phase 4: hook into liveMarkdownTransform's renderer. v1: dump as <pre>.
    const pre = document.createElement('pre');
    pre.style.whiteSpace = 'pre-wrap';
    pre.textContent = markdown;
    el.appendChild(pre);
  }
}
