//! `serve` mode: the same two-replica world, exposed as a local web page with two
//! side-by-side panes for manual testing. Each pane is a real independent replica —
//! own oplog, own offsets, own online toggle — communicating only through the opaque
//! frame log. Hand-rolled HTTP on std only; this is throwaway demo plumbing.
//!
//! Cadence model (the deadline scheduler from the design): per pane, a mode is computed
//! every tick — OFFLINE, COLD (alone: 20s flush deadline), WARM (peers online: 2s), or
//! HOT (a peer is viewing the same note) — with a 5s hysteresis on demotion. HOT is
//! event-driven, not timed: an edit flushes after a ~30ms coalescing window (a typing
//! burst becomes one frame), so latency ≈ transport, not a timer. The timers only exist
//! to batch when nobody is watching. Presence = the page is open and visible (both panes
//! show the same note, so a visible page IS "a peer has this note open"; the state poll
//! carries a visibility bit). Pulls are doorbell-driven (every tick while online).
//! Snapshots fire automatically once 10+ frames accumulate past the watermark and a
//! synced pane is available.
//!
//! Down-channel: the page long-polls /state with its current revs; the server answers
//! the moment either rev changes (or on a 400ms heartbeat). This is the demo's stand-in
//! for the design's streaming GET — apply-on-push, no fixed poll interval.
//!
//! Honest limitation (documented in the page footer too): the browser⇄replica hop is
//! positional, not CRDT — a keystroke racing a remote op in the same ~150ms window is
//! rejected and the pane resyncs. That hop is the CM6 editor-integration question.

use crate::replica::Replica;
use crate::scenarios::{KEY, World};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct App {
    world: World,
    revs: [u64; 2],
    /// Last time a /state poll arrived from a visible page — the presence beacon.
    viewer_seen: Option<Instant>,
    dirty_since: [Option<Instant>; 2],
    last_hot: Option<Instant>,
    mode: [&'static str; 2],
    coldsync_result: String,
    coldsync_ctr: u32,
}

fn pane<'w>(w: &'w mut World, i: usize) -> &'w mut Replica {
    if i == 0 { &mut w.a } else { &mut w.b }
}

fn mode_interval_ms(mode: &str) -> u64 {
    match mode {
        "hot" => 30, // coalescing window, not a cadence — see module docs
        "warm" => 2_000,
        _ => 20_000, // cold
    }
}

impl App {
    fn compute_mode(&mut self, i: usize) -> &'static str {
        let other = 1 - i;
        let (my_online, other_online) = {
            let w = &mut self.world;
            (pane(w, i).online, pane(w, other).online)
        };
        if !my_online {
            return "offline";
        }
        if !other_online {
            return "cold";
        }
        let hot_now = self
            .viewer_seen
            .map(|t| t.elapsed() < Duration::from_secs(3))
            .unwrap_or(false);
        if hot_now {
            self.last_hot = Some(Instant::now());
        }
        let hot_sticky = self.last_hot.map(|t| t.elapsed() < Duration::from_secs(5)).unwrap_or(false);
        if hot_now || hot_sticky { "hot" } else { "warm" }
    }

    fn tick(&mut self) {
        for i in 0..2 {
            let mode = self.compute_mode(i);
            self.mode[i] = mode;
            let before = pane(&mut self.world, i).file.clone();
            if mode != "offline" {
                // Doorbell-driven pull: cheap no-op when nothing is behind.
                {
                    let w = &mut self.world;
                    let (r, s) = if i == 0 { (&mut w.a, &w.server) } else { (&mut w.b, &w.server) };
                    let _ = r.pull(s);
                }
                // Deadline-scheduled flush.
                let unflushed = pane(&mut self.world, i).unflushed();
                if unflushed && self.dirty_since[i].is_none() {
                    self.dirty_since[i] = Some(Instant::now());
                }
                if !unflushed {
                    self.dirty_since[i] = None;
                }
                if let Some(since) = self.dirty_since[i] {
                    if since.elapsed() >= Duration::from_millis(mode_interval_ms(mode)) {
                        let w = &mut self.world;
                        let (r, s) = if i == 0 {
                            (&mut w.a, &mut w.server)
                        } else {
                            (&mut w.b, &mut w.server)
                        };
                        let _ = r.flush(s);
                        let _ = r.pull(s);
                        self.dirty_since[i] = None;
                    }
                }
            }
            if pane(&mut self.world, i).file != before {
                self.revs[i] += 1;
            }
        }
        // Auto-snapshot: any synced pane may do it once enough frames accumulate.
        let frames_past = self.world.server.len() - self.world.server.snapshot_watermark();
        if frames_past >= 10 {
            for i in 0..2 {
                let synced = {
                    let len = self.world.server.len();
                    let r = pane(&mut self.world, i);
                    r.online && !r.unflushed() && r.pull_offset == len
                };
                if synced {
                    let w = &mut self.world;
                    let (r, s) = if i == 0 { (&mut w.a, &mut w.server) } else { (&mut w.b, &mut w.server) };
                    if r.snapshot(s).is_ok() {
                        break;
                    }
                }
            }
        }
    }
}

