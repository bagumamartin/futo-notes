<script lang="ts">
  import { onMount } from 'svelte';
  import { Editor } from '@tiptap/core';
  import StarterKit from '@tiptap/starter-kit';
  import { Markdown } from '@tiptap/markdown';
  import TaskList from '@tiptap/extension-task-list';
  import TaskItem from '@tiptap/extension-task-item';
  import Image from '@tiptap/extension-image';
  import { TableKit } from '@tiptap/extension-table';
  import type { SetEditorContentOptions } from './editorContentSync';
  import { TiptapMarkdownAdapter } from './tiptap/tiptapMarkdownAdapter';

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

  type DevelopmentTiptapWindow = typeof window & {
    __tiptapGetEditor?: () => Editor | null;
    __tiptapGetMarkdown?: () => string | undefined;
  };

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
  let editor: Editor | null = $state(null);
  let adapter: TiptapMarkdownAdapter | null = null;
  let loadedContent = '';
  let lastEmittedContent: string | null = null;
  let persistenceError = $state('');

  function cursorIsOnList(current: Editor): boolean {
    const selection = current.state.selection.$from;
    for (let depth = selection.depth; depth > 0; depth -= 1) {
      const type = selection.node(depth).type.name;
      if (type === 'listItem' || type === 'taskItem') return true;
    }
    return false;
  }

  function publishCursorContext(current: Editor): void {
    oncursorcontext?.({ onListLine: cursorIsOnList(current) });
  }

  function serializeCurrent(notify: boolean): string | undefined {
    const result = adapter?.serialize();
    if (!result) return undefined;
    if (!result.ok) {
      persistenceError = result.error.message;
      return result.markdown;
    }

    persistenceError = '';
    if (notify) {
      lastEmittedContent = result.markdown;
      onchange?.(result.markdown);
    }
    return result.markdown;
  }

  function handleLinkClick(event: MouseEvent): boolean {
    const target = event.target as HTMLElement | null;
    const anchor = target?.closest('a');
    const href = anchor?.getAttribute('href');
    if (!href) return false;
    event.preventDefault();
    if (href.startsWith('wikilink:')) {
      onopenlink(decodeURIComponent(href.slice('wikilink:'.length)), event);
    } else {
      onopenurl?.(href);
    }
    return true;
  }

  onMount(() => {
    // These inputs are part of the shared editor contract but the desktop
    // TipTap path owns its own scrolling and is never mounted by native shells.
    void scrollParent;
    void nativeShell;

    const current = new Editor({
      element: container,
      extensions: [
        StarterKit.configure({ link: { openOnClick: false } }),
        TaskList,
        TaskItem.configure({ nested: true }),
        Image,
        TableKit,
        Markdown,
      ],
      content: '',
      editorProps: {
        attributes: {
          class: 'tiptap',
          'data-testid': 'tiptap-editor',
          spellcheck: 'true',
        },
        handleClick: (_view, _position, event) => handleLinkClick(event),
      },
      onUpdate: () => {
        serializeCurrent(true);
      },
      onFocus: () => onfocuschange?.(true),
      onBlur: () => onfocuschange?.(false),
      onSelectionUpdate: ({ editor: selectedEditor }) => publishCursorContext(selectedEditor),
    });
    editor = current;
    adapter = new TiptapMarkdownAdapter(current);
    setContent(content);

    if (!nativeShell) requestAnimationFrame(() => current.commands.focus());

    if (import.meta.env.DEV) {
      const developmentWindow = window as DevelopmentTiptapWindow;
      developmentWindow.__tiptapGetEditor = () => editor;
      developmentWindow.__tiptapGetMarkdown = () => getContent();
    }

    return () => {
      if (import.meta.env.DEV) {
        const developmentWindow = window as DevelopmentTiptapWindow;
        delete developmentWindow.__tiptapGetEditor;
        delete developmentWindow.__tiptapGetMarkdown;
      }
      current.destroy();
      if (editor === current) editor = null;
      adapter = null;
    };
  });

  $effect(() => {
    if (!adapter || content === loadedContent) return;
    if (content === lastEmittedContent) {
      adapter.rebase(content);
      loadedContent = content;
      lastEmittedContent = null;
      return;
    }
    setContent(content, { preserveSelection: true });
  });

  export function setContent(text: string, options: SetEditorContentOptions = {}): void {
    if (!adapter) return;
    adapter.load(text, options.preserveSelection);
    loadedContent = text;
    lastEmittedContent = null;
    persistenceError = '';
  }

  export function getContent(): string | undefined {
    return serializeCurrent(false);
  }

  export function focus(): void {
    editor?.commands.focus();
  }

  export function blur(): void {
    editor?.commands.blur();
  }

  export function hasFocus(): boolean {
    return editor?.view.hasFocus() ?? false;
  }

  export function isComposing(): boolean {
    return editor?.view.composing ?? false;
  }

  export function placeCaretAtEnd(): void {
    const current = editor;
    if (!current) return;
    current.chain().focus().setTextSelection(current.state.doc.content.size).run();
  }

  export function getSelection(): { from: number; to: number } | null {
    if (!editor) return null;
    return { from: editor.state.selection.from, to: editor.state.selection.to };
  }

  export function setSelection(from: number, to: number): void {
    const current = editor;
    if (!current) return;
    const maximum = current.state.doc.content.size;
    current.commands.setTextSelection({
      from: Math.max(1, Math.min(from, maximum)),
      to: Math.max(1, Math.min(to, maximum)),
    });
  }

  export function insertText(text: string): string | undefined {
    editor?.commands.insertContent(text);
    return getContent();
  }

  export function getEditorElement(): HTMLElement | null {
    return editor?.view.dom ?? null;
  }

  export function getView(): null {
    return null;
  }

  export function refreshDecorations(): void {}

  export function warmScroll(): null {
    return null;
  }
