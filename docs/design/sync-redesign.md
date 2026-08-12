# FUTO Notes sync redesign — unified E2EE CRDT op-log

**Status:** proposal (Mason), 2026-08-11.
**Companion evidence:** `crates/crdt-sync-poc` — a working two-replica prototype over diamond-types;
nine scripted scenarios plus a live two-pane web demo (`just crdt-poc serve`). Measurements cited
below come from it.
**Relationship to the server repo:** designed to compose with `ARCHITECTURE-DIRECTION.md` (which now
leans toward the operation model) and ADR 0003 (folder subtree sharing); deltas are listed in §14.

---

## 1. Summary

One sync model for everything: every edit is an **operation** in a per-collection **op log** of
**end-to-end-encrypted frames**. The server orders and stores opaque bytes; it can never read,
merge, or forge them. Offline sync and Google-Docs-style live co-editing are the same mechanism at
different latencies — offline is just high latency. There are no modes, no second engine, and no
conflict copies: concurrent edits merge deterministically on every device, byte-identically,
regardless of arrival order.

Goals: simplify sync to one convergence semantics · live co-editing · a durable base for sharing ·
zero mandatory infrastructure beyond the participants' own servers · files on disk remain plain
markdown.

Non-goals: server-side merge (impossible under E2EE, and rejected) · server-to-server federation ·
cold-contact user discovery (directory service) · preserving the current sync protocol.

## 2. The engine

- **Own implementation of eg-walker** (Gentle & Kleppmann, EuroSys 2025): event-graph replay text
  CRDT. Spec = the paper + the TS reference implementation; **diamond-types is the optimization
  donor and correctness oracle** (fuzz ours against it; port hot internals as needed — ISC license,
  attribution preserved per file + a THIRD-PARTY notice).
- **One event graph for all note data**: text ops, folder-tree move ops (Kleppmann move-op tree with
  cycle prevention), and LWW metadata. This is the reason to own the engine rather than wrap DT,
  which is text-only.
- First-class APIs the products need: **transformed-op iteration / span attribution** (validated
  against DT's `iter_xf_operations_from` in the PoC — powers the separation policy and editor
  integration) and **stable cursor identities** (a cursor pinned to a character ID survives any
  merge).
- Character-level merge semantics; runs are compression, never merge units. Maximal
  non-interleaving of concurrent spans.
- Performance envelope (DT benchmarks, same algorithm family): ~4.6M ops/sec replay; a 260k-edit
  real trace merges in 56ms and encodes to 1.1MB. Merge cost is not a factor.

**How "own implementation" actually works: harvest diamond-types' source, don't wrap the crate.**
The performance in the envelope above is a decade of engineering (run-length-encoded oplog
structures, the causal-graph walk and its internal range trees, the binary encode format) — that is
pure engineering, not policy, and we copy it rather than re-earn the benchmarks the slow way. What
we leave out: the wasm/JS bindings, the CLI, legacy encoding formats, and the API plumbing shaped
around DT's own use cases — the vendored surface is a fraction of the crate. What we reshape: the
public API (frames, frontiers, span attribution, stable cursor IDs) is written for this design, not
inherited — DT exposes attribution only obliquely (`iter_xf_operations_from` +
`iter_remote_mappings_range`, which the PoC had to stitch together) and cursor identity not at all.
License: ISC — notice preservation and nothing more (no copyleft, no patent clause). Copied code
keeps its copyright attribution per file plus a repo-level THIRD-PARTY notice; upstream ships no
LICENSE file (the grant lives in its Cargo.toml `license = "ISC"`), so our notice records the
provenance explicitly. Why not just depend on it: (a) text-only — fatal, next paragraph; (b) the
crates.io release is 2022-stale and the git pin needs rustc ≥ 1.96; (c) upstream owes us no API
stability for the internals we need. DT stays alive after the harvest as the **correctness oracle**:
a dev-dependency of the fuzz harness that checks our text merges bit-for-bit against it, and a
pinned upstream to diff against when it lands bugfixes. It never ships in a product binary.

