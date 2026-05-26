import type { App } from './app';
import type { Plugin } from './plugin';

// Setting builder — chainable API plugins use to populate a settings tab.
// Real components are vanilla DOM here; FUTO's settings screen mounts the tab's
// containerEl into a slot, so this stays Svelte-free.

type Cb<T> = (value: T) => unknown | Promise<unknown>;

class BaseComponent<TThis, TValue> {
  protected el: HTMLElement;
  protected handler: Cb<TValue> | null = null;
  constructor(el: HTMLElement) { this.el = el; }
  onChange(cb: Cb<TValue>): TThis {
    this.handler = cb;
    return this as unknown as TThis;
  }
}

export class ToggleComponent extends BaseComponent<ToggleComponent, boolean> {
  private value = false;
  private cb: HTMLInputElement;
  constructor(container: HTMLElement) {
    const wrap = document.createElement('label');
    wrap.style.cssText = 'display:inline-flex;align-items:center;cursor:pointer;';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    wrap.appendChild(cb);
    container.appendChild(wrap);
    super(wrap);
    this.cb = cb;
    cb.addEventListener('change', () => {
      this.value = cb.checked;
      this.handler?.(this.value);
    });
  }
  setValue(v: boolean): this { this.value = !!v; this.cb.checked = this.value; return this; }
  getValue(): boolean { return this.value; }
}

export class TextComponent extends BaseComponent<TextComponent, string> {
  private input: HTMLInputElement;
  constructor(container: HTMLElement) {
    const input = document.createElement('input');
    input.type = 'text';
    input.style.cssText = 'padding:6px 8px;border:1px solid var(--color-border,#ccc);border-radius:4px;background:transparent;color:inherit;min-width:200px;';
    container.appendChild(input);
    super(input);
    this.input = input;
    input.addEventListener('input', () => this.handler?.(input.value));
  }
  setValue(v: string): this { this.input.value = v ?? ''; return this; }
  getValue(): string { return this.input.value; }
  setPlaceholder(p: string): this { this.input.placeholder = p; return this; }
}

export class TextAreaComponent extends BaseComponent<TextAreaComponent, string> {
  private input: HTMLTextAreaElement;
  constructor(container: HTMLElement) {
    const input = document.createElement('textarea');
    input.style.cssText = 'padding:6px 8px;border:1px solid var(--color-border,#ccc);border-radius:4px;background:transparent;color:inherit;min-width:260px;min-height:80px;';
    container.appendChild(input);
    super(input);
    this.input = input;
    input.addEventListener('input', () => this.handler?.(input.value));
  }
  setValue(v: string): this { this.input.value = v ?? ''; return this; }
  getValue(): string { return this.input.value; }
  setPlaceholder(p: string): this { this.input.placeholder = p; return this; }
}

export class DropdownComponent extends BaseComponent<DropdownComponent, string> {
  private select: HTMLSelectElement;
  constructor(container: HTMLElement) {
    const select = document.createElement('select');
    select.style.cssText = 'padding:6px 8px;border:1px solid var(--color-border,#ccc);border-radius:4px;background:transparent;color:inherit;';
    container.appendChild(select);
    super(select);
    this.select = select;
    select.addEventListener('change', () => this.handler?.(select.value));
  }
  addOption(value: string, label: string): this {
    const o = document.createElement('option');
    o.value = value; o.textContent = label;
    this.select.appendChild(o);
    return this;
  }
  addOptions(opts: Record<string, string>): this {
    for (const [k, v] of Object.entries(opts)) this.addOption(k, v);
    return this;
  }
  setValue(v: string): this { this.select.value = v; return this; }
  getValue(): string { return this.select.value; }
}

export class ButtonComponent extends BaseComponent<ButtonComponent, void> {
  private button: HTMLButtonElement;
  constructor(container: HTMLElement) {
    const btn = document.createElement('button');
    btn.style.cssText = 'padding:6px 12px;border:1px solid var(--color-border,#ccc);border-radius:4px;background:transparent;color:inherit;cursor:pointer;';
    container.appendChild(btn);
    super(btn);
    this.button = btn;
  }
  setButtonText(text: string): this { this.button.textContent = text; return this; }
  setCta(): this { this.button.style.background = 'var(--color-primary,#F26B1F)'; this.button.style.color = '#fff'; this.button.style.borderColor = 'transparent'; return this; }
  onClick(cb: () => unknown): this { this.button.addEventListener('click', cb); return this; }
}

