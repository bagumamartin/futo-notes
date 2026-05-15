#!/usr/bin/env node
// Bench the SPLADE indexer on the running iOS dev app. Triggers a full rescan
// and polls status from the host until the indexer reports ready. Timeline
// timestamps are host-side (RTT-padded by ~50-100ms each sample) — fine for
// ~30+ sec workloads where per-poll noise is small relative to the total.
//
// Usage:
//   node scripts/bench-ios-indexer.mjs [--port 9224]

import WebSocket from 'ws';

let port = 9224;
const argv = process.argv.slice(2);
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === '--port') port = Number(argv[++i]);
}

const ws = new WebSocket(`ws://127.0.0.1:${port}`);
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

async function invoke(cmd, args) {
  const expr = args
    ? `JSON.stringify(await window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)}))`
    : `JSON.stringify(await window.__TAURI__.core.invoke(${JSON.stringify(cmd)}))`;
  const r = await send('execute_js', { script: expr });
  // Bridge wraps the result; data is a JSON-string of the invoke return.
  if (typeof r === 'string') return JSON.parse(r);
  return r;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

ws.on('open', async () => {
  try {
    const before = await invoke('search_status');
    console.error(`[bench] before: indexed=${before.splade.indexed} total=${before.splade.total} ready=${before.splade.ready}`);
    await invoke('search_rebuild');
    console.error('[bench] search_rebuild fired; waiting for rescan to take effect…');

    // Phase 1: wait for the rescan to actually start. The indexer keeps the
    // old "ready" state until reconcile_bm25 walks the FS — so we look for
    // any change vs `before`.
    const startDeadline = Date.now() + 60000;
    let started = false;
    while (Date.now() < startDeadline) {
      const s = await invoke('search_status');
      if (
        s.splade.compiling ||
        s.splade.total !== before.splade.total ||
        s.splade.indexed < before.splade.indexed
      ) {
        started = true;
        console.error(`[bench] rescan started: indexed=${s.splade.indexed} total=${s.splade.total}`);
        break;
      }
      await sleep(100);
    }
    if (!started) {
      console.error('[bench] rescan did not visibly start in 60s — bailing');
      process.exit(2);
    }

    // Phase 2: timeline poll until done.
    const t0 = Date.now();
    const timeline = [];
    let lastIndexed = -1;
    while (true) {
      const s = await invoke('search_status');
      if (s.splade.indexed !== lastIndexed || s.splade.compiling) {
        timeline.push({
          t_ms: Date.now() - t0,
          indexed: s.splade.indexed,
          total: s.splade.total,
          ready: s.splade.ready,
          compiling: s.splade.compiling,
        });
        lastIndexed = s.splade.indexed;
      }
      if (
        s.splade.ready &&
        s.splade.total > 0 &&
        s.splade.indexed === s.splade.total &&
        !s.splade.compiling
      ) {
        break;
      }
      if (Date.now() - t0 > 600000) {
        timeline.push({ t_ms: Date.now() - t0, note: 'TIMEOUT' });
        break;
      }
      await sleep(500);
    }
    const last = timeline[timeline.length - 1];
    const notesPerSec = last.indexed > 0 ? last.indexed / (last.t_ms / 1000) : 0;
    console.log(
      JSON.stringify(
        {
          before,
          timeline,
          notes: last.indexed,
          total_ms: last.t_ms,
          notes_per_sec: Number(notesPerSec.toFixed(2)),
        },
        null,
        2,
      ),
    );
  } catch (e) {
    console.error('rpc error:', e.message);
    process.exit(1);
  } finally {
    ws.close();
  }
});
