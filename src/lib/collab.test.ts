import { describe, expect, it } from 'vitest';
import { collabWebsocketBaseUrl, extractCollabKeyFromUrl, normalizeCollabServerUrl } from './collab';

describe('collab helpers', () => {
  it('normalizes configured server urls', () => {
    expect(normalizeCollabServerUrl('https://notes.example.com///')).toBe('https://notes.example.com');
  });

  it('derives websocket urls for self-hosted collab rooms', () => {
    expect(collabWebsocketBaseUrl('http://notes.example.com///')).toBe('ws://notes.example.com/collab/yjs');
    expect(collabWebsocketBaseUrl('https://notes.example.com')).toBe('wss://notes.example.com/collab/yjs');
  });

  it('extracts capability keys from public collab links', () => {
    expect(extractCollabKeyFromUrl('https://notes.example.com/collab/share-id?key=secret')).toBe('secret');
    expect(extractCollabKeyFromUrl('not a url')).toBeNull();
  });
});
