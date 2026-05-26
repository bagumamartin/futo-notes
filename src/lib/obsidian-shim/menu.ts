// Obsidian's Menu — popup with items. v1 implements a vanilla DOM popup.

export class MenuItem {
  private el: HTMLElement;
  private cb: (() => unknown) | null = null;

  constructor(el: HTMLElement) {
    this.el = el;
  }
  setTitle(title: string): this { this.el.textContent = title; return this; }
  setIcon(_iconId: string): this { return this; }
  setChecked(checked: boolean): this {
    this.el.style.fontWeight = checked ? '600' : '';
    return this;
  }
  setDisabled(disabled: boolean): this {
    this.el.style.opacity = disabled ? '0.5' : '';
    this.el.style.pointerEvents = disabled ? 'none' : '';
    return this;
  }
  onClick(cb: () => unknown): this {
    this.cb = cb;
    this.el.addEventListener('click', () => this.cb?.());
    return this;
  }
}

export class Menu {
  private items: MenuItem[] = [];
  private root: HTMLElement;

  constructor() {
    this.root = document.createElement('div');
    this.root.className = 'obsidian-shim-menu';
    this.root.style.cssText = 'position:fixed;z-index:10000;background:var(--color-bg,#fff);color:var(--color-text,#111);border:1px solid var(--color-border,rgba(127,127,127,0.25));border-radius:6px;padding:4px;box-shadow:0 12px 36px rgba(0,0,0,0.25);min-width:160px;';
  }

  addItem(cb: (item: MenuItem) => unknown): this {
    const itemEl = document.createElement('div');
    itemEl.style.cssText = 'padding:6px 10px;border-radius:4px;cursor:pointer;';
    itemEl.addEventListener('mouseenter', () => { itemEl.style.background = 'rgba(127,127,127,0.15)'; });
    itemEl.addEventListener('mouseleave', () => { itemEl.style.background = ''; });
    itemEl.addEventListener('click', () => this.hide());
    const item = new MenuItem(itemEl);
    cb(item);
    this.root.appendChild(itemEl);
    this.items.push(item);
    return this;
  }
  addSeparator(): this {
    const sep = document.createElement('div');
    sep.style.cssText = 'height:1px;background:var(--color-border,rgba(127,127,127,0.25));margin:4px 0;';
    this.root.appendChild(sep);
    return this;
  }

  showAtPosition(pos: { x: number; y: number }): this {
    this.root.style.left = `${pos.x}px`;
    this.root.style.top = `${pos.y}px`;
    document.body.appendChild(this.root);
    const dismiss = (e: MouseEvent) => {
      if (!this.root.contains(e.target as Node)) {
        this.hide();
        document.removeEventListener('mousedown', dismiss);
      }
    };
    setTimeout(() => document.addEventListener('mousedown', dismiss), 0);
    return this;
  }
  showAtMouseEvent(e: MouseEvent): this {
    return this.showAtPosition({ x: e.clientX, y: e.clientY });
  }
  hide(): this {
    this.root.remove();
    return this;
  }
}
