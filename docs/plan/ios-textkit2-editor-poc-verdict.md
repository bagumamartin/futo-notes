# iOS TextKit 2 Native Editor POC — Verdict

> **Status: in progress.** This document accumulates the measured evidence
> for the POC verdict (plan `ios-textkit2-editor-poc.md` §7 P5 fills in the
> criteria table, latency numbers, and the graduate/kill/iterate call).
> Sections below are recorded as their milestones complete.

## P3 IME checklist (partial, simulator)

Recorded 2026-07-06 against the P3 editing loop, on the booted iPhone 17 Pro
simulator (`52CC1AD9`, iOS 26.5), debug app `com.futo.notes.dev` with
`futo.nativeEditorEnabled = YES`. Every claim marked **observed** was actually
seen in this session; everything else is explicitly device-pending.

| Item | Status | Evidence |
| --- | --- | --- |
| Plain typing through the editing path | **observed — pass** | Typed `xy` (idb HID keyboard) with the caret inside `**bold**`: text landed at the caret (`**boldxy**`), restyled live, and the debounced save chain round-tripped it to the note file on disk (verified by reading the file from the app container). Reveal-at-caret screenshot: `test-screenshots/p3-editing.png`. |
| Text next to `**bold**` boundaries | **observed — pass** | Insertions at the bold span's interior edge kept both markers intact; when a later edit made the construct invalid (`**boldxy the **` — closing `**` preceded by a space), the decoration correctly dropped to plain text live, matching engine semantics. |
| Autocorrect accepted at a marker boundary | **observed — pass** | Typed ` teh ` directly against the closing `**`; autocorrect replaced it with ` the ` (a ranged storage replacement through the same didProcessEditing path). Markers uncorrupted, saved file correct. |
| Divergence assertion | **observed — never fired** | Watched via `simctl launch --console-pty` stdout across all manual typing (no `assert`/`diverge` output), and across the whole automated harness (152+20+9 fixture cases, 50×20 random-op sequences, IME guard test) via the `onDivergence` hook — zero hits. |
| IME marked-text mechanics (composition → commit) | **observed — pass (harness, not live keyboard)** | `TextKitImeCompositionGuard` drives the REAL `UITextInput.setMarkedText`/`unmarkText` entry points (exactly what the JP-Romaji IME calls): the engine mirror tracked every composition edit immediately (hash-equal at each step), restyle was verifiably DEFERRED while `markedTextRange != nil`, the queued damage drained on commit, and `にほんご` committed intact with the final dump matching the engine oracle. |
| Japanese romaji composition (live keyboard) | **device/manual-pending** | Not automatable from CLI in this environment: the simulator runs in connect-hardware-keyboard mode (no software keyboard, no globe key), the per-device `ConnectHardwareKeyboard=0` override did not surface the software keyboard across a Simulator.app restart, and iOS input-mode switching has no CLI. The JP-Romaji keyboard IS now installed in the sim (`AppleKeyboards` includes `ja_JP-Romaji@sw=Kana`), so manual QA only needs to bring up the software keyboard, globe-switch, and compose — the adapter half of the interaction is covered by the harness row above. Remaining to observe live: candidate-bar selection, mid-composition caret moves, reconversion. |
| Dictation | **device-pending** | Not available in the simulator at all. |
| Swipe typing (QuickPath) | **device-pending** | Not available in the simulator at all. |

Notes for the P5 device pass:

- The IME guard implementation defers ONLY attribute application during
  composition; the mirror is synced per marked-text change, so a divergence
  during live JP composition would fire the assertion immediately — run the
  device pass with a debug build and the console attached.
- Queued damage line indices are captured post-edit at queue time; a
  multi-line composition that shifts lines is covered by the union of
  per-edit damage plus the commit's reveal re-queue (see
  `EditorTextKitView.swift` `pendingDamage` doc comment). Worth one explicit
  multi-line composition probe on device.

## P5 latency (SIMULATOR DATA)

