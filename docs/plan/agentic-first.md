# Agentic-First Harness Roadmap

**Status:** planned, not started (except gap 4 — queued elsewhere, see below)
**Origin:** 2026-07-10 discussion comparing this repo against OpenAI's
"Harness engineering: leveraging Codex in an agent-first world"
(<https://openai.com/index/harness-engineering/>).
**Audience:** a fresh agent session. Everything you need is in this file plus
the pointers it names. Read §0 and §1, pick the next unstarted work item in §7
order, and go.

---

## 0. Thesis

The article's core claim: when agents write the code, the engineering team's
job becomes designing environments, feedback loops, and enforcement so agents
can do reliable work — "the discipline shows up in the scaffolding rather than
the code." We compared FUTO Notes against every practice in the article.

**Where we already match or exceed it** (do not rebuild these):

- Per-worktree isolated app instances: `just qa-claim` device pool, per-slot
  sync servers, `FUTO_NOTES_DATA_DIR`, APFS target cloning — their "bootable
  per git worktree" investment, made under harder constraints (3 platforms,
  real devices).
- Agent-driveable UI: agent-browser, the Tauri MCP bridge, `just cdp-forward`,
  idb/simctl playbooks in the `/verify` skill.
- Behavioral spec as system of record with mechanical staleness checks:
  `docs/spec/` + `spec-gaps-check` closure probes.
- Golden principles: AGENTS.md §6 named mistakes M1–M23, `docs/learnings/`.
- Conformance fixtures locking the TS↔Rust rule port.

**One structural caveat that shapes everything below:** their product is a
single-surface web app on their own infra, where "corrections are cheap" and
minimal merge gates are rational. We ship signed binaries to three platforms
with an updater trust boundary and E2EE user data. Our heavier merge gates and
CRITICAL guards are deliberate — nothing in this plan weakens them.

## 1. The five gaps

1. **AGENTS.md is the anti-pattern the article names.** Ours is ~515 lines of
   encyclopedia; theirs is a ~100-line table of contents pointing into a
   structured `docs/` tree. A giant instruction file crowds out the task,
   makes everything "important" (so nothing is), rots, and can't be
   mechanically verified.
2. **No observability legibility.** No structured logging, metrics, or
   tracing. Agents (and humans) debug sync, editor perf, and native issues by
   print-archaeology (`logcat`, `os_log`, ad-hoc `FutoToolbarDBG` tags).
3. **Nothing runs on a cadence.** All maintenance (spec gardening, drift
   checking, cleanup) is human-initiated. The article runs recurring
   background agents that open small, quickly-reviewable fix-up PRs.
4. **Mechanical enforcement covers only two invariants** (`lint:platform`,
   crate dep-guard). Everything else in AGENTS.md §6/§12 is prose an agent
   must remember under context pressure.
5. **The review loop terminates at a human with no agent-review default.**
   `/slow-review`, ralph-loop, and codex review exist but are manually
   invoked per-MR.

## 2. Gap 1 — AGENTS.md → map + knowledge tree

**Deliverable:** root AGENTS.md shrinks to a ~100–150 line map: what the
project is, the decision procedure for where logic lives (§4), the
stop-and-ask list (§11), and pointers. Everything else moves into indexed
docs:

- §6 named mistakes → `docs/agents/named-mistakes.md` (keep M-numbers; they
  are referenced everywhere).
- §7 per-deliverable quality bars → `docs/agents/quality-bars.md`.
- §12 drift watchlist → stays prose only until R1 (drift registry) lands in
  the arch-hardening plan, then the prose version is deleted in favor of
  `drift-registry.json`.
- Add a top-level `ARCHITECTURE.md`: domains, crate/package layering,
  permitted dependency directions (the §3 map, expanded).
- Add `docs/references/` with llms.txt-style distilled references for the
  dependencies agents wrestle with most: CodeMirror 6, Tauri v2, UniFFI.
- Add a plans lifecycle convention under `docs/plan/`: `active/`,
  `completed/`, and a `tech-debt-tracker.md`. Move existing plans in.

**Keep-it-short rule (must ship in the same change):** add a CI check
(`scripts/agents-md-budget.mjs` or similar, wired into `just check`) that
fails if root AGENTS.md exceeds a line budget (~150). New guidance goes in
the tree, and the map gets a pointer. This is the mechanical enforcement the
article says a monolith can never have.

