// Suggest-related base classes. Real Obsidian has AbstractInputSuggest,
// EditorSuggest, PopoverSuggest, HoverPopover. Plugins extend these to
// build autocomplete dropdowns over <input> elements.
//
// v1: constructible no-op. The dropdown won't render, but plugins that
// instantiate these (Homepage's file autocomplete) don't crash on load.

export class AbstractInputSuggest<T> {
  app: unknown;
  inputEl: HTMLInputElement;

  constructor(app: unknown, inputEl: HTMLInputElement) {
    this.app = app;
    this.inputEl = inputEl;
  }
  getSuggestions(_query: string): T[] | Promise<T[]> { return []; }
  renderSuggestion(_value: T, _el: HTMLElement): void { /* override */ }
  selectSuggestion(_value: T, _evt: MouseEvent | KeyboardEvent): void { /* override */ }
  // Some plugins call setValue/getValue/close. Stub safe.
  setValue(_value: string): void {}
  getValue(): string { return this.inputEl.value; }
  close(): void {}
  open(): void {}
}

export class PopoverSuggest<T> extends AbstractInputSuggest<T> {}

// EditorSuggest is the suggest variant that hooks into the CM6 editor.
// v1: stub — extending it won't do anything; the suggest popup won't show.
export class EditorSuggest<T> {
  app: unknown;
  scope = { register(_m: string[], _k: string | null, _f: () => unknown): void {} };
  context: unknown = null;
  limit = 50;

  constructor(app: unknown) { this.app = app; }
  onTrigger(_cursor: unknown, _editor: unknown, _file: unknown): unknown { return null; }
  getSuggestions(_context: unknown): T[] | Promise<T[]> { return []; }
  renderSuggestion(_value: T, _el: HTMLElement): void { /* override */ }
  selectSuggestion(_value: T, _evt: MouseEvent | KeyboardEvent): void { /* override */ }
  close(): void {}
}

// Hover popover is a tooltip-like UI. Stub.
export class HoverPopover {
  parent: unknown;
  hoverEl: HTMLElement;
  constructor(parent: unknown, _targetEl?: HTMLElement, _waitTime?: number) {
    this.parent = parent;
    this.hoverEl = typeof document !== 'undefined' ? document.createElement('div') : ({} as HTMLElement);
  }
  hide(): void {}
}