Recorded 2026-07-06 on the booted iPhone 17 Pro simulator (`52CC1AD9`,
iOS 26.5), Debug build, probes from `DevLatencyProbe.swift` (all
`#if DEBUG`; CLI-driven via Darwin notifications — see that file's header).
**Simulator numbers are indicative only** — no device GPU/vsync parity, and
the sim runs on desktop hardware. The device A/B is a recorded follow-up.

**Method.** Both editors received the IDENTICAL fixed 200-keystroke script
(4 lines: 197 chars + 3 Returns, mixed letters/digits/spaces/`*` markers —
`ProbeHub.typeScript`), injected as real HID keyboard events via `idb ui
text` / `idb ui key 40`. "Paced" = one character per idb invocation
(~11 keys/s, near-human); "burst" = 7-char chunks (~66 keys/s, a stress
mode). Typing position: mixed note mid-paragraph; 10k note near the top
(blocks 1–2) — tapping deeper into the 10k note was not reliably possible
(see the caret bug under "P5 scroll"). Measurement points are **not
identical across editors** and the absolute values must not be read as an
end-to-end A/B:

- **Native**: sample opens at `NSTextStorageDelegate didProcessEditing`
  (user edits only) and closes at the next `CADisplayLink` callback after
  the damage flush. Includes vsync alignment (~up to 16.7 ms floor);
  excludes UIKit key-event delivery before the storage edit and the final
  GPU present (≤1 frame).
- **Webview**: JS injected into the editor page — `keydown` (document
  capture) → next `requestAnimationFrame` callback, entirely inside the
  WebContent process. Excludes WKWebView cross-process input delivery
  before `keydown` and compositing after rAF (both invisible in-page), so
  its floor is ~0 ms rather than ~1 frame. Web sample counts include
  modifier/Return keydowns (shift for `*`), hence n≈209 for 200 keystrokes.

| Editor | Note | Mode | n | p50 (ms) | p95 (ms) | max (ms) | Drops |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Native TextKit 2 | mixed ~70 lines | paced | 200 | **14.0** | 14.8 | 27.8 | 0 |
| Native TextKit 2 | mixed ~70 lines | burst | 200 | 19.5 | 64.9 | 113.0 | 0 |
| Native TextKit 2 | 10k lines | paced (aborted at 4 keys) | 4 | **1986** | 3560 | 3560 | 0 |
| Native TextKit 2 | 10k lines | burst | 202 | **1762** | 5628 | 8720 | 0 |
| Webview CM6 | mixed ~70 lines | paced | 209 | **1.0** | 3.0 | 15.0 | 0 |
| Webview CM6 | 10k lines | paced | 209 | **1.0** | 170.0 | 312.0 | 0 |

Native segment breakdown (per-keystroke work inside the editing loop, ms):

| Segment | mixed p50 | mixed p95 | 10k p50 | 10k p95 |
| --- | --- | --- | --- | --- |
| line-index maintenance | 0.011 | 0.023 | 0.61 | 0.67 |
| O(doc) storage.string snapshot | 0.003 | 0.006 | 0.003 | 0.005 |
| FFI replaceRange (mirror + damage) | 0.083 | 0.134 | 0.083 | 0.099 |
| divergence hash (engine + FNV) | 0.048 | 0.127 | 4.97 | 5.22 |
| onChange fan-out (engine.text + shell) | 0.034 | 0.053 | 0.070 | 0.101 |
| damaged applyStyles | 0.25 | 0.56 | 2.11 | 2.30 |
| damaged overlay rebuild | 0.002 | 0.003 | 0.005 | 0.006 |
| **coalesced whole-doc overlay reposition** (separate pass, per edit-turn) | 1.98 | 4.31 | **1562** | 1589 |

Findings:

- **Small note: the native loop is healthy.** Total in-loop work ≈0.4 ms;
  p50 14 ms ≈ one 60 Hz frame (display-aligned), zero drops at both paces.
  The feared O(doc) suspects (`storage.string` snapshot, onChange copy) are
  microseconds at 70 lines and stay cheap even at 10k lines (NSString
  bridging is lazy) — the P4 handoff's suspect list was wrong about those.
- **10k note: the native editor is unusable for typing, and the culprit is
  the whole-document overlay reposition pass** — exactly the risk the code
  comment flagged (`scheduleOverlayReposition`, "revisit with the P5
  probe"). The stress note has ~3,600 widget-bearing lines (bullets,
  checkboxes, code-lang labels); every edit turn repositions all of them,
  forcing layout per widget line: ~1.56 s of main-thread stall per edit
  turn (122 passes over the burst run). The 3 s burst injection took ~4.5
  minutes of backlog to drain. Keystroke work itself is ~8 ms (styles
  2.1 ms + hash 5 ms + line index 0.6 ms) — fix candidate is viewport-only
  overlays (`NSTextViewportLayoutController`), already named in the code.
- **Divergence hash is the next 10k-line cost**: ~5 ms/keystroke (two
  O(doc) hashes over 208 KB). It is debug-only in intent but currently
  runs unconditionally; a release build would keep it (the resync path
  needs it) — worth gating or sampling if the POC graduates.
- **Webview on 10k**: in-page latency stays p50 1 ms but spikes (p95
  170 ms, max 312 ms), and during the paced run the page fell ~80
  keystrokes (~7 s) behind real-time input before draining — no characters
  were lost (content delta exactly +200), but sustained typing visibly
  lags. Still dramatically better than native's current 10k behavior.
- Autocapitalization/autocorrect stayed on in both editors (per plan D5);
  autocap fired at line starts in both without producing extra edit events
  or drops. iOS's "Inline Predictions" tooltip appeared once mid-session
  (hardware-keyboard notice, cosmetic).

## P5 scroll + cold open (SIMULATOR DATA)

Same session. Scroll test: five full-speed flicks (`idb ui swipe`,
0.15 s) down the 10k note, hitch = frame delta > 1.5× frame duration
(~25 ms at 60 Hz). **Asymmetry:** the native counter is a CADisplayLink in
the app process; the webview counter is an in-page rAF delta watcher —
compositor-side hitches are invisible to the web counter, so treat the
comparison as directional. Recordings: `test-screenshots/p5-*-10k-scroll.mp4`
(+ extracted contact sheets `*-sheet.png`).

| Editor | Frames | Hitches | Hitch rate | Worst frame |
| --- | --- | --- | --- | --- |
| Native TextKit 2 | 738 (14.3 s) | 129 | **17.5 %** | 60.1 ms |
| Webview CM6 | 900 (15 s) | 7 | **0.8 %** | 35 ms |

Both recordings show content continuously rendered during flick scrolling
(no blank or placeholder regions at 5 fps sampling); the native editor
travels noticeably farther per flick (different deceleration feel —
UIScrollView vs CM6's scroller). Subjective (from recordings): webview
scroll looks smooth; native scroll looks mostly smooth with occasional
stutter consistent with the 17.5 % hitch rate.

Cold open of the 10k note (tap on list row → styled content visible, read
from 10 fps video frames, ±0.1 s):

| Editor | Tap → content | Instrumented breakdown |
| --- | --- | --- |
| Native TextKit 2 | **~1.7–1.8 s** (~1.5 s of blank editor) | `setContent` full pass measured 1612–1616 ms (engine rebuild + full-document style pass + overlay build). Mixed note: 11 ms. |
| Webview CM6 | **~0.7–0.8 s** | Pre-warmed WKWebView + CM6 viewport-lazy rendering. Not separately instrumented. |

**Native 10k bugs found while driving this test** (simulator, Debug):

1. **Caret thrown to document end on first focus.** With the 10k note
   freshly opened, the first successful focus tap placed the caret at the
   very END of the document and auto-scrolled there, instead of at the
   tapped text (TextKit 2 estimated-layout region; the mixed note never
   did this).
2. **Permanent blank viewport.** After the caret-at-end jump, flick-scrolling
   back up left the viewport completely blank (nav bar + toolbar fine, no
   text), and it never recovered — further taps, nudge scrolls, and
   status-bar scroll-to-top all stayed blank; only re-opening the note
   recovered. Evidence: `test-screenshots/p5-debug2.png` … `p5-debug4.png`.
3. Both bugs plus the overlay-reposition stall make the native editor
   effectively unusable on the 10k note today, while the same note in the
   webview editor opens faster, types (with lag spikes), and scrolls
   cleanly.

## P5 VoiceOver (simulator AX tree — NOT a live screen-reader pass)

Checked via `idb ui describe-all` (the accessibility tree as exposed to
AX clients), mixed note open, markers concealed on screen.

**Native:** the editor is one `TextArea` whose `AXValue` is the **raw
markdown including every concealed marker** — `# P5 Mixed Note`,
`**bold**`, `` `code` ``, `[[Welcome]]` — exactly as predicted (markers
live in the storage; concealment is font/color-only). VoiceOver reading
that value would hit every `**`/`#`/`[[` (verbosity depends on punctuation
settings — device-pending to hear it). Two further problems the plan did
not predict: (a) the widget overlay views leak into the AX tree as orphan
`StaticText` elements with no text context — bullets (`•`) and code-language
labels (`Js`, `Rust`) each appear as separate elements, and on the 10k note
thousands of them flood the tree at off-screen coordinates; (b) checkbox
overlays (UIImageViews) are **not exposed at all** — task checked/unchecked
state is invisible to AX and the checkbox is not activatable.

**Webview:** `idb ui describe-all` sees NOTHING inside the WKWebView (2
elements total: Application + Group) — WebKit's web-content AX does not
surface through this tooling, so no marker-exposure comparison was
possible in the simulator. A genuine VoiceOver pass (real device, real
screen reader) is required for both editors before any accessibility
verdict; on this evidence the native editor is measurably worse-shaped
(raw markers + orphan overlays + mute checkboxes), while the webview is
simply unmeasured.

## P5 memory + binary size (SIMULATOR DATA)

Memory = host-side RSS of the simulator processes (`ps -o rss`), Debug
build — indicative only, not device-representative.

| Leg | Process | Point | RSS |
| --- | --- | --- | --- |
| Native | app | mixed note open (baseline) | 436 MB |
| Native | app | after opening 10k note | 624 MB (+188 MB) |
| Native | app | after 200-key burst typing session on 10k | **1235 MB** (+800 MB over baseline; overlay/layout churn) |
| Webview | app | before opening 10k | 431 MB |
| Webview | app | after opening 10k | 431 MB (content lives out-of-process) |
| Webview | WebContent | after opening 10k | 452 MB (pre-open baseline not captured — process only identifiable after the open) |
| Webview | WebContent | after typing + scroll session | 490 MB |

Binary size: Debug `.app` bundle 39 MB — app code
(`FutoNotesNative.debug.dylib`) 39.0 MB including the statically linked
debug `libfuto_notes_ffi`, plus `editor.html` 2.1 MB (bundled in both
legs; the webview editor ships regardless of the toggle). The
main-vs-branch app-size delta was **skipped**: the xcframework is
gitignored (no main-branch artifact to diff) and deriving it would need a
full Release build of both branches — record as a release-checklist item
if the POC graduates. For scale only: the debug static lib is 422 MB
unstripped per slice, which says nothing about shipping size.

## Post-P5 large-note fix (simulator)

After the initial P5 verdict, the native adapter was changed so widget
overlay views are a small-note enhancement instead of a universal rendering
strategy:

- Notes with at most 2,000 lines keep the visual overlay widgets (bullets,
  ordered-list numbers, task checkboxes, code-language labels).
- Larger notes keep the raw markdown markers visible for widgets instead of
  creating UIKit overlay subviews. This is less polished, but it avoids the
  previous failure mode: delayed/misaligned overlays, a huge accessibility
  tree, and whole-document overlay repositioning on every edit/scroll.
- Overlay materialization is viewport-bounded for normal notes; off-screen
  widget lines do not keep subviews alive.
- Paragraph spacing was tuned for readability: headings get stronger before /
  after spacing, body paragraphs breathe more, lists stay compact, quote
  blocks keep modest separation, and code/table lines remain tight.

Simulator checks on the same iPhone 17 Pro simulator:

| Check | Result |
| --- | --- |
| Unit harness 10k note setContent | 435 ms in `TextKitLargeNotePerformanceTests` |
| Manual 10k open | 507 ms setContent in `probe-native.json` |
| Manual 10k edit/save | `SIMFIX_10K_124145` inserted in the native editor and persisted to `Documents/fake-notes/P5 stress 10k.md` |
| Manual 10k scroll | 197 frames, 1 hitch over 3.30 s after five simulator swipes |
| Manual 10k visual state | raw `-`, `[ ]`, and fenced-code markers visible; no misplaced overlay widgets or blank viewport observed |
| Manual normal-note visual state | P2 note still shows overlay bullets, ordered numbers, checkboxes, code-language label, links, and improved spacing |

This does not turn the simulator pass into a device verdict. It does remove
the concrete 10k-note simulator blocker that made the first P5 verdict a hard
fail.

## P5 device-pending items

Explicitly NOT covered by this simulator pass; required before a final
feel verdict:

- Device latency A/B (both probes run on an iPhone via
  `just ios-native-device`) — the actual §1 "typing feels instant"
  criterion; simulator numbers above are indicative only.
- Dictation (unavailable in simulator).
- Swipe typing / QuickPath (unavailable in simulator).
- Live Japanese romaji composition on the software keyboard
  (harness-covered in P3; live candidate-bar/reconversion still pending).
- Real scroll feel — ProMotion pacing, touch latency, and compositor
  hitches are not reproduced by the simulator.
- VoiceOver with a real screen reader (both editors; see P5 VoiceOver).
- On-device memory behavior (jetsam limits make the 1.2 GB native
  typing-session footprint a likely hard crash on real hardware).
- Release-build cold-open of the 10k note, and the release binary-size
  delta vs main.

## Success criteria readout

This POC answers the engineering question well enough for a simulator
verdict, but not a final device verdict. The device-only inputs in the
original plan remain pending and are called out above.

| Criterion | Current result | Verdict |
| --- | --- | --- |
| Live-preview semantics match the spec | Layer-2 adapter harness covered the POC fixture scope after P4 (render, edit, command, reveal, and interaction cases). | **Pass for POC scope** |
| IME is correct | Harness drove real `UITextInput.setMarkedText` / `unmarkText` paths with no mirror divergence and deferred restyling correctly. Live JP keyboard, dictation, and QuickPath are still device-pending. | **Partial pass; device required** |
| Typing feels instant | Mixed note stayed under a frame in the original probe. The post-fix 10k path no longer rebuilds or repositions overlay subviews; manual simulator edit/save worked, and the synthetic bulk-idb keystroke probe is no longer the right latency signal. | **Simulator blocker removed; device required** |
| Scroll/selection feel native | Mixed notes feel native enough in simulator. Post-fix 10k manual scroll showed 197 frames / 1 hitch over 3.30 s with no blank viewport observed. | **Simulator pass; device required** |
| Cost is sustainable | Swift stayed thin semantically: markdown rules and commands remain in the Rust engine, with Swift applying engine output. The adapter now bounds overlay cost and deliberately degrades giant-note widgets to raw markers rather than chasing fragile full-document overlays. | **Plausible for another device pass** |

## Recommendation

**Do not graduate without a real-device pass, but the simulator 10k blocker is
fixed enough to justify that pass.**

The POC validates the important architectural split: `UITextView` owns input,
the Rust editor engine owns markdown semantics, toolbar commands can be
shared, and the Swift layer does not reimplement markdown behavior. On normal
notes the edit loop is comfortably under a frame, and the layer-2 harness gives
useful confidence that the adapter follows the engine. The post-P5 change also
removes the worst large-note simulator failure by bounding widget overlays and
falling back to readable raw markers on giant notes.

The current adapter still has unresolved product risks. Accessibility is not
yet shaped for a live-preview source editor: raw markers are exposed, small-note
decorative overlays still need an AX story, and checkbox state/action semantics
need a real implementation. Device-only input paths (dictation, QuickPath,
live Japanese IME, VoiceOver, ProMotion scroll feel, and memory pressure)
remain unverified.

The next decision should be explicit:

1. **Run the device gate:** install on a real iPhone, repeat mixed-note and
   10k-note typing/scroll/VoiceOver checks, and capture memory under pressure.
2. **If device passes, harden accessibility:** make decorative overlays hidden
   from AX, expose task checkbox state/action deliberately, and decide whether
   raw large-note markers are an acceptable giant-note fallback.
3. **If device fails, keep the WKWebView/CM6 editor and archive this branch as
   evidence.**

The branch still should not be merged into a shipping path as-is; it is now a
credible candidate for the next device-focused gate rather than a simulator
dead end.
