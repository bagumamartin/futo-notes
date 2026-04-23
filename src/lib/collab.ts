import { keymap } from '@codemirror/view';
import type { Extension } from '@codemirror/state';
import { yCollab, yUndoManagerKeymap } from 'y-codemirror.next';
import { WebsocketProvider } from 'y-websocket';
import * as Y from 'yjs';
import { getAppState } from './appState';

export interface CollabState {
  id: string;
  noteId: string;
  title: string;
  content: string;
  version: number;
  updatedAt: string;
  clientId: string | null;
  ydocUpdate: string;
  websocketUrl: string;
}

export interface CollabShare extends CollabState {
  url: string;
  publicToken?: string;
}

export interface CollabEditorBinding {
  initialContent: string;
  extensions: Extension[];
}

interface CollabConfig {
  serverUrl: string;
  token: string;
}

interface OwnerSessionCallbacks {
  onTitleChange: (title: string) => void;
  onStatus: (status: string) => void;
}

export interface OwnerCollabSession {
  readonly shareId: string;
  readonly link: string;
  readonly editor: CollabEditorBinding;
  setTitle: (title: string) => void;
  close: () => void;
}

export function normalizeCollabServerUrl(url: string): string {
  return url.replace(/\/+$/, '');
}

export function collabWebsocketBaseUrl(serverUrl: string): string {
  const url = new URL('/collab/yjs', normalizeCollabServerUrl(serverUrl));
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  return url.toString().replace(/\/$/, '');
}

export function extractCollabKeyFromUrl(url: string): string | null {
  try {
    return new URL(url).searchParams.get('key');
  } catch {
    return null;
  }
}

export function getConfiguredCollabServer(): CollabConfig | null {
  const state = getAppState();
  if (!state.e2eeServerUrl || !state.e2eeAuthToken) return null;
  return {
    serverUrl: normalizeCollabServerUrl(state.e2eeServerUrl),
    token: state.e2eeAuthToken,
  };
}

function clientColor(clientId: number): string {
  const colors = ['#B07D3B', '#2F7D6F', '#B8442A', '#4969A8', '#7B5AA6', '#4D7C2E'];
  return colors[Math.abs(clientId) % colors.length];
}

function applyBase64Update(doc: Y.Doc, update: string): void {
  const binary = atob(update);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i);
  }
  Y.applyUpdate(doc, bytes);
}

async function readJson<T>(res: Response, context: string): Promise<T> {
  if (!res.ok) {
    const body = await res.text().catch(() => '');
    throw new Error(`${context}: HTTP ${res.status}${body ? ` ${body}` : ''}`);
  }
  return await res.json() as T;
}

export async function createCollabShare(input: {
  noteId: string;
  title: string;
  content: string;
  clientId?: string;
}): Promise<CollabShare> {
  const config = getConfiguredCollabServer();
  if (!config) {
    throw new Error('Connect sync before starting collaboration');
  }
  const res = await fetch(`${config.serverUrl}/api/collab/shares`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${config.token}`,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify(input),
  });
  const data = await readJson<{ share: CollabShare }>(res, 'Failed to create collab share');
  return data.share;
}

export function createOwnerCollabSession(
  share: CollabShare,
  callbacks: OwnerSessionCallbacks,
): OwnerCollabSession {
  const config = getConfiguredCollabServer();
  if (!config) {
    throw new Error('Connect sync before starting collaboration');
  }

  const publicToken = share.publicToken ?? extractCollabKeyFromUrl(share.url);
  if (!publicToken) {
    throw new Error('Collab share is missing its public token');
  }

  const doc = new Y.Doc();
  if (share.ydocUpdate) {
    applyBase64Update(doc, share.ydocUpdate);
  } else {
    doc.getText('title').insert(0, share.title || share.noteId || 'Untitled');
    doc.getText('content').insert(0, share.content);
  }

  const ytext = doc.getText('content');
  const ytitle = doc.getText('title');
  const undoManager = new Y.UndoManager(ytext);
  const provider = new WebsocketProvider(
    share.websocketUrl || collabWebsocketBaseUrl(config.serverUrl),
    share.id,
    doc,
    { params: { key: publicToken } },
  );

  const color = clientColor(doc.clientID);
  provider.awareness.setLocalStateField('user', {
    name: 'You',
    color,
    colorLight: `${color}33`,
  });
  provider.on('status', ({ status }: { status: string }) => {
    callbacks.onStatus(status === 'connected'
      ? 'Collab live'
      : status === 'connecting'
        ? 'Connecting collab...'
        : 'Collab reconnecting...');
  });
  provider.on('sync', (synced: boolean) => {
    if (synced) callbacks.onStatus('Collab live');
  });

  const titleObserver = (): void => {
    callbacks.onTitleChange(ytitle.toString() || 'Untitled');
  };
  ytitle.observe(titleObserver);

  return {
    get shareId() { return share.id; },
    get link() { return share.url; },
    editor: {
      initialContent: ytext.toString(),
      extensions: [
        yCollab(ytext, provider.awareness, { undoManager }),
        keymap.of(yUndoManagerKeymap),
      ],
    },
    setTitle(title: string): void {
      const next = title.trim() || 'Untitled';
      if (ytitle.toString() === next) return;
      doc.transact(() => {
        ytitle.delete(0, ytitle.length);
        ytitle.insert(0, next);
      });
    },
    close(): void {
      ytitle.unobserve(titleObserver);
      provider.awareness.setLocalState(null);
      provider.disconnect();
      doc.destroy();
    },
  };
}
