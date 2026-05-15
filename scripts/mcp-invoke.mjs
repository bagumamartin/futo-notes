#!/usr/bin/env node
// Tiny Tauri MCP bridge client. Connects to the WebSocket on 127.0.0.1:9223
// (or --port N) and invokes a Tauri command via the bridge's `invoke` op.
//
// Usage:
//   node scripts/mcp-invoke.mjs <command> [json-args]
//   node scripts/mcp-invoke.mjs --port 9223 search_status
//   node scripts/mcp-invoke.mjs search_query '{"query":"foo","limit":5}'

import WebSocket from 'ws';

const args = process.argv.slice(2);
let port = 9223;
let host = '127.0.0.1';
const out = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--port') port = Number(args[++i]);
  else if (args[i] === '--host') host = args[++i];
  else out.push(args[i]);
}
const [cmd, jsonArgs] = out;
if (!cmd) {
  console.error('usage: mcp-invoke.mjs [--port N] [--host H] <cmd> [json-args]');
  process.exit(2);
}

const params = jsonArgs ? JSON.parse(jsonArgs) : undefined;

const ws = new WebSocket(`ws://${host}:${port}`);
let nextId = 1;
const pending = new Map();

// tauri-plugin-mcp-bridge uses a custom JSON protocol:
//   request:  {"id": "...", "command": "<name>", "args": {...}}
//   response: {"id": "...", "success": true, "data": ...}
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
  try {
    // execute_js wraps a Tauri invoke. We JSON-stringify on the JS side so the
    // result comes back as a structured value, not [object Object].
    const expr = params
      ? `JSON.stringify(await window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(params)}))`
      : `JSON.stringify(await window.__TAURI__.core.invoke(${JSON.stringify(cmd)}))`;
    const r = await send('execute_js', { script: expr });
    console.log(JSON.stringify(r, null, 2));
  } catch (e) {
    console.error('rpc error:', e.message);
    process.exit(1);
  } finally {
    ws.close();
  }
});