pub fn serve(port: u16) {
    let app = Arc::new(Mutex::new(App {
        world: World::new(),
        revs: [0; 2],
        viewer_seen: None,
        dirty_since: [None; 2],
        last_hot: None,
        mode: ["cold"; 2],
        coldsync_result: String::new(),
        coldsync_ctr: 0,
    }));

    {
        let app = Arc::clone(&app);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(25));
            app.lock().unwrap().tick();
        });
    }

    let listener = TcpListener::bind(("127.0.0.1", port))
        .unwrap_or_else(|e| panic!("bind 127.0.0.1:{port}: {e}"));
    println!("crdt-sync-poc serving http://127.0.0.1:{port}  (Ctrl-C to stop)");
    for stream in listener.incoming().flatten() {
        let app = Arc::clone(&app);
        std::thread::spawn(move || handle(stream, app));
    }
}

fn handle(mut stream: TcpStream, app: Arc<Mutex<App>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        return;
    }
    let body = String::from_utf8_lossy(&body).to_string();

    let (status, ctype, payload) = route(&method, &path, &body, &app);
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(payload.as_bytes());
}

fn route(method: &str, path: &str, body: &str, app: &Arc<Mutex<App>>) -> (&'static str, &'static str, String) {
    match (method, path) {
        ("GET", "/") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        // Long-poll: with ra/rb (the page's current revs), block until either rev moves
        // or a 400ms heartbeat elapses (keeps mode badges/countdowns fresh). Without
        // ra/rb, answer immediately. Push latency = the 15ms check granularity.
        ("GET", p) if p.starts_with("/state") => {
            let visible = p.contains("v=1");
            let want = match (query_u64(p, "ra"), query_u64(p, "rb")) {
                (Some(ra), Some(rb)) => Some((ra, rb)),
                _ => None,
            };
            let deadline = Instant::now() + Duration::from_millis(400);
            loop {
                {
                    let mut app = app.lock().unwrap();
                    if visible {
                        app.viewer_seen = Some(Instant::now());
                    }
                    let changed = want
                        .map(|(ra, rb)| app.revs[0] != ra || app.revs[1] != rb)
                        .unwrap_or(true);
                    if changed || Instant::now() >= deadline {
                        return ("200 OK", "application/json", state_json(&mut app));
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        ("POST", "/edit") => {
            // body: pane|rev|pos|del|insText
            let mut it = body.splitn(5, '|');
            let (Some(p), Some(rev), Some(pos), Some(del), Some(ins)) =
                (it.next(), it.next(), it.next(), it.next(), it.next())
            else {
                return ("400 Bad Request", "text/plain", "bad edit".into());
            };
            let i = if p == "a" { 0 } else { 1 };
            let (rev, pos, del): (u64, usize, usize) = match (rev.parse(), pos.parse(), del.parse()) {
                (Ok(r), Ok(p), Ok(d)) => (r, p, d),
                _ => return ("400 Bad Request", "text/plain", "bad numbers".into()),
            };
            let mut app = app.lock().unwrap();
            if app.revs[i] != rev {
                return ("409 Conflict", "application/json", state_json(&mut app));
            }
            {
                let r = pane(&mut app.world, i);
                if del > 0 {
                    r.delete(pos, pos + del);
                }
                if !ins.is_empty() {
                    r.insert(pos, ins);
                }
            }
            app.revs[i] += 1;
            if app.dirty_since[i].is_none() {
                app.dirty_since[i] = Some(Instant::now());
            }
            ("200 OK", "application/json", state_json(&mut app))
        }
        ("POST", "/online") => {
            let mut it = body.splitn(2, '|');
            let (Some(p), Some(v)) = (it.next(), it.next()) else {
                return ("400 Bad Request", "text/plain", "bad toggle".into());
            };
            let i = if p == "a" { 0 } else { 1 };
            let mut app = app.lock().unwrap();
            pane(&mut app.world, i).online = v == "1";
            ("200 OK", "application/json", state_json(&mut app))
        }
        ("POST", "/coldsync") => {
            let mut app = app.lock().unwrap();
            app.coldsync_ctr += 1;
            let name = format!("C{}", app.coldsync_ctr);
            let mut c = Replica::new(&name, KEY);
            let result = match c.pull(&app.world.server) {
                Ok(_) => {
                    let reference = &app.world.a.file;
                    let matches = &c.file == reference || !app.world.a.online;
                    format!(
                        "cold-sync {name}: downloaded {} B ({}{}), text {}",
                        c.downloaded_bytes,
                        if app.world.server.snapshot().is_some() { "snapshot + tail" } else { "frames only" },
                        format!(", {} frames retained", app.world.server.len() - app.world.server.first_seq()),
                        if matches { "MATCHES ✓" } else { "MISMATCH ✗" },
                    )
                }
                Err(e) => format!("cold-sync {name} failed: {e}"),
            };
            app.coldsync_result = result;
            ("200 OK", "application/json", state_json(&mut app))
        }
        _ => ("404 Not Found", "text/plain", "nope".into()),
    }
}

fn state_json(app: &mut App) -> String {
    let server_len = app.world.server.len();
    let converged = app.world.converged();
    let mut out = String::from("{");
    for (i, name) in ["a", "b"].iter().enumerate() {
        let rev = app.revs[i];
        let mode = app.mode[i];
        let next_flush = app.dirty_since[i]
            .map(|s| {
                let due = mode_interval_ms(mode) as i64 - s.elapsed().as_millis() as i64;
                due.max(0)
            })
            .map(|ms| ms.to_string())
            .unwrap_or_else(|| "null".into());
        let r = pane(&mut app.world, i);
        out.push_str(&format!(
            "\"{name}\":{{\"rev\":{rev},\"online\":{},\"mode\":\"{mode}\",\"next_flush_ms\":{next_flush},\"offset\":{},\"behind\":{},\"unflushed\":{},\"file\":{},\"events\":[{}]}},",
            r.online,
            r.pull_offset,
            server_len - r.pull_offset,
            r.unflushed(),
            json_str(&r.file),
            r.events.iter().map(|e| json_str(e)).collect::<Vec<_>>().join(",")
        ));
    }
    let s = &app.world.server;
    out.push_str(&format!(
        "\"server\":{{\"frames\":{},\"retained_bytes\":{},\"snapshot_seq\":{},\"snapshot_bytes\":{},\"dup_hits\":{},\"lifetime_bytes\":{}}},\"coldsync\":{},\"converged\":{converged}}}",
        s.len() - s.first_seq(),
        s.retained_frame_bytes(),
        s.snapshot_watermark(),
        s.snapshot_bytes(),
        s.dup_hits,
        s.lifetime_bytes(),
        json_str(&app.coldsync_result),
    ));
    out
}

fn query_u64(path: &str, key: &str) -> Option<u64> {
    let q = path.split_once('?')?.1;
    q.split('&')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
        .and_then(|v| v.parse().ok())
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>crdt-sync-poc</title>
<style>
  :root { color-scheme: light dark; font-family: ui-monospace, monospace; }
  body { margin: 1rem; }
  h1 { font-size: 1rem; margin: 0 0 .25rem; }
  #top { display: flex; gap: 1rem; align-items: baseline; margin-bottom: .75rem; flex-wrap: wrap; }
  #badge.ok { color: #3fb950; font-weight: bold; }
  #badge.no { color: #d29922; }
  #panes { display: flex; gap: 1rem; }
  .pane { flex: 1; display: flex; flex-direction: column; gap: .4rem; }
  .pane header { display: flex; gap: .75rem; align-items: center; flex-wrap: wrap; }
  .pane header b { font-size: 1.05rem; }
  .mode { padding: 0 .45em; border-radius: 4px; font-weight: bold; font-size: .8rem; }
  .mode.hot { background: #f8514933; color: #f85149; }
  .mode.warm { background: #d2992233; color: #d29922; }
  .mode.cold { background: #58a6ff33; color: #58a6ff; }
  .mode.offline { background: #8b949e33; color: #8b949e; }
  textarea { width: 100%; min-height: 20rem; font: inherit; padding: .6rem;
             border-radius: 6px; border: 1px solid #8884; background: transparent; }
  textarea.offline { border-color: #d2992288; }
  .meta, footer { opacity: .65; font-size: .8rem; }
  .events { opacity: .55; font-size: .75rem; white-space: pre-line; min-height: 4.5em; }
  button { font: inherit; font-size: .8rem; }
  #csr { font-size: .8rem; color: #58a6ff; }
</style>
<h1>crdt-sync-poc — two replicas over an opaque encrypted op log</h1>
<div id="top">
  <span id="badge">…</span>
  <span class="meta" id="srv"></span>
  <button id="cs">cold-sync a fresh client</button>
  <span id="csr"></span>
</div>
<div id="panes"></div>
<footer>Each pane is an independent replica syncing through the opaque log. Cadence:
<b>HOT</b> = event-driven (a peer is viewing the same note — here, this page open and
visible; edits ship after a ~30ms coalescing window and arrive by push, so latency ≈
transport), <b>WARM</b> 2s (both online but nobody watching — hide this tab for ~8s to
see it), <b>COLD</b> 20s (alone — ships-in-the-night insurance). Concurrent same-line
additions made while offline get separated onto different lines at merge (the repair
policy) — but only when the divergence is ≥8s old (the severity gate): stay offline at
least that long or the edits merge inline like a co-typing blip. Snapshots fire automatically at 10 frames past the watermark; watch the server
line, then hit cold-sync. Known PoC limit: the browser⇄replica hop is positional; a
keystroke racing a remote op is rejected and the pane resyncs.</footer>
<script>
const panes = {};
for (const name of ['a','b']) {
  const div = document.createElement('div');
  div.className = 'pane';
  div.innerHTML = `
    <header><b>Client ${name.toUpperCase()}</b>
      <span class="mode"></span>
      <label><input type="checkbox" class="online" checked> online</label>
      <span class="meta status"></span></header>
    <textarea spellcheck="false"></textarea>
    <div class="events"></div>`;
  document.getElementById('panes').appendChild(div);
  const ta = div.querySelector('textarea');
  const st = { ta, div, rev: 0, lastSynced: '', dirty: false, inflight: false };
  panes[name] = st;
  ta.addEventListener('input', () => { st.dirty = true; pump(name); });
  div.querySelector('.online').addEventListener('change', (e) => {
    fetch('/online', { method: 'POST', body: `${name}|${e.target.checked ? 1 : 0}` });
  });
}
document.getElementById('cs').addEventListener('click', () => fetch('/coldsync', { method: 'POST' }));

function diff(oldS, newS) {
  let p = 0;
  while (p < oldS.length && p < newS.length && oldS[p] === newS[p]) p++;
  let s = 0;
  while (s < oldS.length - p && s < newS.length - p &&
         oldS[oldS.length - 1 - s] === newS[newS.length - 1 - s]) s++;
  return { pos: p, del: oldS.length - s - p, ins: newS.slice(p, newS.length - s) };
}

async function pump(name) {
  const st = panes[name];
  if (st.inflight || !st.dirty) return;
  st.dirty = false;
  st.inflight = true;
  const current = st.ta.value;
  const d = diff(st.lastSynced, current);
  if (d.del === 0 && d.ins === '') { st.inflight = false; return; }
  const resp = await fetch('/edit', { method: 'POST',
    body: `${name}|${st.rev}|${d.pos}|${d.del}|${d.ins}` });
  const state = await resp.json();
  if (resp.ok) {
    st.lastSynced = current;
    apply(state);
  } else {
    st.dirty = false;
    apply(state, true);
  }
  st.inflight = false;
  if (st.dirty) pump(name);
}

function apply(state, force = false) {
  for (const name of ['a','b']) {
    const st = panes[name], info = state[name];
    // Monotonic rev gate: poll responses race edit responses; never apply older state.
    if (info.rev < st.rev) continue;
    st.rev = info.rev;
    const editing = st.dirty || st.inflight || st.ta.value !== st.lastSynced;
    if ((force || !editing) && st.ta.value !== info.file) {
      const d = diff(st.ta.value, info.file);
      let caret = st.ta.selectionStart;
      if (caret > d.pos) caret = Math.max(d.pos, caret - d.del + d.ins.length);
      st.ta.value = info.file;
      if (document.activeElement === st.ta) st.ta.setSelectionRange(caret, caret);
      st.lastSynced = info.file;
    } else if (!editing) {
      st.lastSynced = info.file;
    }
    st.ta.classList.toggle('offline', !info.online);
    const modeEl = st.div.querySelector('.mode');
    modeEl.textContent = info.mode.toUpperCase();
    modeEl.className = 'mode ' + info.mode;
    // In hot mode the flush window is ~30ms — a countdown would just flicker.
    const flushIn = (info.next_flush_ms === null || info.mode === 'hot') ? '' :
      ` · flush in ${(info.next_flush_ms / 1000).toFixed(1)}s`;
    st.div.querySelector('.status').textContent =
      `offset ${info.offset} (${info.behind} behind)${info.unflushed ? ' · unflushed' : ''}${flushIn}`;
    st.div.querySelector('.events').textContent = info.events.slice(-4).join('\n');
    st.div.querySelector('.online').checked = info.online;
  }
  const s = state.server;
  const total = s.retained_bytes + s.snapshot_bytes;
  const snap = s.snapshot_seq > 0
    ? `snapshot @${s.snapshot_seq} = ${s.snapshot_bytes} B` : 'no snapshot yet';
  const gc = s.lifetime_bytes > total
    ? ` · GC reclaimed ${s.lifetime_bytes - total} B (${Math.round(100 * (1 - total / s.lifetime_bytes))}%)` : '';
  const dups = s.dup_hits > 0 ? ` · dedup hits ${s.dup_hits}` : '';
  const plain = panes.a.ta.value.length;
  const ratio = plain > 0 ? ` (${(total / plain).toFixed(1)}× the ${plain} B plaintext)` : '';
  document.getElementById('srv').textContent =
    `server stores ${total} B${ratio}: ${s.frames} frames = ${s.retained_bytes} B + ${snap}` +
    ` · lifetime uploaded ${s.lifetime_bytes} B${gc}${dups} — ciphertext only`;
  document.getElementById('csr').textContent = state.coldsync;
  const badge = document.getElementById('badge');
  badge.textContent = state.converged ? 'CONVERGED ✓' : 'diverged / in flight';
  badge.className = state.converged ? 'ok' : 'no';
}

// Long-poll loop (the demo's stand-in for the streaming down-channel): the server
// answers the moment either pane's rev changes, or after a 400ms heartbeat.
(async function pollLoop() {
  while (true) {
    try {
      const v = document.visibilityState === 'visible' ? 1 : 0;
      const state = await (await fetch(
        `/state?v=${v}&ra=${panes.a.rev}&rb=${panes.b.rev}`)).json();
      apply(state);
    } catch (e) {
      await new Promise(r => setTimeout(r, 500));
    }
  }
})();
</script>
"#;
