import type { EditorView } from '@codemirror/view';
import { EditorSelection } from '@codemirror/state';

// `Editor` is Obsidian's API contract; we facade it over CM6.
// One Editor instance per active EditorView. The active view lookup is set
// by MarkdownEditor.svelte when the editor mounts.

export interface EditorPosition { line: number; ch: number }
export interface EditorRange { from: EditorPosition; to: EditorPosition }

// Persisted on globalThis so HMR module duplication doesn't fragment the
// "currently-active view" reference. MarkdownEditor.svelte's import may
// resolve to a different module instance than the plugin's, so a plain
// module-level variable does not survive.
type GlobalSlot = { __futoActiveEditorView?: EditorView | null };
const globalSlot = globalThis as unknown as GlobalSlot;

/** Called by MarkdownEditor.svelte on mount/destroy. */
export function setActiveEditorView(view: EditorView | null): void {
  globalSlot.__futoActiveEditorView = view;
}

export function getActiveEditorView(): EditorView | null {
  return globalSlot.__futoActiveEditorView ?? null;
}

export class Editor {
  private view: EditorView | null;
  /** Obsidian-convention escape hatch — many plugins read `editor.cm` to
   *  reach the underlying CodeMirror EditorView. Outliner, Templater, etc. */
  cm: EditorView | null;

  constructor(view?: EditorView | null) {
    this.view = view ?? getActiveEditorView();
    this.cm = this.view;
  }

  private get v(): EditorView {
    if (!this.view) throw new Error('Editor: no active CM6 view');
    return this.view;
  }

  listSelections(): Array<{ anchor: EditorPosition; head: EditorPosition }> {
    return this.v.state.selection.ranges.map((r) => ({
      anchor: this.offsetToPos(r.anchor),
      head: this.offsetToPos(r.head),
    }));
  }

  setSelections(sels: Array<{ anchor: EditorPosition; head: EditorPosition }>): void {
    if (sels.length === 0) return;
    const ranges = sels.map((s) => EditorSelection.range(this.posToOffset(s.anchor), this.posToOffset(s.head)));
    this.v.dispatch({ selection: EditorSelection.create(ranges) });
  }

  getValue(): string {
    return this.v.state.doc.toString();
  }

  setValue(value: string): void {
    const doc = this.v.state.doc;
    this.v.dispatch({ changes: { from: 0, to: doc.length, insert: value } });
  }

  getDoc(): this {
    return this;
  }

  getLine(line: number): string {
    return this.v.state.doc.line(line + 1).text;
  }

  setLine(line: number, text: string): void {
    const l = this.v.state.doc.line(line + 1);
    this.v.dispatch({ changes: { from: l.from, to: l.to, insert: text } });
  }

  lineCount(): number {
    return this.v.state.doc.lines;
  }

  lastLine(): number {
    return this.lineCount() - 1;
  }

  getRange(from: EditorPosition, to: EditorPosition): string {
    const a = this.posToOffset(from);
    const b = this.posToOffset(to);
    return this.v.state.doc.sliceString(a, b);
  }

  replaceRange(replacement: string, from: EditorPosition, to?: EditorPosition): void {
    const a = this.posToOffset(from);
    const b = to ? this.posToOffset(to) : a;
    this.v.dispatch({ changes: { from: a, to: b, insert: replacement } });
  }

  replaceSelection(replacement: string): void {
    this.v.dispatch(this.v.state.replaceSelection(replacement));
  }

  getSelection(): string {
    return this.v.state.sliceDoc(this.v.state.selection.main.from, this.v.state.selection.main.to);
  }

  somethingSelected(): boolean {
    return !this.v.state.selection.main.empty;
  }

  getCursor(_string?: 'from' | 'to' | 'head' | 'anchor'): EditorPosition {
    const head = this.v.state.selection.main.head;
    return this.offsetToPos(head);
  }

  setCursor(pos: EditorPosition | number): void {
    const offset = typeof pos === 'number' ? pos : this.posToOffset(pos);
    this.v.dispatch({ selection: EditorSelection.cursor(offset) });
  }

  setSelection(anchor: EditorPosition, head?: EditorPosition): void {
    const a = this.posToOffset(anchor);
    const h = head ? this.posToOffset(head) : a;
    this.v.dispatch({ selection: EditorSelection.range(a, h) });
  }

  focus(): void {
    this.v.focus();
  }

  blur(): void {
    this.v.contentDOM.blur();
  }

  hasFocus(): boolean {
    return this.v.hasFocus;
  }

  posToOffset(pos: EditorPosition): number {
    // CM6 lines are 1-indexed, Obsidian's are 0-indexed.
    const line = this.v.state.doc.line(Math.min(pos.line + 1, this.v.state.doc.lines));
    return line.from + Math.min(pos.ch, line.length);
  }

  offsetToPos(offset: number): EditorPosition {
    const line = this.v.state.doc.lineAt(offset);
    return { line: line.number - 1, ch: offset - line.from };
  }

  transaction(tx: { changes?: Array<{ from: EditorPosition; to?: EditorPosition; text: string }>; selection?: { from: EditorPosition; to: EditorPosition } }): void {
    const changes = (tx.changes ?? []).map((c) => ({
      from: this.posToOffset(c.from),
      to: c.to ? this.posToOffset(c.to) : this.posToOffset(c.from),
      insert: c.text,
    }));
    const selection = tx.selection
      ? EditorSelection.range(this.posToOffset(tx.selection.from), this.posToOffset(tx.selection.to))
      : undefined;
    this.v.dispatch({ changes, selection });
  }

  refresh(): void {
    /* CM6 redraws automatically */
  }

  scrollIntoView(_range: EditorRange | EditorPosition, _center?: boolean): void {
    /* simple stub; could call EditorView.scrollIntoView later */
  }
}
