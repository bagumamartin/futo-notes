// Embedded editor entry for the native iOS/Android shells.
//
// Mounts the REAL FUTO Notes MarkdownEditor.svelte into a bare HTML page and
// exposes the `window.FutoEditor` JS bridge consumed by the native Swift host
// (WKWebView). See the JS BRIDGE CONTRACT in the spike docs.
//
// The full app already runs under plain chromium for Playwright (no Tauri
// host), so MarkdownEditor's transitive imports detect "not Tauri" and fall
// back to browser behavior. The note universe starts empty; the host feeds it
// via FutoEditor.setNotes, and local images resolve against the base URL the
// host registers via FutoEditor.setImageBaseUrl.

import { mount } from 'svelte';
import '../styles/app.css';
import EmbedToolbar from './EmbedToolbar.svelte';
import {
  BRIDGE_VERSION,
  postToHost,
  type CursorContextMessage,
  type FutoEditorApi,
} from '@futo-notes/editor';
import { getAllNotes } from '../features/notes/notes.svelte';
import { resolveWikilink } from '$shared/note/wikilinks';
import { hasNativeHost, pickImageInBrowser } from './hostBridge';
import { installNativeImagePaste } from './installNativeImagePaste';
import { warmEditorFonts } from './warmEditorFonts';
import {
  createFutoEditorApi,
  type EmbeddedEditorHandle,
  type EmbeddedToolbarHandle,
} from './createFutoEditorApi';
import { createHostContentEcho } from './hostContentEcho';

declare global {
  interface Window {
    FutoEditor?: FutoEditorApi;
  }
}

const post = postToHost;
document.documentElement.dataset.theme = 'light';

const EmbeddedEditor =
  import.meta.env.VITE_TIPTAP_EDITOR === 'true'
    ? (await import('$features/editor/TiptapMarkdownEditor.svelte')).default
    : (await import('$features/editor/MarkdownEditor.svelte')).default;

const hostContentEcho = createHostContentEcho();

const target = document.getElementById('editor');
if (!target) {
  throw new Error('editor-embed: #editor mount point not found');
}

let toolbar: EmbeddedToolbarHandle | null = null;

let nativeToolbar = false;

let lastPostedCursorContext = '';

const editor = mount(EmbeddedEditor, {
  target,
  props: {
    content: '',
    nativeShell: true,
    onchange: (_content: string) => {
      const content = editor.getContent();
      if (hostContentEcho.isEcho(content)) return;
      post({ type: 'change', content });
    },
    onfocuschange: (focused: boolean) => {
      if (!nativeToolbar) toolbar?.setFocused(focused);
      post({ type: 'focus', focused });
    },
    oncursorcontext: (ctx: Omit<CursorContextMessage, 'type'>) => {
      if (!nativeToolbar) toolbar?.setCursorContext(ctx.onListLine);
      const message: CursorContextMessage = { type: 'cursorContext', ...ctx };
      const serialized = JSON.stringify(message);
      if (serialized === lastPostedCursorContext) return;
      lastPostedCursorContext = serialized;
      post(message);
    },
    onopenlink: (title: string, _event: MouseEvent) => {
      const resolved = resolveWikilink(
        title,
        getAllNotes().map((n) => n.id),
      );
      if (resolved !== null) {
        post({ type: 'openNote', id: resolved });
      }
    },
    onopenurl: (url: string) => {
      if (hasNativeHost()) {
        post({ type: 'openUrl', url });
      } else {
        window.open(url, '_blank', 'noopener,noreferrer');
      }
    },
  },
}) as unknown as EmbeddedEditorHandle;

const toolbarTarget = document.createElement('div');
document.body.appendChild(toolbarTarget);
toolbar = mount(EmbedToolbar, {
  target: toolbarTarget,
  props: {
    onexec: (commandId: string) => editor.exec(commandId),
    onpickimage: (source: 'camera' | 'library') => {
      if (hasNativeHost()) {
        post({ type: 'pickImage', source });
      } else {
        pickImageInBrowser(source, (dataUrl) => {
          futoEditor.insertImage(dataUrl);
          editor.focus();
        });
      }
    },
    ondismiss: () => editor.blur(),
  },
}) as unknown as EmbeddedToolbarHandle;

installNativeImagePaste(() => editor.getView());

const futoEditor = createFutoEditorApi({
  editor,
  onHostContentApplied: (content) => {
    hostContentEcho.recordHostContent(content);
  },
  setNativeToolbar: (enabled) => {
    nativeToolbar = enabled;
    document.documentElement.classList.toggle('futo-native', enabled);
    if (enabled) toolbar?.setFocused(false);
  },
});
window.FutoEditor = futoEditor;

warmEditorFonts(() => editor.warmScroll());

(window as unknown as { __scrollDiag?: () => unknown }).__scrollDiag = () => editor.warmScroll();

requestAnimationFrame(() => {
  post({ type: 'ready', version: BRIDGE_VERSION });
});

export {};
