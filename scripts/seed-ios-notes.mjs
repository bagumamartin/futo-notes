#!/usr/bin/env node
// Seed N notes into the running iOS dev app via the Tauri MCP bridge.
//
// Pre-requisite: `just ios-dev` (physical iPhone branch) has run, leaving an
// iproxy USB tunnel at 127.0.0.1:9224 → device port 9223.
//
// Usage:
//   node scripts/seed-ios-notes.mjs [count]    # default 100

import WebSocket from 'ws';

const count = Number(process.argv[2] ?? 100);

// Realistic-ish prose so chunking produces multiple chunks per note (the
// SPLADE chunker targets ~96 estimated tokens per chunk, so a few paragraphs
// each gives 2-4 chunks).
const SEED_TEXT = `The neural engine on modern Apple Silicon dedicates a fixed-function block of
silicon to fp16 matrix multiplications. SPLADE's distilbert backbone has 6
transformer layers with multi-head attention, layer norm, and a feed-forward
network. Each layer is dominated by linear projections whose batch-1
fp16 matmuls map directly to the ANE's primitive operations.

Sparse vector search trades a single dense vector per chunk for a high-
dimensional sparse vector whose non-zero indices are vocabulary tokens. The
SPLADE-v3-distill model emits weights via log(1 + log(1 + relu(logits)))
applied to the masked-language-modeling head, max-pooled over the sequence
dimension while respecting the attention mask.

Tantivy indexes the sparse vector by repeating each expansion token
\`round(weight * SCALE)\` times so the posting list's term-frequency carries
the quantized weight. A custom scorer walks the postings and accumulates a
sparse dot product, then RRF-fuses with a parallel BM25 index over title,
body, tags, and folder.`;

const ws = new WebSocket('ws://127.0.0.1:9224');
let nextId = 1;
const pending = new Map();

function send(command, args) {
  const id = String(nextId++);
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, command, args }));
  });
}

ws.on('message', (data) => {
  const msg = JSON.parse(data.toString());
  if (msg.id != null && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.success === false) reject(new Error(msg.error || 'rpc error'));
    else resolve(msg.data ?? msg);
  }
});

ws.on('error', (e) => {
  console.error('ws error:', e.message);
  process.exit(1);
});

ws.on('open', async () => {
  const t0 = Date.now();
  // Bundle the seeding into one execute_js call to avoid 100 round-trip
  // WebSocket handshakes — much faster.
  const script = `
    (async () => {
      const text = ${JSON.stringify(SEED_TEXT)};
      const count = ${count};
      const t = performance.now();
      for (let i = 0; i < count; i++) {
        const id = 'bench-' + String(i).padStart(4, '0') + '.md';
        const body = '# Bench note ' + i + '\\n\\n' + text +
          '\\n\\nNote-specific tag: #bench-' + i + ' shard ' + (i % 7);
        await window.__TAURI__.core.invoke('fs_write_note_atomic', { id, content: body });
      }
      return { count, ms: Math.round(performance.now() - t) };
    })()
  `;
  try {
    const r = await send('execute_js', { script });
    const totalMs = Date.now() - t0;
    console.log(JSON.stringify({ ...r, totalMs }, null, 2));
  } catch (e) {
    console.error('seed failed:', e.message);
    process.exit(1);
  } finally {
    ws.close();
  }
});