**Verify:** `just check` green; every pointer in the new AGENTS.md resolves
(the budget script should also validate links); no content lost (diff the
moved sections).

## 3. Gap 2 — Observability: the instance journal (flagship new work)

**What it is:** every app instance writes a structured JSONL event journal of
what it actually did at runtime. This is *not* a test harness — prescripted
scenarios already exist (`tests/cross-platform-sync.mjs`) and L2-1 of the
arch-hardening plan extends them. The journal makes **unscripted real runs**
reconstructable after the fact. The worst historical sync incidents
(conflict-copy spam, the 1081-object combinatorial explosion) came from usage
patterns nobody scripted and were diagnosed by forensic archaeology; the
journal turns those investigations into queries.

### 3.1 Design decisions (settled — don't relitigate)

- **Writer lives in the Rust core** (one implementation, three shells).
  Suggested crate placement: a small `journal` module in `futo-notes-core`
  or a sibling crate; FFI-exposed so native shells and the sync crate share
  it.
- **Format:** JSONL, one event per line, stable schema with an event `type`
  discriminator and a schema version field. `jq` is the fallback query tool
  by design.
- **Location:** app data dir, NEVER inside the vault (must not sync, must not
  pollute notes):
  - Desktop: `~/.local/share/com.futo.notes(.dev)/journal/`
  - iOS: app container `Library/Application Support/journal/`
  - Android: `filesDir/journal/`
- **Retention:** size-capped ring (~20MB, oldest file dropped).
- **Privacy:** local-only, never uploaded, opt-in export only. Events may
  reference note IDs/paths; that data does not leave the device.
- **Perf (M5 is sacred):** the writer must never block typing or sync —
  buffered/async writes, drop-on-overflow rather than backpressure.
- **Worktree isolation is free:** dev builds already resolve per-worktree
  data roots, so each agent instance journals into its own sandbox — the
  article's "ephemeral per-worktree observability" without a stack.
- **Explicit non-goals:** no Loki/Prometheus/Grafana, no trends database, no
  telemetry upload. Artifacts + the budget ratchet (3.3) cover "did we
  regress". JSONL means a fleet-side trends system can be added later without
  client changes.

### 3.2 Event streams, in build order