**The folder modification — the one deep change to what we copy.** DT's event graph carries exactly
one op kind: text edits. Ours carries three — text insert/delete, **tree move** (create, rename,
move, trash are all move ops), and LWW metadata set — in one causal graph with one frontier, one
snapshot format, one frame stream per collection, so folder history and note history can never
disagree about order. This is the single reason wrapping DT was never on the table. The change is
smaller than it sounds: eg-walker's core shape is "deterministically replay an event graph into
materialized state," and text is the *hard* materializer (concurrent-span placement,
non-interleaving). The tree materializer is a second, much simpler one — Kleppmann's move-op
algorithm ("A highly-available move operation for replicated trees"): replay moves in causal order
with a deterministic tiebreak, skip any move that would create a cycle, undo/redo on reorder. The
graph walk, frontier logic, and encode machinery are reused verbatim; only the materializer and the
op-kind-polymorphic framing are new. What the unification buys: a rename racing a text edit merges
in one graph with no cross-CRDT coordination; a folder move never conflicts with edits inside it;
cross-platform filename collisions become a materialization concern, not a merge concern. (The tree
materializer is the one research-grade component not yet prototyped — §15.4.)

## 3. The server

The server is an **ordering and storage service for ciphertext**. It never merges and never gains a
CRDT engine — structurally enforced: the PoC server imports nothing from the CRDT library.

Per collection: an append-only frame log (with **frame-id dedup**: a unique index makes crash-retry
idempotent — PoC scenario 5), at most one **snapshot** blob with a watermark (frames below it are
GC'd), and a content-addressed **blob store** (ciphertext hashes). Endpoints (shape, not final
names): capability GET / · create-if-absent collection · append ops (frame-id idempotent) · read
ops `?after=seq` · one multiplexed event stream per server · blob check/put/get (resumable, ranged).

**What the server is forced to see** (the floor): connection metadata (IPs, timing) ·
credential→collection authorization operands · per-collection ciphertext flow (frame counts, sizes,
arrival order/times) · snapshot watermarks · storage totals · live subscriptions. Everything else is
a choice, and this design chooses: no names, no emails, no passwords, no content, no titles, no
structure beyond what §11 deliberately exposes. During live co-editing, delivery promptness ≡ timing
visibility — accepted, recorded.

## 4. Transport

- **One HTTP/2 connection per server**, everything multiplexed: ops prioritized above blobs;
  down-channel is a **streaming GET** (binary frames; resumable via `?after=seq`; server heartbeat
  comment every ~20s, adaptive — see §13 battery); up-channel is ordinary POSTs. Our sync client is
  the Rust core on all platforms, so no browser SSE limitations apply.
- **No WebSocket**: identical latency (same RTT on the same connection), but WS would demand its own
  TCP connection (RFC 8441 support is patchy), breaking the single-connection invariant. No design
  element may assume TCP; HTTP/3 is deferred, deliberately easy to adopt later.
- Bulk transfer is the same machinery: one prioritized queue, resumable PUTs keyed by ciphertext
  hash, ranged GETs, `blobs/check` (have/want) for batches. No separate "bulk mode".

## 5. Cadence and liveness

Presence-gated flush scheduling; measured in the PoC demo:

| Mode | Condition | Behavior |
|---|---|---|
| HOT | a peer has the same note **open and visible** | **event-driven**: flush ~30ms after edit (coalescing window, a typing burst = one frame); delivery by push. Measured 54–60ms keystroke→peer locally; production ≈ RTT + 30ms |
| WARM | peers online, nobody viewing | 2s deadline |
| COLD | alone | 20s deadline (ships-in-the-night insurance) |
| OFFLINE | — | journal only |

