# crdt-sync-poc — PROTOTYPE, throwaway

**The question this answers:** does the unified CRDT op-log sync model actually work
end-to-end with diamond-types as the engine — two replicas converging through a dumb
append-only log of *opaque encrypted frames* (the server structurally cannot read ops),
surviving offline divergence, same-position concurrent edits, duplicate delivery,
crash-with-lost-ack retry, and externally-edited files — with the materialized file
matching the CRDT text after every apply? Extended to also validate: **client-produced
snapshots** (cold sync + server GC), **server-side frame dedup** (stable frame ids),
**presence-gated cadence** (hot/warm/cold flush deadlines), and the **same-line
separation repair policy** (concurrent same-line additions land on different lines).

Run it (from this directory; pinned to its own Rust toolchain via rust-toolchain.toml):

```bash
cargo run -q
```

Interactive TUI: two replicas (A, B) + the server. Type into either, take them
offline, flush/pull, crash them, and watch convergence. `sc <1-9>` runs the scripted
scenarios; `cargo run -q -- --scenario N` runs one non-interactively (exit 1 on FAIL).

`cargo run -q -- serve [port]` (default 7373) instead serves a local web page with the
two replicas as side-by-side live editor panes — type in one, watch the other follow,
toggle either offline, diverge, reconnect, watch the merge (and the repair policy).
Pane badges show the cadence mode: HOT = event-driven (a peer is viewing the same note —
for this page, it being open and visible; edits ship after a ~30ms coalescing window and
arrive by push via a long-poll down-channel, the demo's stand-in for the streaming GET),
WARM 2s (both online, nobody watching — hide the tab), COLD 20s (alone;
ships-in-the-night insurance), with 5s demotion hysteresis. Snapshots fire automatically at 10 frames past the watermark; the
"cold-sync a fresh client" button proves a new device converges from snapshot + tail
and reports bytes downloaded. From the repo root: `just crdt-poc serve`.

All nine scenarios PASS:

1. same-position concurrent inserts → both intact, no interleaving (now also separated)
2. same-line concurrent edits (insert vs rewrite) → clean char-level merge where diff3 conflicts
3. 80 edits across a week-long partition → converged; catch-up patches ~235 B + ~317 B
4. duplicate frame delivery → no-op (decode_and_add is idempotent)
5. crash after server-append but before ack → retry re-sends the SAME frame_id, server
   dedupes: no loss, no duplication, **no extra frame on the log**
6. both files edited outside the app while offline → prefix/suffix-diff import, merged
7. snapshots: 31 frames / 2,912 B on the wire → snapshot 251 B, server GC's to 0 frames,
   cold sync converges both before and after (91% cold-sync reduction on this workload)
8. separation matrix: concurrent same-line additions land on DIFFERENT lines in every
   offline lineup (both-offline either order, asymmetric online/offline); sequential
   additions stay inline (control)
9. severity gate: the identical concurrent lineup merges INLINE when the divergence is
   fresh (a mid-co-typing connection blip) and separates only once it's ≥8s old — the
   gate that keeps live co-typing out of the separation policy

Deliberate scope cuts (this is a *logic* PoC): no real network, no real crypto (XOR
stub — the point is the server type never sees plaintext), single note (no tree/LWW
metadata CRDT), file materialization is branch→string (the CM6 editor-delta path and
cursor mapping are the next PoC's question), `local_pending` is a boolean where the
real design keeps a per-op outbox, and the browser⇄replica hop in serve mode is
positional (racing keystrokes get rejected + resynced, ~150ms window).

Findings worth carrying into the design doc:

- diamond-types 2.0 (git e143890a, needs rustc ≥1.96; crates.io release is 2022-stale)
  has exactly the protocol-shaped API we hoped: `encode_from(frontier)` for delta
  patches, `decode_and_add` for idempotent merge, `encode(full)`/`load_from` as the
  native snapshot format, `Frontier` as the version vector.
- "Unflushed" must mean *my ops the server hasn't acked*, not "oplog tip ≠ acked
  frontier" — after a pull the tip legitimately contains remote ops.
- Page/UI state responses race edit responses → monotonic rev gate required (the same
  ordering discipline the real CM6 integration will need).
- Crash-retry needs the frame (with its frame_id) journaled BEFORE the send — then the
  ack-loss window is closed by a server-side unique index, not client cleverness.
- Same-line separation repair: exactly-once needs an applier rule. "First span repairs
  immediately; second span watches two sync rounds, repairs only if no repair arrived"
  works across symmetric and asymmetric lineups. The junction now comes from EVENT-GRAPH
  ATTRIBUTION (`iter_xf_operations_from(divergence_frontier, tip)` replayed into
  per-char base/mine/theirs tags) — exact, no text diffing, so shared whitespace can't
  shift it; an owned eg-walker engine exposes the same natively. The SEVERITY GATE is
  built: separation requires the divergence to be ≥8s old (scenario 9), so a connection
  blip mid-co-typing merges inline; production tunes the threshold, likely higher.
- Snapshot self-check before upload (decode + compare text) is cheap and closes the
  bad-snapshot-bytes hole. Watermark + retained-tail GC + bootstrap-from-snapshot in
  `pull()` was ~60 lines total.
- HOT must be event-driven, not a fast timer: flush on edit after a ~30ms coalescing
  window, deliver by push. Timer-based 250ms cadence measured ~480ms keystroke-to-peer;
  event-driven measured well under 100ms locally (production ≈ RTT + coalescing). The
  cadence tiers govern batching when nobody is watching, never live latency. Presence
  beacon must be "note open and visible", NOT "note focused" — focus-based presence
  stranded the demo in WARM (you can't focus two panes at once), and the same trap
  exists for real clients (reading/scrolling ≠ focused).
- Cadence timers never survive a lifecycle boundary: note close, app background/quit,
  and screen lock each trigger an unconditional best-effort flush_now (short budget,
  e.g. an iOS background task), whatever the mode. Safe to promise because ops are
  journaled before send — a failed close-flush loses nothing, it ships next launch.
  Foreground/reopen is the mirror image: reconnect the stream + catch-up pull.
