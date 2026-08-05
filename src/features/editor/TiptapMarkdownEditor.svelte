<script lang="ts">
  import { onMount } from 'svelte';
  import { Editor } from '@tiptap/core';
  import type { SetEditorContentOptions } from './editorContentSync';
  import { TiptapMarkdownAdapter } from './tiptap/tiptapMarkdownAdapter';
  import { tiptapMarkdownExtensions } from './tiptap/extensions';
  import {
    clearRecoveryDraftDurably,
    loadRecoveryDraft,
    loadRecoveryDraftDurably,
    moveRecoveryDraftDurably,
    saveRecoveryDraftDurably,
    type RecoveryWriteResult,
    type TiptapRecoveryDraft,
  } from './tiptap/recoveryDraft';
  import { insertMarkdownPaste } from './tiptap/paste';
  import { runTiptapToolbarCommand } from './tiptap/toolbar';
  import { setTiptapImageBaseUrl } from './tiptap/VaultImage';
  import { postToHost } from '@futo-notes/editor';
  import { getFS, isTauri } from '$lib/platform';
  import {
    extFromMime,
    getImageFile,
    looksLikeImagePaste,
    pasteNativeClipboardImage,
  } from './imageClipboard';

  interface Props {
    content?: string;
    onchange?: (content: string) => void;
    onfocuschange?: (focused: boolean) => void;
    oncursorcontext?: (ctx: {
      onListLine: boolean;
      activeFormats: {
        bold: boolean;
        italic: boolean;
        strikethrough: boolean;
      };
    }) => void;
    scrollParent?: HTMLElement | null;
    nativeShell?: boolean;
    recoveryId?: string;
    onopenlink: (title: string, event: MouseEvent) => void;
    onopenurl?: (url: string) => void;
  }

  type DevelopmentTiptapWindow = typeof window & {
    __tiptapGetEditor?: () => Editor | null;
    __tiptapGetMarkdown?: () => string | undefined;
    __tiptapGetLoadStats?: () => TiptapMarkdownAdapter['lastLoadStats'] | undefined;
    __tiptapWaitForRecovery?: () => Promise<RecoveryWriteResult>;
  };

  let {
    content = '',
    onchange,
    onfocuschange,
    oncursorcontext,
    scrollParent = null,
    nativeShell = false,
    recoveryId = '',
    onopenlink,
    onopenurl,
  }: Props = $props();

  let container: HTMLDivElement;
  let editor: Editor | null = $state(null);
  let adapter: TiptapMarkdownAdapter | null = null;
  let loadedContent = '';
  const emittedContents = new Set<string>();
  let persistenceError = $state('');
  let unsafeDraft = $state(false);
  let recoveredDraft = $state(false);
  let recoveryStorageError = $state('');
  let sourceMode = $state(false);
  let sourceText = $state('');
  let sourceBaseline = $state('');
  let sourceLineEnding: '\n' | '\r\n' = '\n';
  let linkEditorOpen = $state(false);
  let linkUrl = $state('');
  let imageEditorOpen = $state(false);
  let imageUrl = $state('');
  let imageAlt = $state('');
  let editorRevision = $state(0);
  let recoveryLoadGeneration = 0;
  let pendingRecoveryWrite: Promise<RecoveryWriteResult> = Promise.resolve({ ok: true });

  function cursorIsOnList(current: Editor): boolean {
    const selection = current.state.selection.$from;
    for (let depth = selection.depth; depth > 0; depth -= 1) {
      const type = selection.node(depth).type.name;
      if (type === 'listItem' || type === 'taskItem') return true;
    }
    return false;
  }

  function publishCursorContext(current: Editor, refreshLocalToolbar = true): void {
    if (refreshLocalToolbar) editorRevision += 1;
    oncursorcontext?.({
      onListLine: cursorIsOnList(current),
      activeFormats: {
        bold: current.isActive('bold'),
        italic: current.isActive('italic'),
        strikethrough: current.isActive('strike'),
      },
    });
  }

  function isActive(name: string): boolean {
    void editorRevision;
    return editor?.isActive(name) ?? false;
  }

  function recordEmittedContent(markdown: string): void {
    emittedContents.add(markdown);
    if (emittedContents.size <= 64) return;
    const oldest = emittedContents.values().next().value;
    if (oldest !== undefined) emittedContents.delete(oldest);
  }

  function serializeCurrent(notify: boolean): string | undefined {
    if (sourceMode) return sourceText;
    const currentAdapter = adapter;
    if (!currentAdapter) return undefined;
    const recoverySource = currentAdapter.safeSource;
    const result = currentAdapter.serialize();
    if (!result) return undefined;
    if (!result.ok) {
      persistenceError = result.error.message;
      unsafeDraft = true;
      const draft: TiptapRecoveryDraft = {
        noteId: recoveryId,
        source: result.markdown,
        document: currentAdapter.recoveryDocument,
        plainText: currentAdapter.recoveryText,
        updatedAt: Date.now(),
      };
      pendingRecoveryWrite = saveRecoveryDraftDurably(
        localStorage,
        globalThis.indexedDB,
        draft,
        isTauri ? getFS() : undefined,
      ).then((writeResult) => {
        recoveryStorageError = writeResult.ok
          ? ''
          : 'This recovery draft could not be stored on this device. Keep the app open and use Markdown source mode to save it.';
        return writeResult;
      });
      return result.markdown;
    }

    if (unsafeDraft) {
      void clearRecoveryDraftDurably(
        localStorage,
        globalThis.indexedDB,
        recoveryId,
        recoverySource,
        isTauri ? getFS() : undefined,
      );
    }
    persistenceError = '';
    recoveryStorageError = '';
    unsafeDraft = false;
    recoveredDraft = false;
    if (notify) {
      recordEmittedContent(result.markdown);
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

  function openLinkEditor(): void {
    const current = editor;
    if (!current) return;
    linkUrl = String(current.getAttributes('link').href ?? '');
    linkEditorOpen = true;
    imageEditorOpen = false;
  }

  function applyLink(): void {
    const current = editor;
    if (!current) return;
    const url = linkUrl.trim();
    if (url) current.chain().focus().extendMarkRange('link').setLink({ href: url }).run();
    else current.chain().focus().extendMarkRange('link').unsetLink().run();
    linkEditorOpen = false;
  }

  function applyImageUrl(): void {
    const current = editor;
    const source = imageUrl.trim();
    if (!current || !source) return;
    current
      .chain()
      .focus()
      .setTextSelection(current.state.selection.to)
      .setImage({ src: source, alt: imageAlt.trim() })
      .run();
    imageEditorOpen = false;
    imageUrl = '';
    imageAlt = '';
  }

  async function insertImageFromFile(): Promise<void> {
    const current = editor;
    const fs = getFS();
    const sourcePath = await fs.pickImage?.();
    if (!current || !sourcePath) return;
    const filename = await fs.saveImage(sourcePath);
    current
      .chain()
      .focus()
      .setTextSelection(current.state.selection.to)
      .setImage({ src: filename })
      .run();
  }

  async function insertPastedImage(file: File): Promise<void> {
    const current = editor;
    const save = getFS().saveImageBytes;
    if (!current || !save) return;
    const filename = await save(await file.arrayBuffer(), extFromMime(file.type));
    insertStoredImage(current, filename, file.name);
  }

  function sendPastedImageToNativeHost(file: File): void {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result !== 'string') return;
      const comma = reader.result.indexOf(',');
      const data = comma >= 0 ? reader.result.slice(comma + 1) : reader.result;
      postToHost({ type: 'saveImageData', data, ext: extFromMime(file.type) });
    };
    reader.readAsDataURL(file);
  }

  function insertStoredImage(current: Editor, filename: string, alt = ''): void {
    current
      .chain()
      .focus()
      .setTextSelection(current.state.selection.to)
      .setImage({ src: filename, alt })
      .run();
  }

  async function insertNativeClipboardImage(): Promise<void> {
    const current = editor;
    if (!current) return;
    insertStoredImage(current, await pasteNativeClipboardImage());
  }

  function enterSourceMode(): void {
    const markdown = serializeCurrent(false);
    if (markdown === undefined) return;
    sourceText = markdown;
    sourceBaseline = markdown;
    sourceLineEnding = markdown.includes('\r\n') ? '\r\n' : '\n';
    sourceMode = true;
    linkEditorOpen = false;
    imageEditorOpen = false;
  }

  function handleSourceInput(event: Event): void {
    const value = (event.currentTarget as HTMLTextAreaElement).value;
    const normalized = value.replace(/\r\n?/g, '\n');
    sourceText = sourceLineEnding === '\r\n' ? normalized.replace(/\n/g, '\r\n') : normalized;
    loadedContent = sourceText;
    recordEmittedContent(sourceText);
    onchange?.(sourceText);
  }

  function useSourceVersion(): void {
    const currentAdapter = adapter;
    if (!currentAdapter) return;
    void clearRecoveryDraftDurably(
      localStorage,
      globalThis.indexedDB,
      recoveryId,
      sourceBaseline,
      isTauri ? getFS() : undefined,
    );
    sourceMode = false;
    currentAdapter.load(sourceText, true);
    loadedContent = sourceText;
    persistenceError = '';
    unsafeDraft = false;
    recoveredDraft = false;
    requestAnimationFrame(() => editor?.commands.focus());
  }

  function returnToRecoveredRichDraft(): void {
    if (sourceText !== sourceBaseline) return;
    sourceMode = false;
    requestAnimationFrame(() => editor?.commands.focus());
  }

  onMount(() => {
    // These inputs are part of the shared editor contract but the desktop
    // TipTap path owns its own scrolling and is never mounted by native shells.
    void scrollParent;
    void nativeShell;

    const current = new Editor({
      element: container,
      extensions: tiptapMarkdownExtensions(),
      content: '',
      editorProps: {
        attributes: {
          class: 'tiptap',
          'data-testid': 'tiptap-editor',
          autocorrect: 'on',
          autocapitalize: 'sentences',
          spellcheck: 'true',
          enterkeyhint: 'return',
        },
        handleClick: (_view, _position, event) => handleLinkClick(event),
        handlePaste: (_view, event): boolean => {
          const clipboard = event.clipboardData;
          const image = clipboard ? getImageFile(clipboard) : null;
          if (image) {
            if (nativeShell) {
              sendPastedImageToNativeHost(image);
            } else {
              void insertPastedImage(image).catch((error) => {
                console.error('TipTap image paste failed:', error);
              });
            }
            return true;
          }
          if (clipboard && nativeShell && looksLikeImagePaste(clipboard)) {
            postToHost({ type: 'pasteClipboardImage' });
            return true;
          }
          if (clipboard && isTauri && looksLikeImagePaste(clipboard)) {
            void insertNativeClipboardImage().catch((error) => {
              console.error('TipTap native clipboard image paste failed:', error);
            });
            return true;
          }
          const markdown = clipboard?.getData('text/plain');
          const activeEditor = editor;
          if (!markdown || !activeEditor) return false;
          return insertMarkdownPaste(activeEditor, markdown);
        },
      },
      onUpdate: () => {
        editorRevision += 1;
        serializeCurrent(true);
      },
      onFocus: () => onfocuschange?.(true),
      onBlur: () => onfocuschange?.(false),
      onSelectionUpdate: ({ editor: selectedEditor }) => publishCursorContext(selectedEditor),
    });
    editor = current;
    adapter = new TiptapMarkdownAdapter(current);
    setContent(content);

    const protectUnsafeDraft = (event: BeforeUnloadEvent) => {
      if (!unsafeDraft) return;
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', protectUnsafeDraft);

    if (!nativeShell) requestAnimationFrame(() => current.commands.focus());

    if (import.meta.env.DEV) {
      const developmentWindow = window as DevelopmentTiptapWindow;
      developmentWindow.__tiptapGetEditor = () => editor;
      developmentWindow.__tiptapGetMarkdown = () => getContent();
      developmentWindow.__tiptapGetLoadStats = () => adapter?.lastLoadStats;
      developmentWindow.__tiptapWaitForRecovery = () => pendingRecoveryWrite;
    }

    return () => {
      if (import.meta.env.DEV) {
        const developmentWindow = window as DevelopmentTiptapWindow;
        delete developmentWindow.__tiptapGetEditor;
        delete developmentWindow.__tiptapGetMarkdown;
        delete developmentWindow.__tiptapGetLoadStats;
        delete developmentWindow.__tiptapWaitForRecovery;
      }
      current.destroy();
      window.removeEventListener('beforeunload', protectUnsafeDraft);
      if (editor === current) editor = null;
      adapter = null;
    };
  });

  $effect(() => {
    if (!adapter || content === loadedContent) return;
    if (sourceMode) {
      sourceText = content;
      loadedContent = content;
      if (!emittedContents.delete(content)) sourceBaseline = content;
      return;
    }
    if (emittedContents.delete(content)) {
      loadedContent = content;
      return;
    }
    setContent(content, { preserveSelection: true });
  });

  export function setContent(text: string, options: SetEditorContentOptions = {}): void {
    if (!adapter) return;
    adapter.load(text, options.preserveSelection);
    loadedContent = text;
    emittedContents.clear();
    persistenceError = '';
    unsafeDraft = false;
    recoveredDraft = false;
    recoveryStorageError = '';
    sourceMode = false;
    const loadGeneration = ++recoveryLoadGeneration;

    const recovery = loadRecoveryDraft(localStorage, recoveryId, text);
    if (recovery) {
      restoreRecovery(recovery);
      return;
    }

    void loadRecoveryDraftDurably(
      localStorage,
      globalThis.indexedDB,
      recoveryId,
      text,
      isTauri ? getFS() : undefined,
    ).then((durableRecovery) => {
      if (
        !durableRecovery ||
        loadGeneration !== recoveryLoadGeneration ||
        loadedContent !== text ||
        recoveryId !== durableRecovery.noteId
      ) {
        return;
      }
      restoreRecovery(durableRecovery);
    });
  }

  function restoreRecovery(recovery: TiptapRecoveryDraft): void {
    const currentAdapter = adapter;
    if (!currentAdapter) return;
    currentAdapter.restoreRecoveryDocument(recovery.document);
    const result = currentAdapter.serialize();
    if (!result.ok) {
      persistenceError = result.error.message;
      unsafeDraft = true;
      recoveredDraft = true;
    } else {
      void clearRecoveryDraftDurably(
        localStorage,
        globalThis.indexedDB,
        recovery.noteId,
        recovery.source,
        isTauri ? getFS() : undefined,
      );
    }
  }

  export function getContent(): string | undefined {
    return serializeCurrent(false);
  }

  export function focus(): void {
    if (sourceMode) {
      document.querySelector<HTMLTextAreaElement>('.tiptap-source')?.focus();
    } else {
      editor?.commands.focus();
    }
  }

  export function blur(): void {
    editor?.commands.blur();
    document.querySelector<HTMLTextAreaElement>('.tiptap-source')?.blur();
  }

  export function exec(commandId: string): void {
    const current = editor;
    if (!current) return;
    runTiptapToolbarCommand(current, commandId, openLinkEditor);
    publishCursorContext(current, false);
  }

  export function insertImage(filename: string): void {
    const current = editor;
    if (!current) return;
    insertStoredImage(current, filename);
  }

  export function setImageBaseUrl(base: string): void {
    setTiptapImageBaseUrl(base);
  }

  export function setRecoveryId(noteId: string): void {
    recoveryId = noteId;
  }

  export function moveRecoveryDraft(previousNoteId: string, nextNoteId: string): void {
    const currentAdapter = adapter;
    if (
      !currentAdapter ||
      !unsafeDraft ||
      !previousNoteId ||
      !nextNoteId ||
      previousNoteId === nextNoteId
    ) {
      return;
    }
    const source = currentAdapter.safeSource;
    pendingRecoveryWrite = pendingRecoveryWrite.then(async () => {
      const result = await moveRecoveryDraftDurably(
        localStorage,
        globalThis.indexedDB,
        previousNoteId,
        nextNoteId,
        source,
        isTauri ? getFS() : undefined,
      );
      if (result.ok) {
        if (recoveryId === previousNoteId) recoveryId = nextNoteId;
      } else {
        recoveryStorageError =
          'This recovery draft could not follow the renamed note. Keep the app open and use Markdown source mode to save it.';
      }
      return result;
    });
  }

  export function hasFocus(): boolean {
    return sourceMode
      ? document.activeElement?.classList.contains('tiptap-source') === true
      : (editor?.view.hasFocus() ?? false);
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
    if (sourceMode) {
      const source = document.querySelector<HTMLTextAreaElement>('.tiptap-source');
      if (!source) return sourceText;
      const start = source.selectionStart;
      const end = source.selectionEnd;
      sourceText = `${sourceText.slice(0, start)}${text}${sourceText.slice(end)}`;
      loadedContent = sourceText;
      recordEmittedContent(sourceText);
      onchange?.(sourceText);
      return sourceText;
    }
    if (editor) insertMarkdownPaste(editor, text);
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
  {#if !nativeShell || sourceMode}
    <div
      class="tiptap-toolbar"
      role="toolbar"
      tabindex="0"
      aria-label="Rich text formatting"
      onpointerdown={(event) => {
        if ((event.target as HTMLElement).closest('button')) event.preventDefault();
      }}
    >
      {#if sourceMode}
        <button type="button" onclick={useSourceVersion}>Use rich editor</button>
        {#if unsafeDraft && sourceText === sourceBaseline}
          <button type="button" onclick={returnToRecoveredRichDraft}
            >Return to recovered draft</button
          >
        {/if}
      {:else}
        <button
          type="button"
          aria-label="Bold"
          aria-pressed={isActive('bold')}
          onclick={() => exec('bold')}><strong>B</strong></button
        >
        <button
          type="button"
          aria-label="Italic"
          aria-pressed={isActive('italic')}
          onclick={() => exec('italic')}><em>I</em></button
        >
        <button
          type="button"
          aria-label="Strikethrough"
          aria-pressed={isActive('strike')}
          onclick={() => exec('strikethrough')}><s>S</s></button
        >
        <button
          type="button"
          aria-label="Inline code"
          aria-pressed={isActive('code')}
          onclick={() => editor?.chain().focus().toggleCode().run()}>&lt;/&gt;</button
        >
        <button type="button" aria-label="Link" onclick={() => exec('link')}>Link</button>
        <button
          type="button"
          aria-label="Task list"
          aria-pressed={isActive('taskList')}
          onclick={() => editor?.chain().focus().toggleTaskList().run()}>Tasks</button
        >
        <button
          type="button"
          aria-label="Insert table"
          onclick={() =>
            editor?.chain().focus().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run()}
          >Table</button
        >
        <button
          type="button"
          aria-label="Insert image from file"
          onclick={() => void insertImageFromFile()}>Image file</button
        >
        <button
          type="button"
          aria-label="Insert image URL"
          onclick={() => {
            imageEditorOpen = !imageEditorOpen;
            linkEditorOpen = false;
          }}>Image URL</button
        >
        <button type="button" aria-label="Edit Markdown source" onclick={enterSourceMode}
          >Markdown</button
        >
      {/if}
    </div>
  {/if}

  {#if linkEditorOpen && !sourceMode}
    <form
      class="tiptap-inline-form"
      aria-label="Edit link"
      onsubmit={(event) => {
        event.preventDefault();
        applyLink();
      }}
    >
      <input aria-label="Link URL" placeholder="https://…" bind:value={linkUrl} />
      <button type="submit">Apply</button>
      <button
        type="button"
        onclick={() => {
          linkUrl = '';
          applyLink();
        }}>Remove</button
      >
    </form>
  {/if}

  {#if imageEditorOpen && !sourceMode}
    <form
      class="tiptap-inline-form"
      aria-label="Insert image URL"
      onsubmit={(event) => {
        event.preventDefault();
        applyImageUrl();
      }}
    >
      <input aria-label="Image URL" placeholder="https://…/image.png" bind:value={imageUrl} />
      <input aria-label="Image alt text" placeholder="Alt text" bind:value={imageAlt} />
      <button type="submit">Insert</button>
    </form>
  {/if}

  {#if persistenceError || recoveryStorageError}
    <div class="persistence-error" role="alert">
      {#if recoveryStorageError}
        {recoveryStorageError}
      {:else if recoveredDraft}
        Recovered an unsaved rich-text draft. It remains stored on this device until you undo it or
        choose a source version.
      {:else}
        {persistenceError}. This draft is stored on this device and will be restored if you leave or
        close the app.
      {/if}
      <button type="button" onclick={enterSourceMode}>Edit Markdown source</button>
    </div>
  {/if}
  {#if sourceMode}
    <div class="source-mode-notice">
      {#if unsafeDraft}
        The recovered rich draft is still available. Source edits save directly and become
        authoritative when you return to the rich editor.
      {:else}
        Source mode edits the exact Markdown stored in the note.
      {/if}
    </div>
    <textarea
      class="tiptap-source"
      data-testid="tiptap-source-editor"
      aria-label="Markdown source"
      value={sourceText}
      oninput={handleSourceInput}
      onfocus={() => onfocuschange?.(true)}
      onblur={() => onfocuschange?.(false)}
      spellcheck="false"></textarea>
  {/if}
  <div class:rich-editor-hidden={sourceMode} bind:this={container}></div>
  {#if !sourceMode && isActive('table')}
    <div class="tiptap-table-tools" role="toolbar" tabindex="0" aria-label="Table actions">
      <button type="button" onclick={() => editor?.chain().focus().addRowAfter().run()}
        >Add row</button
      >
      <button type="button" onclick={() => editor?.chain().focus().deleteRow().run()}
        >Delete row</button
      >
      <button type="button" onclick={() => editor?.chain().focus().addColumnAfter().run()}
        >Add column</button
      >
      <button type="button" onclick={() => editor?.chain().focus().deleteColumn().run()}
        >Delete column</button
      >
      <button type="button" onclick={() => editor?.chain().focus().deleteTable().run()}
        >Delete table</button
      >
    </div>
  {/if}
</div>

<style>
  .tiptap-editor {
    min-height: 100%;
  }

  .rich-editor-hidden {
    display: none;
  }

  .tiptap-toolbar,
  .tiptap-table-tools,
  .tiptap-inline-form {
    display: flex;
    position: sticky;
    z-index: 4;
    top: 0;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    background: color-mix(in srgb, var(--color-bg) 94%, transparent);
    padding: 5px;
  }

  .tiptap-toolbar button,
  .tiptap-table-tools button,
  .tiptap-inline-form button,
  .persistence-error button {
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--color-text);
    padding: 5px 8px;
    font-size: 12px;
  }

  .tiptap-toolbar button:hover,
  .tiptap-toolbar button[aria-pressed='true'],
  .tiptap-table-tools button:hover,
  .tiptap-inline-form button:hover {
    background: var(--color-surface);
  }

  .tiptap-inline-form {
    position: relative;
    margin-top: 6px;
  }

  .tiptap-inline-form input {
    min-width: 180px;
    border: 1px solid var(--color-border);
    border-radius: 6px;
    background: var(--color-bg);
    color: var(--color-text);
    padding: 6px 8px;
  }

  .tiptap-table-tools {
    top: 38px;
    margin-top: 8px;
  }

  .source-mode-notice {
    margin: 8px 0;
    color: var(--color-muted);
    font-size: 12px;
  }

  .tiptap-source {
    width: 100%;
    min-height: 65vh;
    resize: vertical;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    outline: none;
    background: var(--color-bg);
    color: var(--color-text);
    padding: 14px;
    font-family: var(--font-mono);
    font-size: 14px;
    line-height: 1.55;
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

  .persistence-error button {
    margin-left: 8px;
    background: color-mix(in srgb, var(--color-danger) 15%, transparent);
    color: var(--color-danger);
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

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li) {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    margin: 0.65em 0;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li > label) {
    display: flex;
    flex: 0 0 auto;
    align-items: center;
    justify-content: center;
    height: 1.55em;
    user-select: none;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li > label input[type='checkbox']) {
    width: 18px;
    height: 18px;
    margin: 0;
    accent-color: var(--color-primary);
    cursor: pointer;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li > div) {
    flex: 1 1 auto;
    min-width: 0;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li > div > p:first-child) {
    margin-top: 0;
  }

  :global(.tiptap-editor .tiptap ul[data-type='taskList'] > li > div > p:last-child) {
    margin-bottom: 0;
  }

  :global(.tiptap-editor .tiptap img) {
    max-width: 100%;
  }

  :global(.tiptap-editor .tiptap-wikilink) {
    color: var(--color-primary);
    text-decoration: underline;
    text-decoration-color: color-mix(in srgb, var(--color-primary) 40%, transparent);
    text-underline-offset: 2px;
  }

  :global(.tiptap-editor .tiptap-empty-link) {
    display: inline-flex;
    width: 1.2em;
    height: 1.2em;
    align-items: center;
    justify-content: center;
    border-radius: 999px;
    background: var(--color-surface);
    color: var(--color-primary);
    font-size: 0.75em;
  }
</style>