- Timers pace steady-state batching only — they **never survive a lifecycle boundary**: note close,
  app background/quit, screen lock each trigger an unconditional best-effort `flush_now` (short
  budget; iOS background task). Safe because frames are journaled before send — a failed close-flush
  ships next launch.
- Presence beacon is "note open and visible", **never** "focused" (focus-based presence stranded the
  demo at WARM; reading ≠ focused). 5s demotion hysteresis.

## 6. Snapshots and storage

- **Clients produce snapshots** (server can't — E2EE): full-log encode, **self-checked** (decode +
  content compare) before upload; server keeps newest per collection, GCs covered frames
  (production keeps a small tail + grace window for slow replicas).
- Cold sync bootstraps from snapshot + tail. PoC scenario 7: 31 frames / 2,912B → 251B snapshot,
  91% cold-sync reduction; server storage GC'd to ≈ snapshot size.
- Content is **LZ4-compressed before sealing** (DT default). Consequence: ciphertext size leaks
  compressibility (CRIME-family metadata leak). Accepted and recorded: 2–10× storage savings for a
  size fingerprint; snapshots of prose land ≈0.6–1.3× plaintext.
- Snapshot trigger: PoC uses a fixed frame count; production should trigger when retained-tail bytes
  exceed expected snapshot size, and retain time-spaced milestone snapshots if version history is
  wanted (decide **before** GC exists — deleted retention is gone).

## 7. Durability and crash-safety

- **Journal-before-send**: a frame (with stable frame id) hits the local journal before the network;
  ack-loss crash retries the identical bytes; the server's frame-id index dedupes (scenario 5).
- The note **file on disk stays the durability floor and the interop surface**: same debounced
  atomic writes as today; the op journal is an additional append-only write (cheaper, can be more
  frequent — the crash-loss window shrinks, never grows).
- **Reconcile-on-open**: file and journal are two writes; a crash can land between them. On open,
  diff the file against the log's materialization; any difference imports as an external edit (the
  same path the file-watcher uses — scenario 6). File wins as user truth.
- Identity-based idempotency end to end: op = (agent, seq) · frame = frame-id · blob = ciphertext
  hash · snapshot = watermark + hash. Agent IDs are never reused (new journal ⇒ new agent ID).

## 8. Same-line separation policy

Concurrent same-line additions made during real divergence land on **different lines, every time,
regardless of edit/flush/arrival order** (scenario 8: both-offline in either order, asymmetric
online/offline — identical result; sequential edits stay inline).

- **Exactly-once repair rule**: the replica whose span lands first repairs immediately; the second
  watches two sync rounds and repairs only if no repair arrived.
- **Junction by event-graph attribution**: replay transformed ops since the divergence frontier,
  tagging every merged char base/mine/theirs — exact, no text diffing (validated via DT's
  `iter_xf_operations_from`).
- **Severity gate**: separation requires divergence ≥ threshold (PoC: 8s; production likely higher)
  — a mid-co-typing connection blip merges inline (scenario 9 proves both directions).

## 9. Identity

- **Identity = a root keypair**, generated at first run, registered nowhere. E2EE already makes the
  user a key custodian; identity rides the key they must protect anyway.
- **Recovery**: a phrase (forced first-run ceremony — the single most important screen in the app)
  plus a phrase-encrypted key backup and an **encrypted manifest** (server list) replicated to every
  connected server. Recovery = phrase + any one server URL. Recovery sheet prints both.
- **Device linking**: provisioning handshake — new device shows a QR of an *ephemeral public key*;
  old device encrypts the bundle {seed, server list} to it. The root secret never appears in visual
  form. Single-string bundle as manual fallback (treated with phrase gravity).
- **Per-server subkeys, hardened, derived statelessly from the server's domain**: one identity in
  the hand, unrelated-looking keys on the wire. Honest scope: defeats cross-server database joins in
  a leak; does **not** defeat live traffic correlation. Per-grant unlinkability rejected (index
  state, deep key tree, narrow win).
