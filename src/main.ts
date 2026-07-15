import { mount } from 'svelte';
import { installGlobalHandlers } from '$lib/crashHandler';
import App from './App.svelte';
import './styles/app.css';

installGlobalHandlers();

if (import.meta.env.VITE_WHATS_A_MARKDOWN === 'true') {
  document.title = "What's a Markdown?";
  document.documentElement.dataset.editorExperiment = 'whats-a-markdown';
} else if (import.meta.env.DEV) {
  document.title = 'FUTO Notes (dev)';
}

const app = mount(App, {
  target: document.getElementById('app')!
});

export default app;
