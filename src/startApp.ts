// The app body, split out of main.ts so the entry can await the note-rules
// wasm instantiation before any of this runs (see src/main.ts).
import { mount } from 'svelte';
import App from './App.svelte';
import './styles/app.css';

export function startApp() {
  if (import.meta.env.DEV) {
    document.title = 'FUTO Notes (dev)';
  }

  return mount(App, {
    target: document.getElementById('app')!,
  });
}
