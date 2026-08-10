# Desktop performance obstacle course

A fixed, deterministic sequence of stress legs run against the **real Tauri desktop app** on a
generated 5000-note vault. Every leg is measured, results are appended locally, and each run is
compared against the previous run on the same machine — so desktop performance becomes a hill to
climb instead of a vibe.

```bash
just perf-course                    # one repetition, seed 1, 5000 notes
just perf-course --reps 3           # three repetitions, headline = median
just perf-course --seed 7 --notes 20000 --keep-vault
```

## What a run does

1. **Ensures the debug binary is fresh** (`tests/lib/desktop-binary.mjs`). The bundled `dist/` must
   contain both `__testSync` and `__perfCourse`; a bundle built before the perf seam existed has
   the first but not the second, and triggers a rebuild. First run therefore pays for a
   `cargo tauri build --debug --no-bundle` — several minutes.
2. **Ensures the pristine vault** exists at `.perf-course-cache/vault-seed<S>-n<N>/`, generating it
   with `generateCourseVault.mjs` if missing. Same seed → byte-identical vault, mtimes included.
3. **Per repetition**: APFS-clones the pristine vault to a throwaway notes dir, launches a fresh
   instance with a fresh data dir (so the search index is cold too), runs every leg in the
   prescribed order, then kills the instance and deletes the clone.
4. **Writes** `perf-results/run-<iso>.json` (fingerprint, per-leg full samples, every drained perf
   event, any skips) and appends one summary line to `perf-results/history.jsonl`.

## The legs

| #   | Leg                        | What it measures                                                                                                                                                                 | Headline                                             |
| --- | -------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| 1   | `cold-start`               | Launch against a full vault: the app's own `startup:notes-loaded` span plus the harness's wall-clock to hooks-ready                                                              | notes loaded (ms)                                    |
| 2   | `jot-first-character`      | Process spawn → Cmd/Ctrl+N → CodeMirror input → two paint frames, failing unless the character is present in a visible editor; its draft is flushed only after the endpoint      | launch → first visible char                          |
| 3   | `open-monster`             | Five opens of the ~2MB `monster` note, each preceded by a medium note so it is a genuine open                                                                                    | monster open p50                                     |
| 4   | `typing-monster`           | 100 single-character `execCommand('insertText')` keystrokes at the end of the monster note, each timed to the second frame after it                                              | keystroke p50                                        |
| 5   | `note-switching`           | Three rounds over ten medium notes; round 1 is first-open, rounds 2–3 are steady state                                                                                           | steady-state open p50                                |
| 6   | `list-scroll`              | Waits for the main thread to recover from leg 4 (reported as `settleAfterTypingMs`), then runs the app's rAF probe while the 5000-row sidebar is animated top→bottom→top over 4s | frame p95 (+ % of frames over 33.4ms, longest stall) |
| 7   | `search-engine`            | `__testSearch.search()` — the real store boundary — five times each on a rare (3 notes), mid (50) and common (2000) planted token                                                | rare-token p50 (+ index warm-up)                     |
| 8   | `search-ui`                | The popup as a user drives it: Cmd/Ctrl+P, then `checklist` typed a character at a time 150ms apart, harvesting `search:query` spans                                             | UI query p50                                         |
| 9   | `typing-under-search-load` | Leg 4 again (60 keystrokes) with a background query every 150ms; the number that matters is the delta against leg 4                                                              | keystroke p50 under load                             |

Every leg asserts its own preconditions and **fails red rather than reporting zero samples**: a
missing `startup:notes-loaded`, a scroll container that is not several screens tall, a typing run
that did not change the document, an index that never returns the planted notes. Leg 8 is the one
leg allowed to record a skip — the popup has no test hook and is driven through synthetic events —
and a skip prints a loud `SKIPPED (reason)` line and is written into the results JSON.

The typing legs get a deliberately huge budget (6s per keystroke). A slow editor is the finding
those legs exist to record, so the run has to survive long enough to print the number; only a
genuinely wedged editor should hit the budget.

## Large-note tag scanning

The prescribed monster note previously exposed a bootstrap hang in tag extraction: the inline-code
pattern used a backreference in `fancy-regex`, whose failure scan became pathologically slow on a
large mixed-markdown body. Inline-code stripping now uses a linear hand-scan locked against the old
pattern's behavior by exhaustive short-input tests and a multi-megabyte regression test. A hang in
leg 1 on a vault containing the monster note is therefore a tag-scanner regression, not an expected
course limitation.

## Reading the results

The run prints a per-leg metric line as each leg finishes, then a summary and — when a comparable
earlier run exists — a comparison table:

```
leg                       metric              previous   current    Δ
cold-start                notes loaded        1820.4 ms  1791.2 ms  -1.6%
open-monster              monster open p50     742.1 ms   803.9 ms  +8.3%
```

`perf-results/history.jsonl` is one JSON object per run. A run is only compared against an entry
with the **same hostname, course version, seed, and note count** — anything else is not the same
measurement. `perf-results/` and `.perf-course-cache/` are gitignored on purpose.

## Caveats that decide whether a number means anything

- **Debug build.** These are `cargo tauri build --debug` numbers. They are useful as a relative
  hill, never as a claim about what shipped users experience.
- **Same machine only.** CPU model, core count, memory, and thermal state all move the numbers. The
  comparison table refuses to cross hostnames for that reason.
- **Cold-start wall clocks include harness work.** The shared launcher discovers the bridge port
  and probes for test hooks every 25ms, so `testHooksReadyMs`/`perfCourseReadyMs` include process,
  bridge, and polling overhead. The in-page `startup:notes-loaded` span is the precise one, and is
  the leg's headline.
- **Other work on the box lands in the numbers.** Nothing pins CPU or disables turbo. Run the
  course twice before believing a small delta.

## The course is prescribed

Changing a leg, its parameters, or the vault contract resets the hill: old history entries measured
different work. `courseContract.mjs` owns `COURSE_VERSION` (currently **2**) and `LEG_ORDER`; the
runner asserts it executed exactly that order. **Bump `COURSE_VERSION` in the same change that
alters a leg or the vault** — history comparison keys on it, so bumping is what stops a new course's
numbers from being silently diffed against the old one's.

## Layout

```
tests/perf-course/
  run.mjs                    orchestration + CLI
  courseContract.mjs         COURSE_VERSION, LEG_ORDER, the calibrated vault
  courseVault.mjs            pristine-vault cache + per-repetition clone
  generateCourseVault.mjs    deterministic vault generator (also a CLI)
  perfCourseProbe.mjs        bridge helpers every leg shares
  perfSamples.mjs            pure statistics (percentile, summaries, deltas)
  courseResults.mjs          fingerprint, results file, history, comparison table
  legs/                      one file per leg (+ the shared typing measurement)
```

The in-app seam the course reads lives in `src/shared/perf/` (`perfEvents.ts` records the spans,
`installPerfCourse.ts` exposes `window.__perfCourse` under the same DEV/`VITE_INCLUDE_TEST_HOOKS`
gate as `__testSync`).
