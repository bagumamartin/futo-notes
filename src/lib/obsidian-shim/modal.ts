import type { App } from './app';

// Obsidian's Modal mounts a container and lets the plugin write into `contentEl`.
// We replicate that via a stack-managed DOM overlay. Real Svelte mounting is
// not used — the plugin owns the children of contentEl.

const stack: Modal[] = [];
let host: HTMLElement | null = null;

function ensureHost(): HTMLElement {
  if (host) return host;
  host = document.createElement('div');
  host.className = 'obsidian-shim-modal-host';
  host.style.position = 'fixed';
  host.style.inset = '0';
  host.style.zIndex = '9999';
  host.style.pointerEvents = 'none';
  document.body.appendChild(host);
  return host;
}

export class Modal {
  app: App;
  modalEl: HTMLElement;
  contentEl: HTMLElement;
  titleEl: HTMLElement;
  containerEl: HTMLElement;
  scope = {
    register(_mods: string[], _key: string | null, _fn: () => unknown): void {},
  };

  constructor(app: App) {
    this.app = app;
    const root = ensureHost();
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'modal-container mod-dim';
    this.containerEl.style.cssText = 'position:absolute;inset:0;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,0.45);pointer-events:auto;';
    this.modalEl = document.createElement('div');
    this.modalEl.className = 'modal';
    this.modalEl.style.cssText = 'background:var(--color-bg,#fff);color:var(--color-text,#111);padding:16px 18px;border-radius:8px;max-width:min(90vw,520px);min-width:280px;max-height:80vh;overflow:auto;box-shadow:0 18px 60px rgba(0,0,0,0.35);';
    this.titleEl = document.createElement('div');
    this.titleEl.className = 'modal-title';
    this.titleEl.style.cssText = 'font-weight:600;font-size:1.05rem;margin-bottom:10px;';
    this.contentEl = document.createElement('div');
    this.contentEl.className = 'modal-content';
    this.modalEl.appendChild(this.titleEl);
    this.modalEl.appendChild(this.contentEl);
    this.containerEl.appendChild(this.modalEl);
    this.containerEl.addEventListener('click', (e) => {
      if (e.target === this.containerEl) this.close();
    });
    root.appendChild(this.containerEl);
  }

  setTitle(title: string): this {
    this.titleEl.textContent = title;
    return this;
  }

  open(): void {
    stack.push(this);
    this.onOpen();
  }

  close(): void {
    const idx = stack.indexOf(this);
    if (idx >= 0) stack.splice(idx, 1);
    try { this.onClose(); } catch (e) { console.error(e); }
    this.containerEl.remove();
  }

  onOpen(): void { /* override */ }
  onClose(): void { /* override */ }
}

// Simple suggest modal — plugins use this for fuzzy pickers. Minimal version.
export abstract class SuggestModal<T> extends Modal {
  inputEl: HTMLInputElement;
  resultContainerEl: HTMLElement;

  constructor(app: App) {
    super(app);
    this.inputEl = document.createElement('input');
    this.inputEl.type = 'text';
    this.inputEl.placeholder = 'Type to search…';
    this.inputEl.style.cssText = 'width:100%;padding:8px 10px;border:1px solid var(--color-border,#ccc);border-radius:6px;margin-bottom:10px;background:transparent;color:inherit;';
    this.resultContainerEl = document.createElement('div');
    this.resultContainerEl.style.cssText = 'display:flex;flex-direction:column;gap:4px;max-height:50vh;overflow:auto;';
    this.contentEl.appendChild(this.inputEl);
    this.contentEl.appendChild(this.resultContainerEl);
    this.inputEl.addEventListener('input', () => this.refresh());
    this.inputEl.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') this.close();
      if (e.key === 'Enter') {
        const items = this.getSuggestions(this.inputEl.value);
        if (items.length) this.onChooseSuggestion(items[0]!, e);
      }
    });
    queueMicrotask(() => this.inputEl.focus());
  }

  abstract getSuggestions(query: string): T[];
  abstract renderSuggestion(value: T, el: HTMLElement): void;
  abstract onChooseSuggestion(item: T, evt: MouseEvent | KeyboardEvent): void;

  refresh(): void {
    this.resultContainerEl.innerHTML = '';
    const items = this.getSuggestions(this.inputEl.value);
    for (const item of items.slice(0, 100)) {
      const row = document.createElement('div');
      row.style.cssText = 'padding:6px 8px;border-radius:4px;cursor:pointer;';
      row.onmouseenter = () => { row.style.background = 'rgba(127,127,127,0.15)'; };
      row.onmouseleave = () => { row.style.background = ''; };
      row.onclick = (e) => this.onChooseSuggestion(item, e);
      try { this.renderSuggestion(item, row); } catch (e) { console.error(e); }
      this.resultContainerEl.appendChild(row);
    }
  }

  onOpen(): void {
    this.refresh();
  }
}

// FuzzySuggestModal narrows SuggestModal with a string-extracting helper.
export abstract class FuzzySuggestModal<T> extends SuggestModal<T> {
  abstract getItems(): T[];
  abstract getItemText(item: T): string;
  abstract onChooseItem(item: T, evt: MouseEvent | KeyboardEvent): void;

  getSuggestions(query: string): T[] {
    const q = query.trim().toLowerCase();
    const items = this.getItems();
    if (!q) return items;
    return items.filter((it) => this.getItemText(it).toLowerCase().includes(q));
  }
  renderSuggestion(item: T, el: HTMLElement): void {
    el.textContent = this.getItemText(item);
  }
  onChooseSuggestion(item: T, evt: MouseEvent | KeyboardEvent): void {
    this.onChooseItem(item, evt);
  }
}