</script>

<div class="tiptap-editor" class:persistence-blocked={Boolean(persistenceError)}>
  {#if persistenceError}
    <div class="persistence-error" role="alert">
      {persistenceError}. Undo the edit or use the source editor.
    </div>
  {/if}
  <div bind:this={container}></div>
</div>

<style>
  .tiptap-editor {
    min-height: 100%;
  }

  .persistence-error {
    position: sticky;
    top: 0;
    z-index: 5;
    margin-bottom: 8px;
    border: 1px solid color-mix(in srgb, var(--color-danger) 50%, transparent);
    border-radius: 8px;
    background: color-mix(in srgb, var(--color-danger) 12%, var(--color-bg));
    color: var(--color-danger);
    padding: 8px 10px;
    font-size: 13px;
  }

  :global(.tiptap-editor .tiptap) {
    min-height: 55vh;
    outline: none;
    color: var(--color-text);
    font-family: var(--font-serif);
    font-size: var(--editor-font-size, 17px);
    line-height: 1.55;
    padding-bottom: 30vh;
  }

  :global(.tiptap-editor .tiptap p) {
    margin: 0.65em 0;
  }

  :global(.tiptap-editor .tiptap h1) {
    font-size: 2em;
  }

  :global(.tiptap-editor .tiptap h2) {
    font-size: 1.6em;
  }

  :global(.tiptap-editor .tiptap h3) {
    font-size: 1.35em;
  }

  :global(.tiptap-editor .tiptap blockquote) {
    margin-left: 0;
    border-left: 3px solid var(--color-primary);
    color: var(--color-muted);
    padding-left: 16px;
  }

  :global(.tiptap-editor .tiptap code) {
    border-radius: 5px;
    background: var(--color-surface);
    padding: 0.1em 0.3em;
  }

  :global(.tiptap-editor .tiptap pre) {
    overflow-x: auto;
    border-radius: 8px;
    background: var(--color-surface);
    padding: 14px;
  }

  :global(.tiptap-editor .tiptap pre code) {
    background: none;
    padding: 0;
  }

  :global(.tiptap-editor .tiptap table) {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
  }

  :global(.tiptap-editor .tiptap th),
  :global(.tiptap-editor .tiptap td) {
    position: relative;
    min-width: 80px;
    border: 1px solid var(--color-border);
    padding: 7px 10px;
    vertical-align: top;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList']) {
    list-style: none;
    padding-left: 0;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] li) {
    display: flex;
    gap: 8px;
  }

  :global(.tiptap-editor .tiptap img) {
    max-width: 100%;
  }
</style>
