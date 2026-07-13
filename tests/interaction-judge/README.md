# Android interaction judge (phase 1)

A side-by-side harness that drives the **native editor** and the **CM6 webview
editor** — the same app, pref-flipped — with **identical real input events** and
diffs the *interaction* outcome (scroll physics, tap targets, caret behaviour).
Inspired by `factory/` (scenario corpus → drive both → structural diff →
report), but aimed at the interaction layer the factory never covered.

The CM6 webview is the **oracle**: for each scenario the native leg is compared
against it, and a scenario "reproduces a bug" when the native leg diverges while
CM6 baselines clean.

## Run loop

For each scenario, for each leg (`cm6` oracle first, then `native`):

1. **Seed** the note — write `_judge-<scenario>.md` into the app's vault via
   `adb push` (the vault dir already exists because the app created it; scoped
   storage hides *shell-created dirs* from the app, not files pushed into an
   app-created one). Removed again after the run.
2. **Flip** `native_editor_enabled` in `shared_prefs/futo_prefs.xml` via
   `run-as` — **force-stop first** (the pref is read at screen composition, and
   a live app rewrites the file on exit). Edited in place (base64 round-trip) so
   `storage_mode` and everything else survive.
3. **Launch** and **open** the note — poll `uiautomator dump` for the row by
   exact title, tap its centre, then wait until the right editor registers with
   the state hook.
4. **Drive + capture** — inject identical `adb shell input` gestures; sample
   state (native via the ContentProvider, CM6 via CDP) before/during/after.
5. **Diff** native vs CM6 → divergences + diagnostics.

Results land in `captures/last-run.json` (raw scroll curves + rects + logcat)
and a divergence report on stdout.

## Two state sources

- **Native** — a **read-only debug ContentProvider**, `content://<pkg>.debug/
  editor` (registered in `apps/android/app/src/debug/` only, so it never ships).
  Reports selection (UTF-16 offsets), engine `textHash`, `scrollY`, first/last
  visible doc line, caret + line-N **screen rects**, container origin, and
  `divergenceCount`. `?line=N` adds line N's rect; `?scroll=1&ms=&interval=`
  returns a main-thread **burst of scroll samples** (one adb call → a
  high-resolution native scroll curve). It reports geometry + hashes only, never
  note text. The active editor View publishes itself via `EditorDebugRegistry`
  (`apps/android/.../editor/`, `BuildConfig.DEBUG` only).
- **CM6** — over **CDP** (`webview_devtools_remote_<pid>` forwarded to a local
  port). The prod embed exposes no `getView`/`__driver`, so the runner reaches
  the live `EditorView` through CM6's `.cm-content.cmTile.view` DOM
  back-pointer. Screen mapping: `container_origin + clientRect × devicePixelRatio`
  (the container origin comes from the same provider).

## The three scenarios

| Scenario | Gesture | Native (bug) | CM6 (oracle) |
|---|---|---|---|
| `fling-friction` | 3 identical downward flings on a 2,500-line note | travels **~7%** as far (peak fling velocity ~5.9 vs ~68 css/ms) | flings far, stable across repeats |
| `checkbox-toggle` | tap the first `- [ ]` checkbox | tap **places the caret**, doc unchanged (0 edit events) | toggles to `- [x]` |
| `caret-scroll` | place caret on line 10, fling down ×2 then up ×2 | selection **offset drifts** on scroll (e.g. 612→1977→1358); caret stays in-viewport while its line scrolls off | offset held; caret rect leaves the viewport and re-anchors on return |

Travel is normalised to CSS px (native device-px ÷ dpr) so the legs compare.

## Running it

```bash
node tests/interaction-judge/run.mjs                 # all scenarios
node tests/interaction-judge/run.mjs --only fling-friction
node tests/interaction-judge/run.mjs --serial <id>   # default: the Pixel 7a
node tests/interaction-judge/run.mjs --keep          # leave _judge-*.md on device
```

The state hook must be present in the installed build:

```bash
cd apps/android && ANDROID_SERIAL=<id> ./gradlew :app:installDebug
```

Exit code `0` when every scenario ran (phase-1 "green" = it produced a
native-vs-CM6 split), `2` on an infra error. Wake/unlock the device first
(`adb shell input keyevent KEYCODE_WAKEUP`).

## Diagnostics captured (not fixed)

- **fling** — curve shape → `frictionClass`: *uniformly-slower* (native never
  reaches CM6 peak velocity → ViewConfiguration fling velocity / nested-scroll
  interception) vs *truncated-fling* (comparable peak, momentum dies early →
  frame-steal). Plus per-leg raw curves + native logcat.
- **checkbox** — where the tap went (caret offset it moved to) and whether any
  `edit @` mirror event fired (0 = no doc mutation → dead widget).
- **caret-scroll** — whether an edit fired during the scroll (0 edits + offset
  drift ⇒ the drift is a *selection* change, i.e. `onSelectionChanged` firing
  on scroll, not a text edit).

## Known limitations

- The CM6 caret in `caret-scroll` is placed **programmatically** (real taps
  can't be aimed at a specific line — focusing raises the IME, which shifts the
  visual viewport). The native leg tap-places. The invariant under test (scroll
  must not move the selection) is independent of how the caret was placed.
- Reaching the CM6 view via `.cmTile.view` is a CM6 internal (`.cmView` is tried
  as a fallback); it may need updating on a CM6 major bump.
- One device at a time; always pass `-s <serial>` (adb forward ports are
  machine-global). CDP needs a debug build (`setWebContentsDebuggingEnabled`).