- No passwords anywhere; servers authenticate signatures from known pubkeys. Key compromise in v1 =
  new identity + re-grant (sigchains/device-trees deferred until the simple story hurts).

## 10. Encryption model

Key hierarchy (Cryptree, SRDS 2006; Proton Drive's production shape):

```
root keypair (identity)
 └─ root folder key            (vault = root folder)
     └─ folder node keys        (each wrapped under its PARENT folder's key)
         ├─ note keys           (wrapped under the folder key; move = re-wrap one key)
         │   └─ blob keys       (attachments; blobs addressed by ciphertext hash)
         └─ subfolder keys      (recursion — a grant on a folder unlocks its whole
                                 subtree, including folders created later)
```

- Folder **names** encrypt under the parent key; note titles/paths/tags travel inside encrypted ops.
- **Integrity**: every wrap uses authenticated encryption; the key/tree chain is **signed** by the
  account key (the MEGA lesson — the server stores tree structure, so unsigned structure would be
  re-graftable). Frames are signed by the writing device's grant-bound key.
- **Key epochs**: revocation rotates a folder key; frame envelopes carry an epoch marker so
  post-revocation frames are unreadable to revoked members. Lazy re-encryption of content
  (Plutus semantics: the guarantee is no *future* access).
- **Plaintext inventory** (the complete list): owner pubkeys · grant rows (collection/folder id,
  pseudonymous grantee pubkey, role, timestamps) · tree shape (folder ids, parent links, membership
  — signed) · counts/sizes/timing · IPs. Nothing named, nothing readable.
- Accepted metadata trades, recorded: compression size fingerprint · activity timing · tree shape.
  Every unlinkability claim must name its adversary.

## 11. Folders and sharing

Adopts ADR 0003 (folder subtree sharing, parent-wrapped keys) with three additions: the signed tree
(§10), the cryptographic read/write role split, and key epochs in the frame format.

- **Shareable unit = folder subtree**; the vault is the root folder, so share-vault and share-folder
  are one operation. New folders are free to share (creator wraps the new key under the parent key
  it already holds). Move = re-wrap one key. **Access is monotonic down the tree**: a more-private
  subfolder inside a shared folder is impossible without detaching it — a stated product rule.
- **Grant** = one wrapped folder key + a server row "this pubkey may access folder F with role Y".
  Read = holding the key; **write = the server accepts frames signed by that grantee's key** — roles
  are cryptographic, not database columns. Only the owner mints grants (v1).
- **First contact is a link or QR** — server URL + one-time token + key material (in-link default;
  out-of-band code as the paranoid tier). No directory, no rendezvous, **no FUTO infrastructure**:
  introduction requires a channel you already share; that is the honest physics of serverless E2EE.
- **After first contact the system feeds itself** via the **members channel** — a logical E2EE
  channel attached to every share, **multiplexed over the same single per-server connection and
  streaming GET as everything else; no new connection, socket, or stream**. Opaque bytes to the
  server. Durable payloads (contact cards — pubkey, display name — and **share offers**) are
  persisted like frames and picked up on normal catch-up; ephemeral payloads (presence beacons,
  live cursors, rotation notices) are relayed to connected members and never stored. To share
  something new — including *your* folder on *your* server, reciprocally — your client creates a
  grant pre-bound to their known pubkey and drops a sealed offer into any channel you already
  share. Their client picks it up on normal sync and connects to your server to use it.
  Store-and-forward for free.
- **Connection invariant**: a client connects only to servers where it has a standing relationship
  (own servers + accepted grants). Nobody ever cold-calls anyone's infrastructure. The irreducible
  arrow: a recipient syncs a share from the *owner's* server — share availability is bounded by the
  host server's uptime (stated product property of no-federation).
- **Guest containment**, three agreeing layers: server authorization (frame envelope's plaintext
  folder tag must fall inside a granted subtree — one materialized-path lookup; folder creation only
  under writable parents; roots are owner-only; per-grant blob quotas) · cryptography (writing
  readably *requires* the folder key — out-of-scope writes are meaningless, not just forbidden) ·
  client applier (rejects decrypted ops reaching outside the frame's declared subtree).
- **Servers are single-owner** (Justin's standalone model): guests are grants, not accounts. The
  schema deliberately keeps multi-root-per-server a policy flip, not a migration, if family-NAS
  demand materializes.
- Display identity (names/avatars across shares) travels inside encrypted payloads — wire pseudonyms
  never surface in UI.

## 12. Client integration

- **The editor does not change.** CM6 keeps the buffer, keystrokes, and all UX; the CRDT replaces
  the document authority *under* it. `update.changes` is already an exact positional changeset —
  it feeds `NoteSession.apply_local`; remote deltas dispatch as remote-tagged CM6 transactions
  (cursor/selection map through natively). Keystrokes apply to the buffer first; engine consumption
  is async off the render path (M5 preserved — the honest claim is "typing no slower, everything
  around it much cheaper").
- **Undo = undo *my* ops** (Yjs-UndoManager shape); stock CM6 history breaks under remote merges.
  Deliberate build.
- **Files stay the interop surface**: vault = plain markdown; external edits import via the watcher
  diff path; search (Tantivy) indexes materialized text unchanged.
- The store choke point (`notes_*` `_impl` funnel, platform discipline) is where op emission lands —
  one layer, already enforced by existing gates. `futo-notes-sync` is replaced; native shells gain
  the delta channel via `futoBridge` (M10 both hosts, M9 rebuilds).
- **Migration — the collection is born once; every other device joins it.** A CRDT only merges
  edits that share history; pre-CRDT copies share none, so migration's job is to manufacture the
  shared history exactly once. The first device wins the server's atomic create-if-absent and
  imports: one **baseline insert** per note (full text as the op payload), create/move ops for the
  tree, blobs for attachments. Every later device finds the collection exists and must NOT import —
  it cold-syncs, then reconciles per note: identical file → adopt · differing file → the one-time
  first-contact merge — with a base (the old sync system's last-synced copy) run the **existing
  3-way merge** and commit base→result as this device's ops; with no base (Syncthing/manual copies)
  degrade to a 2-way diff CRDT→local applied as edits (local wins in place; nothing is destroyed —
  the other text stays in history, undoable) · local-only note → baseline insert · CRDT-only →
  materialize. Two baseline imports of the same note would duplicate, not merge (no shared history,
  so non-interleaving = A's full text then B's) — that is the failure the join rule exists to
  prevent. The reconcile is journaled, so an interrupted join resumes. After first contact diff3 is
  dead code: the app's existing merge does its last job seeding the graph, then never runs again.
- Performance deltas vs today: transfer cost decouples from note size (one keystroke ≠ a 100KB blob
  re-upload; a week's 80-edit divergence caught up in ~550B — scenario 3) · sync runs stop scanning
  per note (one cursor per collection answers "what changed") · diff3 and its conflict path cease to
  exist · memory wants lazy oplog hydration (open notes only) — watched, not feared.

## 13. Battery

- CRDT/crypto CPU is noise; the radio is the budget. **No stream in background** (foreground-only
  connection; catch-up on open). **Adaptive heartbeat** (fast only while a peer is present; ~0.3%/hr
  worst-case foreground-idle on LTE at 20s — tune upward when alone).
- Event-driven HOT is cheaper than any timer (events fire only on edits); alone-editing batches at
  20s (gentler than today's push-per-save); push beats poll structurally. Live co-editing on
  cellular ≈ active-chat drain, for a deliberate rare activity.
- **Multi-server rule**: the radio bills per wake window, not per connection — one global scheduler
  owns every timer (heartbeats, deadlines, cold-share polls) across all server connections and
  aligns them into shared wake windows; reconnects after network changes batch with jitter. Under
  this rule N servers ≈ 1 server for battery; connections are lazy (held open only for hot/warm
  collections, cold shares polled and closed, resumed via `?after=seq`).

## 14. Relationship to the server repo's direction

Agreements: no server-side merge, ever · no federation ("servers never talk to servers") · grants/
invites/redemption as the sharing primitive · client-as-hub · ADR 0003 folder subtree keys · the
operation model as the lean · single-owner standalone servers.

Deltas this proposal adds or urges: the CRDT op-log as the *durable* engine (the direction doc's
open gate; the PoC is the spike evidence) · ADR 0003 and the op model must be designed together
(frame envelopes carry the folder tag; epochs in the frame format; per-subtree snapshot scoping) ·
signed tree + read/write key split added to ADR 0003 · identity = portable root keypair; grants bind
to derived keys of it (answers the open "credential format" item) · **no directory / no hosted
dependency in the protocol** — discovery sugar, if ever, layers on top without touching this design ·
presence demotes from sharing-blocker to nicety (no conflict copies to steer around).

## 15. Open items (the honest list)

1. **Revocation cascade** — rotation + epochs + lazy re-encryption is the least-proven mechanism;
   next spike after editor integration.
2. **Per-subtree snapshot scoping** — a subtree grantee cold-syncs from what? Design with the frame
   envelope work.
3. **CM6 binding + undo** — the next PoC (the current demo's positional browser hop is the
   placeholder).
4. **Tree CRDT** — move-op tree + cross-platform filename collision materialization; the one
   research-grade component not yet prototyped.
5. **Blob GC under E2EE** — client-produced liveness manifests; adversarial testing.
6. Version-history retention policy (decide before GC ships) · metadata padding stance · recovery
   ceremony UX · memory/lazy hydration · agent-ID lifecycle in shells.
7. **Mass-deletion guard** — a vault root deleted outside the app (or a fat-fingered in-app bulk
   delete) must not read as intent: today the watcher import path would emit delete ops and sync
   would faithfully wipe every device. Distinguish "root missing/unmounted/unreadable" (stop, never
   emit ops) from real deletions; add a threshold pause-and-confirm for mass disappearance. The
   op log makes it recoverable in principle (deletes are ops, history survives) — but only until
   snapshot GC compacts them away, and recovery needs a product surface either way.
8. **Snapshot conditions** — the PoC trigger (N frames past watermark) is a placeholder. Candidate
   signals worth designing against: lifecycle boundaries (post-flush on background/close), idle,
   tail-cost ratio (bytes of frames a cold-syncing device would replay vs snapshot size), and on
   mobile, charging/unmetered. Multi-device: who produces the snapshot (the server can't) — election
   or cheapest-capable-device rule needed so phones don't burn battery doing a desktop's job.
9. **Document version history** — the op log already *is* complete history (materialize at any
   frontier); the open question is the product surface: browse/restore points, named checkpoints,
   and the direct tension with snapshot GC — compacting frames below the watermark destroys the
   ability to reconstruct old versions, so the retention policy (item 6) and the history feature
   must be decided together, before GC ships.
10. **Cadence/transport re-examination** — the demo's long-poll is a stand-in only; the design's
    down-channel is a streaming GET. Before committing: pressure-test that choice and the polling
    rules around it (cold-share poll intervals, heartbeat adaptivity, WARM/COLD thresholds) against
    alternatives — h3/WebTransport timing, and OS push (APNs/FCM) as an optional background-wake
    assist, which is platform infrastructure with privacy/dependency costs and can only ever be
    sugar, never load-bearing.
11. **Multiple vaults per user** — is a vault a separate collection under the same identity (own
    root folder key, own snapshot/GC, own grants) or just a top-level folder in one collection?
    Interacts with the device manifest (§9), per-server key derivation, and which vaults live on
    which servers; the UI needs a switcher either way.

## 16. Evidence appendix (PoC, `crates/crdt-sync-poc`)

Nine scenarios green (`just crdt-poc --scenario N`): same-position concurrent inserts ·
same-line insert-vs-rewrite (clean where diff3 conflicts) · 80-edit week partition (~550B catch-up)
· duplicate delivery no-op · crash-with-lost-ack retry (server dedup, no extra frame) · external
file edits both sides · snapshot cold sync (2,912B → 251B, GC to zero frames) · separation matrix
(all lineups) · severity gate (blip inline / aged separates). Live demo: event-driven HOT measured
54–60ms keystroke→peer; long-poll wake 25ms; storage readout shows frames/snapshot/GC/plaintext
ratio live.

## 17. Prior art

Eg-walker (Gentle & Kleppmann, EuroSys 2025) · diamond-types (ISC; engine donor + oracle) · Cryptree
(SRDS 2006) · Proton Drive security model (node keys, signed tree) · KBFS (rekeying operations) ·
Plutus (FAST 2003, lazy revocation) · Tahoe-LAFS (capability discipline) · MEGA attacks (IEEE S&P
2022 — why every wrap is authenticated and the tree is signed) · Signal (provisioning handshake,
sealed-sender thinking) · Figma/Google Docs (push-on-edit + in-memory fanout; ephemeral/durable
traffic split).

## 18. API shape (appendix)

A concrete shape to react to, not a frozen contract. Bodies are shown as pseudo-JSON; on the wire,
frame payloads and the stream are length-prefixed binary.

**Auth** — no accounts, no passwords. Every request is signed by the caller's per-server subkey:

```
Authorization: futo-sig key=<pubkey> ts=<ms> sig=<ed25519(method, path, body-hash, ts)>
```

The server authorizes pubkey → collection/folder via the grants table. The device manifest (§9) is
an ordinary collection — it needs no dedicated routes.

### Server routes

#### Handshake & collections

`GET /v1/capabilities`
- in — nothing
- out — `{ protocol: [1], max_frame_bytes, max_blob_bytes, features: ["members-channel", …] }`

`PUT /v1/collections/{collection_id}` — create-if-absent; doubles as the migration lock (§12)
- in — `{ owner_pubkey }`
- out — `201 created` or `200 exists`; both return `{ head_seq, snapshot: { covers_seq, size } | null }`

#### Frames (the op log)

`POST /v1/collections/{id}/frames` — append ops; idempotent by `frame_id` (16 B client-random,
journaled before send)
- in — `[ { frame_id, folder_tag, epoch, ciphertext } ]`
- out — `{ results: [ { frame_id, seq, status: "appended" | "duplicate" } ] }`

`GET /v1/collections/{id}/frames?after={seq}&limit={n}` — catch-up pull
- in — query only
- out — `[ { seq, frame_id, folder_tag, epoch, ciphertext } ]`, plus header `x-head-seq`

#### The stream (the one down-channel)

`GET /v1/stream?subs={collection_id}:{after_seq},…` — long-lived; one per server. Changing
subscriptions = reissue the GET on the same H2 connection; each sub resumes from its `after_seq`.
- in — query only
- out — an endless sequence of events:

| Event       | Payload                                                  | Meaning |
|-------------|----------------------------------------------------------|---------|
| `FRAME`     | `{ collection, seq, frame_id, folder_tag, epoch, ciphertext }` | new op frame |
| `CHANNEL`   | `{ collection, seq, payload_id, ciphertext }`            | durable members-channel delivery |
| `EPHEMERAL` | `{ collection, ciphertext }`                             | presence/cursors — relayed, never stored |
| `SNAPSHOT`  | `{ collection, covers_seq, size }`                       | a peer compacted; you may GC locally |
| `HEARTBEAT` | `{ }`                                                    | liveness; adaptive interval (§13) |

#### Snapshots

`PUT /v1/collections/{id}/snapshot` — client-produced, self-checked before upload (§6)
- in — `{ covers_seq, ciphertext }`
- out — `{ gc: { frames_removed, bytes_reclaimed } }`

`GET /v1/collections/{id}/snapshot`
- in — nothing
- out — `{ covers_seq, ciphertext }`, or `404` if none

#### Blobs (attachments)

`POST /v1/blobs/check` — have/want batch
- in — `{ hashes: […] }`
- out — `{ missing: […] }`

`PUT /v1/blobs/{ciphertext_hash}` — resumable via `Content-Range`
- in — ciphertext bytes
- out — `201 stored` or `200 exists`

`GET /v1/blobs/{ciphertext_hash}` — ranged via `Range`
- in — nothing
- out — ciphertext bytes

#### Grants & invites (sharing, §11)

`POST /v1/collections/{id}/grants` — owner-signed ADR 0003 subtree grant
- in — `{ grantee_pubkey, folder_tag, role: "read" | "write", wrapped_key, epoch, sig }`
- out — `201 { grant_id }`

`DELETE /v1/collections/{id}/grants/{grant_id}` — revoke; client follows with a key-epoch bump (§10)
- in — nothing
- out — `204`

`GET /v1/grants` — everything my pubkey can reach on this server
- in — nothing
- out — `[ { collection_id, folder_tag, role, wrapped_key, epoch } ]`

`POST /v1/invites` — first contact: link/QR, one-time
- in — `{ token_hash, sealed_grant, expires, max_uses: 1 }`
- out — `201 { invite_id }`

`POST /v1/invites/redeem` — proves the token, binds the redeemer's pubkey into a real grant
- in — `{ token, pubkey, sig }`
- out — `{ collection_id, folder_tag, sealed_grant }`

#### Members channel

`POST /v1/collections/{id}/channel` — durable payloads (contact cards, share offers); persisted,
dedup'd, and pullable exactly like frames
- in — `{ payload_id, ciphertext }`
- out — `{ seq }`

`GET /v1/collections/{id}/channel?after={seq}`
- in — query only
- out — `[ { seq, payload_id, ciphertext } ]`

`POST /v1/collections/{id}/ephemeral` — presence/cursors; relayed to live subscribers, never stored
- in — `{ ciphertext }`
- out — `202`

#### Accounting

`GET /v1/usage`
- in — nothing
- out — `[ { collection_id, frames, frame_bytes, snapshot_bytes, blob_bytes } ]`

### Client core (the Rust facade the shells and web layer call)

| Call | Returns | Purpose |
|------|---------|---------|
| `identity.create()` | identity | new root keypair + recovery phrase (§9) |
| `identity.export_bundle()` | `{ seed, servers }` | QR/string backup & device linking |
| `identity.import_bundle(bundle)` | — | link a device / recover |
| `vault.open(path)` | `VaultHandle` | scan, engine hydrate, start watcher |
| `vault.note(id).open()` | `NoteSession` | lazy oplog hydration |
| `session.apply_local(changeset)` | — | CM6 `update.changes` → ops (§12) |
| `session.remote_changes()` | `stream<changeset>` | remote-tagged CM6 transactions |
| `session.close()` | — | lifecycle `flush_now` (§5) |
| `vault.tree.apply(move_op)` | — | create/rename/move/trash |
| `vault.history(note_id, frontier?)` | text | materialize any version (§15.9) |
| `sync.set_presence(note_id, visible)` | — | drives HOT/WARM/COLD |
| `sync.flush_now(budget_ms)` | — | called at every lifecycle boundary |
| `sync.status()` | `[ { server, collection, mode, unflushed, head_seq, acked_seq } ]` | UI + diagnostics |
| `shares.invite(folder_id, server, role)` | url | mint invite + wrapped key |
| `shares.redeem(url)` | — | join; adds the server to the manifest |
| `shares.offer(contact, folder_id, role)` | — | reciprocal share via members channel |
| `shares.revoke(grant_id)` | — | epoch bump + lazy re-encrypt (§15.1) |