export class Setting {
  settingEl: HTMLElement;
  infoEl: HTMLElement;
  nameEl: HTMLElement;
  descEl: HTMLElement;
  controlEl: HTMLElement;

  constructor(containerEl: HTMLElement) {
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'setting-item';
    this.settingEl.style.cssText = 'display:flex;align-items:center;justify-content:space-between;gap:16px;padding:10px 0;border-bottom:1px solid var(--color-border,rgba(127,127,127,0.15));';
    this.infoEl = document.createElement('div');
    this.infoEl.style.cssText = 'flex:1;min-width:0;';
    this.nameEl = document.createElement('div');
    this.nameEl.style.cssText = 'font-weight:600;';
    this.descEl = document.createElement('div');
    this.descEl.style.cssText = 'opacity:0.7;font-size:0.9em;margin-top:2px;';
    this.controlEl = document.createElement('div');
    this.controlEl.style.cssText = 'display:flex;align-items:center;gap:8px;flex-shrink:0;';
    this.infoEl.appendChild(this.nameEl);
    this.infoEl.appendChild(this.descEl);
    this.settingEl.appendChild(this.infoEl);
    this.settingEl.appendChild(this.controlEl);
    containerEl.appendChild(this.settingEl);
  }

  setName(name: string | DocumentFragment): this {
    if (typeof name === 'string') this.nameEl.textContent = name;
    else this.nameEl.replaceChildren(name);
    return this;
  }
  setDesc(desc: string | DocumentFragment): this {
    if (typeof desc === 'string') this.descEl.textContent = desc;
    else this.descEl.replaceChildren(desc);
    return this;
  }
  setHeading(): this {
    this.settingEl.style.borderBottom = 'none';
    this.nameEl.style.fontSize = '1.1em';
    this.nameEl.style.marginTop = '12px';
    return this;
  }
  setDisabled(disabled: boolean): this {
    this.settingEl.style.opacity = disabled ? '0.5' : '';
    return this;
  }
  addToggle(cb: (t: ToggleComponent) => unknown): this {
    cb(new ToggleComponent(this.controlEl));
    return this;
  }
  addText(cb: (t: TextComponent) => unknown): this {
    cb(new TextComponent(this.controlEl));
    return this;
  }
  addTextArea(cb: (t: TextAreaComponent) => unknown): this {
    cb(new TextAreaComponent(this.controlEl));
    return this;
  }
  addDropdown(cb: (t: DropdownComponent) => unknown): this {
    cb(new DropdownComponent(this.controlEl));
    return this;
  }
  addButton(cb: (b: ButtonComponent) => unknown): this {
    cb(new ButtonComponent(this.controlEl));
    return this;
  }
  addExtraButton(cb: (b: ButtonComponent) => unknown): this {
    cb(new ButtonComponent(this.controlEl));
    return this;
  }
}

// SettingGroup is an undocumented but commonly-used class in Obsidian's
// API for grouping related settings. Plugins extend it to compose reusable
// setting blocks. v1 surfaces it as a thin Setting-like wrapper.
export class SettingGroup {
  containerEl: HTMLElement;
  settingEl: HTMLElement;
  constructor(containerEl: HTMLElement) {
    this.containerEl = containerEl;
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'setting-group';
    containerEl.appendChild(this.settingEl);
  }
  setName(name: string): this {
    const h = document.createElement('div');
    h.style.cssText = 'font-weight:600;margin:12px 0 6px;';
    h.textContent = name;
    this.settingEl.appendChild(h);
    return this;
  }
  setDesc(desc: string): this {
    const d = document.createElement('div');
    d.style.cssText = 'opacity:0.7;font-size:0.9em;margin-bottom:6px;';
    d.textContent = desc;
    this.settingEl.appendChild(d);
    return this;
  }
}

export abstract class PluginSettingTab {
  app: App;
  plugin: Plugin;
  containerEl: HTMLElement;

  constructor(app: App, plugin: Plugin) {
    this.app = app;
    this.plugin = plugin;
    this.containerEl = document.createElement('div');
  }

  abstract display(): void;
  hide(): void {
    this.containerEl.innerHTML = '';
  }
}