1. **Sync runs** (biggest win). One record per `run_sync` execution: trigger
   (manual/live/SSE/poll), phase timings (push/pull/reconcile), counts
   (pushed, pulled, conflicts, oversize-skips, tombstones), version
   watermarks before/after, and **per-file reconcile decisions with the
   reason**. Instrument `crates/futo-notes-sync`. Bonus: the cross-platform
   harness and the future L2-1 simulator get better assertions for free —
   tests can assert on journal contents ("exactly one push, zero conflict
   decisions") instead of only end-state files.
2. **Editor latency + startup.** Keystroke→render p95, save debounce timings,
   decoration recompute cost; startup phases (time to `initialized = true`,
   first list paint, scan duration). Makes M1/M5 measurable: "typing latency
   stays under 16ms while the indexer runs" becomes a checkable assertion.
   These events originate in TS — either a thin journal shim over a Tauri
   command/FFI call, or a web-side writer that lands in the same directory;
   decide when implementing, keep the file format identical.
3. **Watcher events:** seen vs suppressed vs acted-on (the suppression map is
   a standing bug source and currently invisible).
4. **Bridge + FFI traffic** (debug builds at minimum). Both directions of
   futoBridge, FFI call/duration/error, stamped with the Rust build hash.
   What it buys: four-layer fault localization (WebView JS → bridge → native
   host → Rust; one look shows which hop dropped the message), turns M21
   "suspect the tool before the app" from a heuristic into a lookup (no
   bridge message ⇒ synthetic tap never landed), makes M9 stale-bindings
   visible in one line (build hash mismatch), and catches M10 one-platform
   handling by diffing iOS vs Android traces of the same story. Note
   `just emu-logs` already greps hand-rolled `FutoToolbarDBG`/`FutoBridgeDBG`
   tags — this systematizes and replaces them.

### 3.3 Access + assertion surfaces

- `just journal` query helper (desktop; small CLI or jq recipes).
- Debug-build hook alongside `window.__testSync` and/or an MCP bridge command
  so agents query in-session.
- Native pull paths documented in the `/verify` skill playbooks
  (`simctl get_app_container`, `adb`).
- **`perf-budgets.json`** checked in (same ratchet pattern as the
  arch-hardening plan's `debt-ratchet.json`): current budget per metric;
  CI red if a measured run exceeds it; changing a budget requires touching
  the file. Budgets are the durable promise; per-run numbers are CI
  artifacts.
- Nightly fleet legs (arch-hardening L2-3) upload instance journals as run
  artifacts — a failure arrives with its flight recorder attached.

**Verify (per stream):** unit tests on the writer (rotation, capping,
non-blocking); a harness scenario asserting journal contents for stream 1;
`docs/spec/sync.md` / relevant spec lines updated (M19).

## 4. Gap 3 — Scheduled overnight agents (this machine → fleet)

**First job: the doc/drift gardener.** Nightly on this machine via the
Claude Code schedule/cron facility:

1. Run `just spec-gaps-check` closure probes; grep the §12 drift watchlist;
   check `docs/learnings/` and `docs/plan/` for references to files/commands
   that no longer exist.
2. If (and only if) there's a real diff: fix it in a **dedicated worktree**
   (never the user's checkout) and open one small MR. No diff → no MR, log
   and exit.
3. MRs must be the under-a-minute-review kind: docs, regenerated files,
   registry updates. Never behavior changes.

Chosen first because it's read-mostly (safe unattended), and it exercises the
full schedule→work→MR loop cheaply before expensive jobs sit behind it.

**Practical needs:** `$GITLAB_TOKEN` available to the scheduled session; a
dedicated long-lived worktree; the machine awake overnight.

**Second job (gap 5, same pattern):** nightly `/slow-review` pass over open
MRs, posting findings as MR comments. Never auto-merges, never approves —
review gates stay human per §0.

**Migration path:** once both run reliably here, move to the
`../manifest-inventory` fleet — this is already the trajectory of the
arch-hardening plan's **L2-3** (nightly sync simulation, device editor
conformance, `/verify-specs`, morning Zulip triage). The gardener and the
review pass become two more legs of that nightly matrix, and the morning
triage digest is where all of it converges.

## 5. Gap 4 — mechanical enforcement: ALREADY QUEUED ELSEWHERE

Covered by `~/Developer/futo-notes-arch-hardening/docs/plan/architecture-hardening.md`
(read its §10/§11 before touching any of it): L2-4 cheap gates (command
reachability, real platform lint, constants conformance, bridge coverage) and
Layer 3 ratchets R1–R5 (drift registry, ratchet counters, paved roads,
incident→executable-check, monthly audit). **Do not duplicate that work
here.** Two article-inspired additions to fold in when those land:

- Write **remediation instructions into lint/gate failure messages** — the
  error text is agent context; say how to fix, not just what's wrong. Cheap
  to add to `drift-check.mjs` and every ratchet failure.
- A **structured-logging taste lint** becomes possible once the journal
  schema (§3) exists — new ad-hoc debug tags in native code should point at
  the journal instead.

## 6. Explicitly rejected (don't re-propose)

- Loki/Prometheus/Grafana or any hosted observability stack for the clients.
- Telemetry upload of any kind — journals are local-only.
- Weakening merge gates / agent self-merge of behavior changes — our
  release-cost profile (signed binaries, E2EE data, updater trust boundary)
  is not the article's. Automerge is only ever on the table for mechanical
  MRs (fixture regens, generated files), and only after the gardener has a
  track record.
- A long-term metrics/trends database — revisit only if nightly yield
  justifies it.

## 7. Sequencing

1. **§3 stream 1 — sync journal** (new capability; highest historical pain).
2. **§4 gardener scheduled on this machine** (cheap, unlocks the cadence
   pattern; can run in parallel with 1).
3. **§2 AGENTS.md restructure + line-budget check** (compounds everything;
   user said "I'll have you fix this later" — confirm timing with Justin
   before starting).
4. **§3 streams 2–4** (latency/startup, watcher, bridge/FFI) +
   `perf-budgets.json`.
5. **§4 second job — scheduled `/slow-review`.**
6. **§5 additions** ride the arch-hardening packets, not this plan.

Each item lands as its own small MR per repo convention. Every behavior
change updates `docs/spec/` in the same change (M19); every new CI gate goes
into `release:gate.needs` same-commit (M14).
