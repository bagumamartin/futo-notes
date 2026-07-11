# Nightly doc/drift gardener — job definition

**Origin:** `docs/plan/agentic-first.md` §4, first scheduled job.
**Executor:** a Claude Code session on Justin's machine, fired nightly by a
scheduler. This file is the complete job — a fresh session should be able to
run it from this file alone.

## Ground rules (read first)

- **Work ONLY in the dedicated worktree** `~/Developer/futo-notes-gardener`
  (branch `gardener/base`). Never touch `~/Developer/futo-notes` or any other
  checkout.
- **Docs, generated files, and registries only.** Never behavior changes,
  never code, never anything on the AGENTS.md §11 stop-and-ask list, never a
  CRITICAL guard. If a finding implies a code change, *report* it (in the MR
  description or the run log) — do not fix it.
- **No diff → no MR.** Log "gardener: no findings" and stop. An empty MR is a
  failure of this job.
- **At most one MR per run**, containing only under-a-minute-review changes.
- Never merge, never approve, never tag, never post to Zulip.

## Steps

1. **Reset the worktree to fresh main.**
   ```bash
   cd ~/Developer/futo-notes-gardener
   git fetch origin main
   git checkout gardener/base && git reset --hard origin/main
   pnpm install   # cheap when warm; needed for tsx/spec scripts
   ```
2. **Run the checks** (collect findings from all four; don't stop at the first):
   - a. `node scripts/spec-gaps.mjs --check` — GAPS.md staleness + closure
     probes. A firing closure probe means a recorded gap looks implemented:
     verify the evidence in the code, then update the spec's `> **Gap:**`
     note and regenerate (`node scripts/spec-gaps.mjs --write`).
   - b. `pnpm exec tsx scripts/gen-toolbar-spec.ts --check` — regenerate with
     `--write` if drifted.
   - c. **Drift watchlist spot-check** (AGENTS.md §12 "Not locked" list):
     confirm the multi-copy invariants still agree — image-extension sets,
     note sort order, default notes-root triple, `SyncSummary` shape,
     `validateServerUrl` ×3. Only the shared/core fields must match —
     layer-specific extras (e.g. `SyncSummary`'s per-layer fields) are by
     design, not drift. A real mismatch is a *report-only* finding (fixing
     it is a code change).
   - d. **Dead references:** scan `docs/learnings/*.md`, `docs/plan/*.md`,
     `docs/spec/*.md`, and root `AGENTS.md` for referenced repo file paths,
     `just` recipes, and `scripts/*` entries that no longer exist. Fix the
     doc (update or annotate the stale pointer). Be conservative — these are
     NOT findings: external paths (`~/Developer/...`), URLs, historical
     postmortem references ("this file used to..." / "later deleted" /
     dated snapshots), brace/glob/`<placeholder>` tokens, crate-root-relative
     paths in per-crate docs (e.g. `src/sync/` meaning a path under a crate),
     explicit branch references, gitignored generated paths, and intentional
     negative references ("do not create X"). Expect a high candidate:real
     ratio (~30:1 observed); triage each candidate by reading its context.
3. **No findings?** Print a one-line summary and stop.
4. **Findings → one small MR:**
   - **Dedup first:** list open MRs titled `[gardener]` via the GitLab API.
     Any finding already fixed by an open gardener MR is not a finding —
     drop it (log it) rather than opening a duplicate. If nothing remains,
     stop as in step 3.
   ```bash
   git checkout -b chore/gardener-$(date +%Y-%m-%d) origin/main
   ```
   - Apply only the doc/regen fixes; re-run the checks from step 2a/2b to
     confirm green. If a regenerated (non-doc) file changed, also run
     `pnpm run format:check` on the changed files.
   - Commit per repo convention (`docs(gardener): ...` or
     `chore(gardener): ...`), body listing each finding and how it was
     verified.
   - Push and open an MR against `main` via the GitLab API
     (`$GITLAB_TOKEN`; project `futo-notes%2Ffuto-notes`), title prefixed
     `[gardener]`, description = findings list + "review time: <1 min"
     rationale. Report-only findings (2c, code-change-shaped ones) go in the
     MR description under "Needs a human/agent decision", or — if there is
     no MR — in the run log.
5. **If `$GITLAB_TOKEN` is missing or push fails:** leave the branch + commit
   in the worktree, log what happened, stop. Never retry with different
   credentials.

## Dry-run mode

When invoked with "DRY RUN": do everything through the local commit
(steps 1–4), but do **not** push and do **not** open an MR. Report the full
diff and the would-be MR description instead.
