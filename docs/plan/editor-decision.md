# Editor Strategy Decision — Full Native vs Full CM6

> **Status: DIRECTION SET (provisional verdict, §6, 2026-07-13) — mobile goes
> native on the shared Rust engine; desktop stays CM6/Tauri for now.**
> Created 2026-07-10. Criteria were fixed before the experiments ran. The
> §6 ship gates (notably widgets-ON large-note perf and the live-keyboard
> matrix) must go green per platform before that platform's webview editor
> is replaced; the Evidence Log keeps accumulating until then.
>
> **Update 2026-07-17: transition DEFERRED (Justin) — CM6 stays the shipping
> editor on all three platforms for now. See the §6 addendum.**

## 1. The decision

Two end states are on the table. Both have exactly one editor "brain";
they differ in which one and in who owns rendering + input:

- **A — Full native.** One Rust engine (`crates/futo-notes-editor`,
  268/268 markdown-spec fixtures headless) + thin per-platform renderers:
  GPUI desktop, TextKit 2 iOS, Jetpack Compose Android. The TS/CM6 editor
  is deleted.
- **B — Full CM6.** The webview editor stays on all platforms (Tauri
  desktop + WKWebView/Android WebView embeds). The Rust engine and the
  gpui/TextKit2 work are parked. The app↔editor seam gets the bridge
  focus/IME protocol investment instead.

Hybrids (CM6 desktop + native mobile) are rejected as a *permanent* state:
two implementations of editor semantics is M6 at editor scale, and the
conformance-lock tax compounds forever on the highest-churn subsystem.
A hybrid may still occur as a *transition* under A.

**Asymmetry that assigns the burden of proof: B is reversible, A is not**
(deleting CM6 destroys a working editor; parking the engine doesn't).
Therefore every experiment below is designed to *falsify A*. A wins only
by passing all P0 criteria; any P0 kill and we take B (or iterate and
re-run, if the failure has a named, bounded fix — same graduate/kill/iterate
discipline as the POC plan).

## 2. What we already know (evidence log)

| Evidence | Source | Points toward |
| --- | --- | --- |
| Engine passes all 268 fixtures headlessly, ms-fast | `crates/futo-notes-editor` conformance harness (gpui branch) | A viable |
| gpui desktop app built M0–M8 in ~2 days on the engine, incl. sync | `worktree-gpui-desktop-rewrite` July 3–4 commits | A cheap to build |
| TextKit2 POC P0–P5 complete: FFI EditorEngine, layer-2 Swift harness, editing loop w/ IME guard, commands | `poc/full-native-editors` | A viable on iOS |
| Naive side-by-side on iPhone: TextKit2 vs WebKit hard to tell apart (selection/caret NOT pushed) | Manual, 2026-07-09 | Feel is a wash on iOS (both are Apple's text stack — D1 working as designed) |
| Small-note typing healthy native (p50 14ms ≈ 1 frame, 0 drops); in-loop work ~0.4ms | POC verdict P5 (simulator) | A viable |
| 10k-line note was CATASTROPHIC native (p50 ~1.8s/keystroke, whole-doc overlay reposition), then fixed: viewport-bounded overlays, >2k-line notes fall back to visible markers; post-fix 10k open 435–507ms, scroll 1 hitch/3.3s | POC verdict P5 + post-P5 fix | Was a kill; now "iterate" — device re-verify needed. Note the >2k-line fallback is a UX regression to price in |
| IME marked-text mechanics pass via harness (real setMarkedText path, restyle deferred during composition, zero divergence) | POC verdict P3 | A viable — but live-keyboard JP/dictation/swipe are device-pending |
| Native AX shape measurably bad today: raw markers in AXValue, orphan overlay StaticTexts, checkboxes invisible to AX. Webview unmeasured (WK AX invisible to sim tooling) | POC verdict P5 VoiceOver | Open risk for A (and unknown for B) |
| Webview 10k: p50 1ms but p95 170ms, fell ~7s behind during paced typing (no loss); scroll 0.8% hitch | POC verdict P5 | B is not perfect either at 10k |
| App↔editor seam produced ~20 commits of tap/caret/IME whack-a-mole in 3 days (July 7–10), plus the isMobile saga, vh/dvh=0, scroll-jank height-map warming | git history, main | B's recurring tax |
| Memory (sim, indicative): native ballooned to 1.2GB during the pre-fix 10k overlay churn; webview stable ~430+490MB across processes | POC verdict P5 | Re-measure post-fix |
| E2 device perf (iPhone 17 Pro, iOS 26.5.1): native 10k setContent 483.8ms; 200-key p50/p95/max 21.5/67.7/85.3ms vs CM6 38.0/43.0/87.0ms (native p95 = 1.57× CM6); native scroll 0/144 hitches over 2.39s; settled content visible inside the 1s gate; tapped-line edit persisted; no caret-to-end, blank-viewport, divergence, crash, or jetsam; native physical footprint 32.6MiB (101.3MiB real memory) | E2 physical-device pass, 2026-07-10 | P0-3 pass on device |
| E2 giant-note UX: the native >2k-line safety fallback shows raw `- [ ]` markers rather than rendered/interactive checkboxes; during the device pass this read as “checkboxes did not render properly” | E2 physical-device pass + observer report, 2026-07-10 | Negative for A under P0-5/P2-9 despite the perf win |
| Android E1 spike (2026-07-11): ~450-line AppCompatEditText adapter over the same EditorEngine FFI. Layer-2 conceal conformance green across all render-only corpus cases on a real Android text stack; IME-guard harness green (romaji-style composition adjacent to concealed markers via the view's real InputConnection: mirror synced live, composing span survives, deferred restyle drains oracle-exact on commit); live emulator loop verified — tap placed the caret at the tapped char first try, cursor-reveal fired, typed text persisted to disk inside intact markers; zero divergence hits anywhere | `apps/android/.../editor/`, `NativeEditor*Test.kt`, Pixel 7 Pro AVD `futo-editor-spike` | A viable on Android (adapter half); live-keyboard + perf + selection legs still open |
| Android spike friction: none structural — Kotlin bindings fell out of build-rust-android.sh unchanged, UTF-16 engine offsets are Java string offsets (no conversion layer), zero markdown knowledge needed in Kotlin (D1 held) | E1 spike commits on this branch | A cheaper than budgeted on Android |
| Android E4 widget spike (2026-07-11): table renders as a real grid + image as an inline bitmap via per-line ReplacementSpans (NO overlay views — the iOS overlay tax never materializes); editing came FREE via the engine's region-scoped reveal (tap cell → grid dissolves to pipes → edit → grid re-renders, persisted to disk); 8/8 instrumented tests green incl. table-cell edit round-trip asserting engine TableData; zero divergences; ~4h of a 2-day timebox; D1 held (zero pipe/image parsing in Kotlin) | E4 commits 72e43b9+5df0bdb, `test-screenshots/e4-*.png` | P0-5 PASS on Android |
| Android E4 caveats: line-height jump when an image span reveals/conceals (wants smoothing); TalkBack sees raw markdown (ReplacementSpans are visual-only) — same class as iOS's AX gap but better shaped (one coherent EditText node, no orphan flood); table delimiter row renders as a thin gap (cosmetic) | E4 report | Feeds P1-6 (a11y), not P0-5 |
| E2 device IME: Japanese candidate selection, mid-composition caret editing, candidate-bar reconversion, line-boundary composition, heading-boundary autocorrect, and QuickPath all preserved exact text; dictation looked correct onscreen but reproducibly persisted a hidden U+FFFC object-replacement character in a fresh isolated note | E2 physical-device pass + byte-for-byte vault inspection, 2026-07-11 | P0-1 iterate — bounded TextKit dictation-placeholder mirroring defect |
| E2 selection A/B after syncing main's mobile-selection fixes: native TextKit 2 long-press caret placement, handle-drag selection, and triple-tap line selection passed; CM6 long-press navigated the wikilink on 5/5 attempts and triple-tap selected only `as with ` rather than the full line | E2 physical-device pass, iPhone 17 Pro, 2026-07-11 | Strongly favors A for selection feel; CM6 has a repeatable mobile parity regression |
| E2 real-device VoiceOver A/B: CM6 announced the heading twice without a heading role, trapped swipe focus there, and stopped continuous reading after the following sentence; however, both task items exposed correct checkbox label/role/state/action. TextKit 2 read the raw heading `#` and bold `**` markers, omitted heading semantics, and exposed both task items as raw punctuation/text with no checkbox role, state, or action; wikilink brackets stayed concealed | E2 physical-device pass, iPhone 17 Pro, 2026-07-11 | P1-6 remains open; B is imperfect, but A has the more serious control-accessibility gap and needs a concrete AX remediation design |
| E2 controlled 10-second native-scroll repeat: no observer-visible blank viewport, caret jump, freeze, or obvious hitch; probe logged 647 callbacks over 9.91s (15.3ms mean), 330 nominal hitches, worst 29.1ms. The nominal 51.0% is not credible: `DevLatencyProbe` compares callback deltas to `CADisplayLink.duration`, which can remain 8.3ms on ProMotion while callbacks dynamically throttle near 60–65Hz, misclassifying ordinary frames. This contradicts the earlier 0/144 run and requires a refresh-rate-aware counter before the ≤2% gate can be considered measured reliably | E2 physical-device pass + console, iPhone 17 Pro, 2026-07-11 | P0-3 iterate on instrumentation; correctness/open/typing/memory bars remain green |
| Android 10k perf A/B (2026-07-11, emulator+swiftshader — indicative): TYPING native clean, p50–p99 pinned at one vsync (16ms) vs webview p99 32ms, 0 divergences over 30 keys. OPEN native worst real frame 129ms vs webview 150ms. **SCROLL native FAILS: 94.7% janky, p95/p99 200ms vs webview 3.8% janky, p99 38ms** — the naive single-EditText-over-10k-line-spannable does not scroll; same class as iOS's pre-fix 10k problem, same known fix direction (viewport-scoped rendering). Frame counts not comparable cross-editor (WebView composites on its own RenderThread); percentiles within a capture are | android-10k-perf A/B run, `test-screenshots/perf-*.png` | P0-4 perf leg: typing/open pass, scroll = iterate-with-named-fix |
| Desktop 10k A/B (2026-07-11, Fedora Wayland, debug builds — cross-editor numbers directional): both editors viewport-lazy, NO O(doc) per-keystroke blowup. gpui structural re-render ~1.8ms/keystroke (headless, fake shaper; engine floor 40µs); CM6 compute ~1ms but keystroke→frame p50 84ms / p95 107ms GPU-composited (191ms under the software-render dev flag) — the browser reflowing the 300k-px container, corroborating the iOS webview 10k tail. CM6 scroll excellent (0.7% hitch GPU / 4.1% software). gpui real-window latency UNMEASURABLE headlessly: native-Wayland unfocused surface got zero frame callbacks; XWayland throttled to 15fps (M21 class) — needs a human-focused window pass. gpui correctness on 10k: open/type/scroll/quit clean via real code paths; mouse-click caret NOT exercised | desktop-10k-perf A/B run, probe commit 97b79c6, `test-screenshots/desktop-cm6-10k.png` | P2-9: CM6's 10k typing tail is real on desktop too; gpui structurally sound, presentation-latency leg still open |
| gpui build/run friction on stock Fedora Wayland (P1-7): links -lxkbcommon-x11 even for Wayland (needs libxkbcommon-x11-devel or RUSTFLAGS workaround); no offscreen/headless render path for perf capture; unfocused native-Wayland window never draws | desktop-10k-perf run | P1-7 gap list grows: dev-box setup + headless-render tooling |
| Gate-1 iOS widgets-ON 10k (2026-07-13, sim — same rig as P5 baseline): >2k fallback REMOVED, widgets at any size via viewport-scoped overlays (O(viewport) rebuild, was O(doc)); open 522ms, typing p50/p95 23.3/37.3ms 0 drops (pre-fix: 1762ms+), overlay reposition 6.7ms/turn (was 1562ms), AX tree 129 elements BOUNDED (was thousands), memory 419MB max (was 1235MB); scroll 6.0% hitch under a deliberately-harsh 7200px/s fling (was 17.5% raw-marker) — ≤2% gate scored on device only. 30 tests green. Widget baseline-alignment polish noted (glyphs sit slightly low mid-scroll) | ios-widgets-perf, commits 5a451f4/25e12d0/6cd975e, `test-screenshots/gate1-10k-tables-*.png` | P0-5 iOS: fallback gone, widgets-on gates pass except device-pending scroll |
| Gate-1 Android widgets-ON 10k (2026-07-13, emulator): diagnosis found the REAL open cost — styling all 10k lines was a ~6.9s synchronous block that rendered zero frames, so prior gfxinfo "open" numbers never saw it; fixed via bounded styled-prefix (151 lines/78ms at open) extended on scroll, never un-styled. Full WidgetKind set as per-line ReplacementSpans (checkbox/bullet/number/code-label/hr). Results: open worst frame 750ms PASS; scroll p50/p95/p99 14/22/29ms — now BEATS webview percentiles (16/32/38), nominal 15.25% janky vs strict 2% = device-pending (deadline accounting on software GPU; was 94.7%); **typing regressed: p50 65/p99 81ms vs 16ms widgets-off, above the 64ms (2× webview) gate — iterate, suspect per-flush lineStarts recompute over 10k lines + span churn**; zero divergences; persistence verified; 11/11 instrumented tests; styled-boundary artifact (one raw `-` at the prefix edge) noted | android-widgets-perf commits d1a8f3a9/087ce57f + this session's A/B run, `test-screenshots/gate1-android-*.png` | P0-4: scroll transformed, open honest-passed, typing = new named iterate |
| Interaction judge phase 1 (2026-07-13, Pixel 7a): factory-shaped harness driving native + CM6 legs (same app, pref flip) with identical adb gestures, diffing interaction outcomes via a debug ContentProvider (native) / CDP (CM6). Reproduced all 3 user-reported feel bugs as divergences with a clean CM6 baseline (oracle noise ±0.09%): fling travel 7% of CM6 (native never reaches fling velocity — scroll-ownership/movement-method class, NOT styling frame-steal); checkbox tap has NO toggle handler (caret lands in concealed marker range); selection DRIFTS on scroll (fling read as selection drag). All three converge on EditText touch/scroll ownership + one missing handler | interaction-judge, tests/interaction-judge/ | The feel-bug class is now harness-locked; fixes get regression scenarios for free |
| E6 retrospective (2026-04-12→07-11, main): editor/mobile-input bug fixes bucket SEAM 7 incidents (~20 commits, ~1.5–2k lines: isMobile leak, scroll-jank saga, WKWebView keyboard/viewport jumps, WebKit click-cancellation breaking link-follow+slash-menu, focused-adopt crashes, Android IME blur/renderer-crash/shield, inset coordination) vs SEMANTIC 5 incidents (~380 lines) vs NEITHER 5 small. A kills all 7 seam incidents structurally; the bridge focus/IME protocol (B's mitigation) cleanly prevents 1 (focused-adopt), partially 2, and does not address scroll ownership / embed gating / bridge affordances. April's editor build-out cluster excluded as greenfield. Judgment calls: native-toolbar chrome split between NEITHER/SEAM; 256e9c7's ~500-line churn part-feature | editor-bug-retrospective E6 report | B's recurring cost is a seam cost (4:1) and only minority-mitigated by the named protocol; A's semantics win is real but small |
| iOS dictation remediation (2026-07-13): the TextKit adapter now strips transient U+FFFC object-replacement placeholders before mirroring edits into Markdown. A regression test drives the real `NSTextStorage` processing path and proves storage, engine text, and emitted `onChange` content remain byte-clean; all 29 native tests pass. Live physical dictation still needs one confirmation run | `TextKitEditingConformanceTests.dictationObjectReplacementCharacterIsNotPersisted` + `just test-ios-native` | P0-1 has a bounded implemented fix; device recheck remains |
| iOS ProMotion probe remediation (2026-07-13): native scroll classification now uses the same fixed >25ms user-visible hitch threshold as the web probe instead of treating a possibly fixed 8.3ms `CADisplayLink.duration` as the callback schedule. Boundary tests cover 8.3–50ms. The physical 10-second run must be repeated before scoring the ≤2% gate | `TextKitLargeNotePerformanceTests` + `DevLatencyProbe.isScrollHitch` | Removes the known P0-3 measurement flaw; device remeasure remains |
| iOS E4 widget spike (2026-07-13): normal-size notes render engine-provided `TableData` as a native grid and engine-provided image widgets as scaled vault images. Table cells and image source Markdown edit through the real storage path and round-trip to engine data; visual simulator pass was clean. No pipe/image parsing was added in Swift; D1 held. The >2k-line raw-marker safety fallback remains | `TextKitWidgetTests`, iPhone simulator `futo-qa-6` | P0-5 normal-note iOS spike passes its timebox; giant-note fallback remains negative |
| iOS native accessibility remediation (2026-07-13): blurred TextKit reading mode now builds one engine-derived semantic tree with marker-free heading/static-text labels, heading role, actionable checkbox role/state, table rows without duplicate cell stops, and image alt text/role. Activating text returns to UIKit's native editing accessibility; >2k lines deliberately fall back to virtualized raw text. Automated activation tests and simulator AX inspection pass; physical VoiceOver reading order/rotor/toggle confirmation remains | `TextKitAccessibilityTests` + `idb ui describe-all` on `futo-qa-6` | P1-6 now has an implemented credible native design; device recheck remains |
| Interaction-judge fix pass (2026-07-13, Pixel 7a): all 3 feel bugs FIXED. `NativeEditorView` now owns vertical touch via OverScroller + GestureDetector on the EditText's own scrollY (styled-prefix `onScrollChanged` plumbing and IME deferral untouched by design — no scroll-container wrap). Fling travel 102% of CM6 (was 7%; velocity boost 2.5× + same-direction compounding, calibrated empirically against the CM6 oracle leg); caret drift killed two ways (ACTION_DOWN buffered until the gesture resolves to a real tap/long-press; `bringPointIntoView` honored only after a genuine caret move, never on styled-prefix relayout); checkbox tap hit-tests the glyph box → engine ToggleCheckbox EditPlan through the mirror loop (length-preserving, no caret shift). 3/3 judge scenarios green, zero divergences; 14/14 instrumented tests (3 new: toggle-through-mirror-loop, tap-on-text-no-toggle, scroll-no-selection-move); widgets-ON 10k scroll IMPROVED to p50/p95/p99 13/19/23ms, 0.97% janky (pre-fix baseline p99 29ms); typing path untouched (mirror integrity verified over a live burst, 0 divergences). Caveat: the fling boost was calibrated against adb-injected swipe velocities (VelocityTracker reads them slower than WebKit does) — a real-thumb feel re-test is the confirmation | interaction-fix commits aca1466d/f2b47161/f1c096f9, judge last-run 2026-07-13T23:41Z | The 3 feel bugs are fixed and harness-locked; residual risk = fling boost under real fingers |

## 3. Scorecard — criteria fixed in advance

P0 = kill criteria (A must pass every one). P1 = strong weight. P2 = tiebreak.

| # | Criterion | Threshold | How measured | Status |
| --- | --- | --- | --- | --- |
| P0-1 | iOS live IME correctness (device) | JP romaji composition (incl. candidate bar, mid-composition caret moves, reconversion), autocorrect, dictation, QuickPath swipe: zero dropped/duplicated/mangled text, zero divergence assertions | Device pass w/ console attached (POC verdict P3 "device-pending" rows) | **ITERATE — bounded fix implemented; physical recheck pending.** Japanese candidate/caret/reconversion/line-boundary composition, QuickPath, and heading-boundary autocorrect passed on iPhone. The sole failure was dictation persisting U+FFFC. The adapter now removes that transient placeholder before engine/onChange mirroring, and a real-storage-path regression test proves byte-clean output. Repeat fresh-note live dictation on the physical iPhone before PASS. |
| P0-2 | Selection/caret fidelity under conceal (device) | Cursor/motion fixture categories green through layer-2 harness; manual torture (tap into `**bold**`, handle-drag across concealed wikilink, double/triple-tap) at parity with CM6 side-by-side | Extend Swift layer-2 harness to motion cases + recorded manual A/B | PARTIAL — native manual torture passed on device: long-press caret placement, handle-drag across concealed markers, word selection, and triple-tap line selection remained stable. Updated CM6 comparison failed: 5/5 long-presses followed the wikilink, and triple-tap selected only `as with ` rather than the whole line. Native manual behavior exceeds CM6 here; layer-2 motion-fixture extension remains pending. |
| P0-3 | Large-note perf post-fix (device) | 10k note: open ≤1s, typing p95 ≤2× CM6 same device, scroll hitch ≤2%, no blank-viewport/caret-to-end bugs, memory sane | Re-run DevLatencyProbe device A/B (P5 said sim-only) | **ITERATE — corrected instrumentation; physical remeasure pending.** Open (483.8ms), typing (native p95 67.7ms vs CM6 43.0ms), memory (32.6MiB footprint), persistence, caret, and viewport correctness pass. The contradictory 51% scroll result came from comparing dynamically throttled callbacks with a fixed 8.3ms display-link duration. Native now matches the web probe's >25ms hitch threshold with boundary tests. Repeat the controlled 10-second device run to score the ≤2% gate. |
| P0-4 | Android adapter clears the same bars | P0-1/2/3 equivalents on a minimal adapter, tested against GBoard + FUTO Keyboard + one OEM keyboard | E1 spike + gate-1 widgets-on re-measure (2026-07-13) | PARTIAL — conceal/IME harnesses green, zero divergences ever. Gate-1 widgets-ON: open honest-PASS (the 6.9s hidden styling block found+fixed; 750ms worst frame); scroll TRANSFORMED (p99 200→29ms, now beats webview percentiles; strict ≤2% device-pending); **typing regressed to p50 65/p99 81ms (vs 64ms gate) — iterate: profile per-flush lineStarts recompute + span churn**. Remaining: typing fix, live-keyboard matrix (GBoard/FUTO/OEM), selection-handle torture, device scroll scoring |
| P0-5 | Widgets don't require markdown-in-Swift/Kotlin | One table + one inline image rendered AND edited per platform within a 2-day timebox each, semantics staying in the engine (D1 rule) | Extend POC scope; the >2k-line marker fallback UX counts here too | **PASS both platforms (2026-07-13).** Android ~4h spike + full WidgetKind set at 10k scale. iOS table/image round-trip green AND the >2k raw-marker fallback is now REMOVED (viewport-scoped overlays at any size — gate-1 evidence rows). D1 held everywhere. Residual polish: iOS glyph baseline alignment, Android styled-boundary artifact, image line-height jump — tracked as polish, not gate items. |
| P1-6 | Accessibility is fixable | Real-device VoiceOver pass BOTH editors; native needs a credible plan for marker-free reading + AX-exposed checkboxes (webview gets measured for the first time — it may be bad too) | Device pass + design note | **ITERATE — native remediation implemented; physical recheck pending.** The 2026-07-11 A/B exposed defects in both editors and the more serious missing-control semantics in native. TextKit now has an engine-derived blurred reading tree with clean heading/text labels, heading role, checkbox label/state/action, deduplicated table rows, and image alt/role; automated activation tests and simulator AX inspection pass. Repeat VoiceOver reading order, rotor navigation, edit activation, and checkbox toggling on the physical iPhone before PASS. |
| P1-7 | GPUI desktop has no >1-quarter gap | Daily-drive gpui app on real notes ≥3 days; gap list has nothing unshippable within a quarter (desktop IME, a11y, Wayland/Windows, packaging/updater) | Dogfood + gap log (extends the M8 audit) | PARTIAL — 10k A/B added first gap-list entries: X11-devel build deps on Wayland boxes, no headless-render path, unfocused-Wayland-surface never draws (probe-only concern?); 10k open/type/scroll/quit correct via real code paths. Dogfood + IME/a11y/packaging assessment still pending |
| P1-8 | Economics favor the winner | (a) Strand inventory both directions — A strands: Playwright/markdown-spec-runner/factory/agent-browser/MCP-bridge QA stack, CM6 itself. B strands: engine, gpui app, TextKit2 POC. (b) Retrospective: classify last ~3 months of editor/mobile bugs as seam-preventable / single-brain-preventable / neither | Analysis on main, no new code | **DATA COMPLETE (E6, 2026-07-12).** 3-month retrospective: SEAM 7 incidents/~20 commits/~1.5–2k lines vs SEMANTIC 5 incidents/~380 lines vs NEITHER 5 small — seam dominates ~4:1. **A structurally kills all 7 seam incidents; B's named focus/IME protocol prevents only 1 cleanly + 2 partially** — the rest (scroll ownership, embed-capability gating, openUrl/click-model bridge affordances) need an open-ended bridge-hardening program, so costing B off the one protocol understates it. Strands: A kills ~16–17k LOC (≈4.5k editor core + ≈8k QA scaffolding; YAML corpus and signed Tauri updater SURVIVE — desktop shell separable); B parks ~37–38k LOC already built and green (engine 16k, gpui 16k, mobile adapters ~5.6k). Judgment calls flagged in the E6 report (evidence log) |
| P2-9 | User-visible wins exist | Device: cold-open, keystroke latency, memory, battery — A should win somewhere users notice, else B's reversibility wins ties | Falls out of P0-3 probes | PARTIAL — iOS device: native p50 beat CM6, p95 slower (both inside P0-3); giant-note raw-checkbox fallback is a visible loss. Desktop 10k: CM6 carries a real typing-latency tail (p50 84ms keystroke→frame; 191ms p95 under the software-render path many Linux users actually get) while gpui's structural cost is ~1.8ms — potentially THE user-visible win for A, pending a focused-window measurement to confirm presented latency |

Decision rule: all P0 pass → A, with desktop (P1-7) allowed to lag mobile
in sequencing. Any P0 kill with no bounded fix → B, and the bridge
focus/IME state-machine proposal is executed instead. P1-8's strand
inventory sets the transition plan either way.

## 4. Experiments

Run in parallel where possible. Native-side work lives on
`poc/full-native-editors` (it has the reusable system: feature-gated pure
engine crates (P0), `export-spec` JSON corpus bin + `EditorEngine` UniFFI
surface (P1), Swift layer-2 harness (P2)). Analysis lives on main.

- **E1 — Android spike (highest information value; the long pole).**
  Landed directly on `poc/full-native-editors` (the planned separate
  `poc/android-editor` branch was never created).
  Minimal Compose adapter over the existing `EditorEngine` FFI (Kotlin
  bindings should fall out of `build-rust-android.sh`): engine decorations
  → spans, conceal, damage restyle. Port a Kotlin runner for the exported
  JSON corpus so verdicts are directly comparable to iOS. Then the IME
  torture list against 3 keyboards. Feeds P0-4.
- **E2 — iOS device pass (needs the Mac + physical iPhone).** Everything
  the POC verdict marks device-pending: live JP composition incl.
  candidate-bar/mid-composition-caret/reconversion + one multi-line
  composition probe, dictation, QuickPath, the DevLatencyProbe A/B on
  device, post-fix 10k re-verify, VoiceOver for BOTH editors. Feeds
  P0-1/2/3, P1-6, P2-9. Debug build, console attached (divergence
  assertions must be armed).
- **E3 — Selection/conceal torture.** Extend the layer-2 harness to the
  cursor/motion fixture categories on-device; recorded manual side-by-side
  vs CM6. Feeds P0-2.
- **E4 — Widget spike.** Table + inline image in the TextKit2 adapter
  (and E1's Compose adapter), 2-day timebox each. Overrun = data, not
  failure to schedule around. Feeds P0-5.
- **E5 — GPUI dogfood.** Daily-drive the gpui app (it has sync) on real
  notes; log gaps. Feeds P1-7.
- **E6 — Webview costing retrospective (main, analysis only).** Bug
  classification per P1-8b + strand inventories per P1-8a. Optionally land
  the 1-day host-asserted-IME bridge slice and watch a week of QA — a live
  test of "can the seam be tamed" that is useful under B either way.

## 5. Logistics

- iOS kill-tests: directly on `poc/full-native-editors`. Android: also
  landed there (no separate branch). Decision artifacts (this doc, E6
  outputs, the final verdict): main, cherry-picked to the POC branch so
  Mac-side work has them.
- The POC branch trails main (based pre-Prettier, pre-isMobile-removal).
  Do NOT pay the merge tax during the spikes; if A wins, rebase/extraction
  is the first transition task.
- The losing path gets parked with a written verdict in `docs/learnings/`
  (same discipline as the factory parking) so this doesn't get relitigated
  in three months.

## 6. Verdict (provisional — direction set 2026-07-13)

**Mobile goes native; desktop stays CM6/Tauri for now.**

- **iOS and Android replace their embedded webview editors** with the native
  renderers (TextKit 2 / EditText+spans) over the shared Rust engine.
  Grounds: no P0 kill across the whole falsification campaign; every failure
  converted to a bounded fix that was implemented and regression-locked
  within days; seam bugs dominate the webview's recurring cost 4:1 and the
  native path kills all of them structurally (E6); native selection already
  exceeds CM6 on iOS (P0-2); both adapters came in far under budget.
- **Desktop keeps CM6/Tauri** (user decision, 2026-07-13). Rationale: desktop
  is where the seam never bit (zero desktop incidents in E6 — the whack-a-mole
  was all mobile), CM6 scroll is excellent there, and the gpui app carries the
  largest remaining unknowns (dogfood, desktop IME, Windows, packaging).
  The gpui app + perf probe stay parked on their branch; re-evaluate desktop
  after the mobile transition ships. CM6's known 10k typing tail (p50 84ms)
  is accepted for now.
- **Consequence — the mandatory guard.** This transition state is exactly the
  two-brains hybrid §1 warns about, so its containment is now policy, not
  suggestion: the Rust engine is CANONICAL for editor semantics; any editor
  behavior change lands engine+fixtures first and the CM6 port second, in the
  same MR; the markdown-spec corpus is the cross-implementation contract
  (both consumers already run it in CI).
- **iOS physical rechecks waived as decision gates** (user call: the dictation
  U+FFFC, ProMotion-probe, and AX fixes are assumed sound — each carries a
  regression test). They move into the ship gates below.

### Ship gates — per platform, before its native editor replaces the webview

1. **Widgets-ON large-note perf (the gap the campaign left).** Every 10k perf
   number so far was measured with widgets off: iOS ran under the >2k-line
   raw-marker fallback, Android's E1 adapter rendered checkboxes/bullets as
   raw source, and the one widgets-on-at-scale datum is the pre-fix iOS
   1.56s/keystroke disaster. Implement viewport-scoped widget rendering on
   both platforms (lifts the iOS >2k fallback; fixes Android's failed scroll
   gate in the same stroke — checkboxes/bullets as per-line spans on Android,
   viewport-bounded attachments on iOS), then RE-RUN the 10k A/B with
   checkboxes, bullets, tables, and images actually rendering. Gates:
   open ≤1s, typing p95 ≤2× CM6, scroll hitch ≤2% — same thresholds as P0-3.
2. **Live-keyboard matrix.** Android: GBoard + FUTO Keyboard + one OEM —
   composition w/ candidate bar, swipe, autocorrect at marker boundaries
   (the least-derisked item left anywhere). iOS: the waived physical
   rechecks — fresh-note dictation, 10s scroll run, VoiceOver reading order
   + checkbox toggle.
3. **Device a11y pass** (VoiceOver / TalkBack) using the engine-derived
   reading tree — treat as a blocker, not a launch-day surprise.
4. **Feature parity vs docs/spec/editor.md** — toolbar exec map, wikilink
   autocomplete, image paste, link follow — checked per platform, plus the
   layer-2 conformance harness green on device (already standing).

### Next steps (condensed)

1. **Widgets-on viewport rendering + 10k re-measure, both platforms** — one
   workstream; subsumes the Android scroll fix, the iOS fallback lift, and
   ship-gate 1.
2. **Human feel re-test on the Pixel** — the 3 judge-locked feel fixes (fling,
   checkbox tap, caret-on-scroll) are green under synthetic gestures; the fling
   velocity boost was calibrated against adb-injected swipes, so a real thumb
   is the confirming instrument. Vault re-seeded, native pref on.
3. **Android live-keyboard matrix** (ship-gate 2's unknown half).
4. **Cut the transition plan**: rebase/extract the engine + adapters from the
   POC branch onto main behind the debug pref, then walk ship-gates 2–4 per
   platform and flip the default when a platform goes green.

### Addendum — 2026-07-17 (Justin): transition deferred, CM6 stays for now

The mobile-native transition is PARKED before the ship-gate campaign
completed (gate-1 widgets-ON work from 2026-07-13 stands in the evidence
log; the remaining gates were not walked): the CM6/webview editor remains
the shipping editor on all three platforms until further notice. The Rust
engine, the gpui app, and both native adapters stay parked on their branches
with the §6 evidence intact — nothing here re-litigates the verdict's grounds.

While parked, §6's "mandatory guard" (engine-canonical, engine+fixtures
first, CM6 port second in the same MR) is **SUSPENDED** — it presumed an
active transition. Editor behavior changes land in CM6 + markdown-spec
fixtures; the corpus remains the cross-implementation contract, and
reconciling the parked engine against it is the first task of any resumed
transition.

Consequence: the contract-rewrite campaign's editor-surface freeze is lifted
for the editor *scaffolding*, with CM6 as the kept core. The authoritative
scope and run queue live in docs/plan/contract-rewrite-campaign.md (branch
`docs/architecture-hardening-plan`) — including its explicit out-of-scope
list (WKWebView/WebView host internals); this addendum does not enlarge that
scope.

---

## 7. Paradigm campaign — evidence from 2026-08-03/08-04

> **Status: UNKNOWNS CLOSED — product call made 2026-08-04, see §8.** The July decision (§6) was
> about *implementation* — native engine vs CM6 webview. This section is about
> the *paradigm*: Justin's stated preference (2026-08-03) is rich text where
> syntax is never visible, formatting is state, and tables/images/checkboxes are
> objects rather than syntax — explicitly the paradigm, not ProseMirror's input
> model. Two candidate carriers: the TipTap desktop spike
> (`codex/tiptap-desktop`) and never-reveal mode on the parked Rust engine
> (`poc/full-native-editors`). Nothing here re-litigates §6.

### 7.0 Where the work lives

Nothing below is pushed; every commit is local. **The two spike branches trail
main by hundreds of commits on purpose — build them as-is, do not rebase them**
(§5's logistics rule still applies).

**Portability: the `paradigm-campaign` anchor branch** makes the
whole campaign one fetchable ref. Its tree is identical to main; its only
purpose is that its four parents are main and the three spike tips below, so
pushing/fetching that single branch transports every commit of all four
histories. Never build or merge the anchor itself — after fetching it,
materialize the real branches from its parents
(`git branch codex/tiptap-desktop paradigm-campaign^2`, etc.; the parent
order is recorded in the anchor's commit message). When a spike tip moves,
recreate the anchor the same way (`git commit-tree` with updated parents) —
it is a snapshot, not a tracking ref.

| Branch | Worktree | Tip | What is on it |
| --- | --- | --- | --- |
| `codex/tiptap-desktop` | `.worktrees/tiptap-desktop` | `f3300ad2` | The TipTap experiment plus this campaign's four commits: `fa683046` (first-edit + block-separator fixes, U1), `96526e02` (marked trailing-space tolerance, U6), `f69022ad` (per-block round-trip verification, the edit sweep, narrowed fail-closed scan, CI wiring, spec, U2), `f3300ad2` (checked-in vault + parse-growth measurement harness) |
| `poc/full-native-editors` | `.worktrees/native-never-reveal` | `2c46ea0e` | The parked native stack, plus `2c46ea0e` — the never-reveal caret model and its properties test (U3). Engine lives in `crates/futo-notes-editor`; the spike touches `src/motion.rs`, `src/headless.rs`, `tests/never-reveal-caret.rs` |
| `codex/tiptap-lossless-spike` | `.worktrees/tiptap-lossless-spike` | `0d15f002` | The rich-text factory oracle (`factories/rich-text-factory/`). Untouched by this campaign; referenced only by §7.7's hygiene correction |
| `main` | repo root | — | Documentation only: this section, and `docs/learnings/markdown-serializer-round-trip.md` |

The native worktree carries its own cargo `target/`; remove the worktree when the
spike no longer needs to be re-runnable. Key artifacts by unknown:

- U1/U2 → `src/features/editor/tiptap/localizedMarkdown.ts`,
  `localizedMarkdownEditSweep.test.ts`, `src/editor-embed/hostContentEcho.ts`
  (on `codex/tiptap-desktop`)
- U4/U6 → `src/features/editor/tiptap/vaultMeasurement.test.ts`
  (on `codex/tiptap-desktop`, behind `FUTO_VAULT_MEASURE=1`)
- U3 → `crates/futo-notes-editor/tests/never-reveal-caret.rs`
  (on `poc/full-native-editors`)

Every number below is reproducible from a checked-in test:
`localizedMarkdownEditSweep.test.ts` (corpus sweep), `vaultMeasurement.test.ts`
(vault census + real-edit outcomes, behind `FUTO_VAULT_MEASURE=1`), and
`crates/futo-notes-editor/tests/never-reveal-caret.rs` (native caret model).

### 7.1 U1 — TipTap block tracking: fixable bugs, not a design flaw

The two mobile data-integrity bugs from the 2026-08-03 QA pass reproduced at
unit level through the real anchor/fingerprint path, and **neither was in the
anchor model** — anchors tracked the right block in both cases.

| Bug | Root cause | Status |
| --- | --- | --- |
| Adjacent-block corruption (`Intro paragraph.- [x] Toggle me`) | TipTap's task-list tokenizer swallows the blank line between blocks into the taskList token's `raw`; the block splitter normalized only *trailing* whitespace, so the separator lived inside the block's exact slice and was trimmed when the block was re-serialized | FIXED — leading blank lines are split off every token; a token-kind matrix locks the invariant against future marked extensions |
| Silent no-save on the FIRST interaction | The embed suppressed "the next change event" after a host content push. CodeMirror replays a push synchronously and consumes the latch; TipTap mounts a fresh `EditorState` via `view.updateState` and never replays one, so the latch stayed armed and ate the user's first genuine edit | FIXED — value-comparison echo suppression (`src/editor-embed/hostContentEcho.ts`), which cannot swallow an edit by construction |

Note the second bug's shape: it is a **seam** bug, and a *new* one — created by
TipTap's mount model differing from CM6's, in shared embed code that had been
correct for two years. It is the first datapoint that swapping the editor
creates seam bugs as well as removing them.

### 7.2 U2 — level-(c) editing sweep: byte preservation holds, meaning did not

`src/features/editor/tiptap/localizedMarkdownEditSweep.test.ts` applies a real
ProseMirror edit at the first and last text offset of every top-level block of
all 268 corpus cases — 594 edits — and checks byte preservation outside the
edited block, meaning preservation of the whole document, and source churn.

- **Byte preservation outside the edited block: 0 defects.** The "unchanged
  blocks stay byte-for-byte" claim is now measured rather than asserted.
- **Meaning preservation: 17 silent-corruption instances across 8 cases** — all
  escape/delimiter loss inside the edited block, exactly the class F3 predicted:
  a double-backtick code span collapsing to a single backtick, an escaped table
  pipe losing its backslash so the cell splits, `\# not a heading` losing its
  escape and becoming an H1, mismatched emphasis and four/five-star runs losing
  literal asterisks, and a four-backtick fence dropping to three so it no longer
  encloses its inner fence.
- **Fixed by construction, not by allowlist:** every re-serialized block is now
  reparsed and compared to the block the editor holds; a mismatch throws
  `UnsupportedLocalizedMarkdownEditError`. All 17 became loud refusals. The
  sweep now reports **0 defects with 23 loud refusals**, and both counts are
  locked in the test.
- Because a precise net now exists, the over-broad fail-closed source scan was
  narrowed: tag-shaped text inside code fences, indented code, and inline code
  spans no longer bricks a block (all verified to round-trip byte-exactly), and
  angle autolinks no longer match. Inline HTML in prose is still refused up
  front — TipTap re-emits it entity-escaped (`<u>x</u>` → `&lt;u&gt;x&lt;/u&gt;`),
  which the round-trip check cannot see because the entities decode back to the
  same text.

Real-world rate, editing every block of every note in the 2,608-note vault
(11,131 edits, notes >100KB excluded):

| Outcome | Count | Share |
| --- | --- | --- |
| Clean — only the inserted text changed | 8,981 | 80.68% |
| Edited-block source churn (autolink rewritten, table re-padded, emphasis marker normalized) | 2,108 | 18.94% |
| Loud refusal | 42 | 0.38% |
| Silent corruption | 0 | 0% |

Notes with at least one block that refuses to serialize: **31 (1.19% of the
vault)**. Reproduce with `FUTO_VAULT_MEASURE=1 pnpm exec vitest run
src/features/editor/tiptap/vaultMeasurement.test.ts`. (An earlier run of the same
harness read 54 refusals across 40 notes; the difference is the narrowed
fail-closed scan, which stopped bricking blocks over tag-shaped text inside code
and over angle autolinks. F5's static estimate of "40 notes, 1.5%" was measuring
the pre-narrowing behavior.)

### 7.3 U6 — `exact-only` frequency: 70 notes → 5

Running the real adapter load path over all 2,608 vault notes measured the
previously-unmeasurable number. **Before: 70 notes (2.68%)** would flip to
`exact-only`, where every edit anywhere in the note throws and the note is
editable only through Markdown source mode.

Cause histogram: 65 `tokenRawMismatch`, 5 `blockNodeMismatch`. All 65 were one
trigger — marked's list tokenizer drops trailing spaces before a line break, so
a line ending in whitespace (a bare `"* "` bullet) carries bytes the token
`raw` never mentions. Tolerating that run when the next meaningful character is
the expected break takes it to **5 notes (0.19%)**, all `blockNodeMismatch`:
4 notes have one Markdown list mixing task items with plain items (marked emits
one `list` token, TipTap parses `bulletList` + `taskList` — a genuine
1-token-to-2-nodes mapping), and 1 has a whitespace-only line lexed as a
paragraph token that does not survive as a node.

Identity round-trip across the whole vault: **0 mismatches, 0 fail-closed.**
Nothing corrupts on open.

### 7.4 U4 — TipTap open time: fails the gate, and the cost is quadratic

Measured through the adapter's own load stats (jsdom, so absolute values are
pessimistic; the attribution and the growth curve are the findings):

| Document | Bytes | Total | Marked parse | Share |
| --- | --- | --- | --- | --- |
| 1k lines | 63 KB | 73 ms | 61 ms | 83% |
| 10k lines | 648 KB | 5,490 ms | 5,357 ms | 98% |
| 50k lines | 3.3 MB | 209,607 ms | 209,002 ms | 100% |
| Vault's largest real note (13.9k lines) | 907 KB | 4,641 ms | — | — |

10× the lines costs 88× the parse; 5× more again costs 39× more. **This is not a
constant-factor miss, it is super-linear growth in the initial marked parse**,
which is 98–100% of open time at scale. F4's "~92% initial marked parse" is
confirmed and sharpened.

Isolating marked's lexer from everything the adapter does after it shows the cost
is **quadratic in the number of blank-line-separated blocks, and independent of
inline syntax** — but that list-heavy documents escape it almost entirely. Each
row doubles the line count, so ~2× is linear and ~4× is the quadratic signature:

| Content shape | 1k → 2k | 2k → 4k | 4k → 8k | 8k lines vs bullets |
| --- | --- | --- | --- | --- |
| Plain prose (no inline syntax) | 3.9× | 3.9× | 4.6× | 135× slower |
| `**bold**` on every line | 5.3× | 4.6× | 3.3× | 258× slower |
| A link on every line | 3.6× | 4.1× | 4.1× | 231× slower |
| Bullet list | 3.0× | 1.6× | 2.5× | — |

So the pathology is marked's paragraph/blank-line path, not its inline lexer, and
a long checklist opens fine while a long prose document does not. That fits the
vault distribution (median 9 lines; the one note over budget is a 13.9k-line
transcript). Absolute milliseconds move by 2–3× between runs depending on what
else shares the process, so treat the ratios as the finding and the absolutes as
indicative. Reproduce with `FUTO_VAULT_MEASURE=1 pnpm exec vitest run
src/features/editor/tiptap/vaultMeasurement.test.ts`.

The vault distribution is the mitigating half: p50 open 0.2 ms, p95 1.8 ms,
p99 6.3 ms, and **exactly one note of 2,608 exceeds 1 s**. So the gate fails on
a note the user actually has, but only one.

A lazy/incremental parse is **not** a small fix: the lossless sidecar needs the
complete marked token stream to build its block map, so incremental parsing and
incremental block-map construction would have to land together.

### 7.5 U3 — native never-reveal caret: coherent, with three bounded fixes

Spiked on `poc/full-native-editors` (branch tip `2c46ea0e`). The parked engine
builds clean and its 373 tests, including the 268-fixture cursor-reveal
conformance harness, pass unchanged.

F6 named caret ambiguity at permanently-concealed boundaries as the one real
feasibility risk. **The display layer already solved the hard half**: it was
built doc≠display from day one, `MapBias` disambiguates the several source
offsets that share a visual point, and `doc_for_display` documents "atomic-range
behavior: the caret never lands inside". What was missing was policy, not a
model.

`crates/futo-notes-editor/tests/never-reveal-caret.rs` drives all 268 corpus
documents (159 contain concealed source) in never-reveal mode for **14,534 Right
steps**, asserting three properties: the caret never rests inside hidden source
(ATOMIC), every keypress visibly moves it (PROGRESS), and Left after Right
returns to the same visual point (REVERSIBLE).

Final: **0 atomicity violations, 0 stalls or backwards moves, 0 irreversible
steps.** Three defects were found and fixed while measuring, each a hazard the
cursor-reveal paradigm hides:

1. Doc-space horizontal motion spends keypresses inside invisible markers — so
   never-reveal needs display-space motion (`move_left_display` /
   `move_right_display`).
2. A substituted run (bullet glyph, fence language label, whole rendered table)
   must be ONE atomic caret unit, and the caret must be located with the same
   `MapBias` in both directions — otherwise Right skips a stop and Left cannot
   return to it (44 corpus cases).
3. ADJACENT concealed runs (`****bold****`, a line ending in two marker pairs)
   collapse to a single display offset, so canonicalizing per segment leaves two
   document offsets sharing one visual point and a keypress looks dead; the run
   must be canonicalized as a whole, and a line's source end has to be a caret
   position of its own or a line ending in markers becomes unreachable
   (4 corpus cases).

**Verdict: bounded fixes, not a structural problem** — for the headless caret
model. The device leg (real IME composition at concealed boundaries) was NOT
run, and **U5 (Android live-keyboard matrix: GBoard + FUTO Keyboard + one OEM)
remains completely open** — it needs hardware and a human thumb. It is still
the least-derisked item anywhere in this campaign, exactly as it was in July.

### 7.6 What each kill condition now says

§5's kill conditions, evaluated:

- *U1 = structural → TipTap loses desktop too.* **Not triggered.** Both bugs
  were shallow and are fixed with failing-first regression tests.
- *U2 heavily red → TipTap loses desktop too.* **Not triggered, but only after
  a design change.** As shipped, the serializer silently corrupted 17 of 594
  corpus edits. With per-block round-trip verification, silent corruption is 0
  and the cost is a 0.38% loud-refusal rate on real notes. The residual product
  cost is not corruption but churn: **18.94% of real edits rewrite the edited
  block's Markdown** beyond what the user typed.
- *U3 = structural → mobile falls back to TipTap embeds.* **Not triggered.**
  Never-reveal is coherent on the shared engine.
- **New, not anticipated by §5: U4.** TipTap open time is quadratic in document
  size, so it fails the ≤1 s gate on the user's largest real note (4.6 s) and
  degrades without bound above that. §5 offered "prove notes >1MiB are rare
  enough to accept" as an out; the vault says one note in 2,608. Accepting it
  means accepting that a note the product cannot open in under a second is a
  note the user already has, and that the failure gets worse as notes grow.

**Open product call (Justin):** the evidence lean in the handoff — TipTap
desktop + native never-reveal mobile — survives U1/U2/U3 and is *strengthened*
on mobile. What is new is that the desktop half now carries two priced costs
that were unknown on 2026-08-03: a quadratic open time needing a combined
incremental-parse + incremental-block-map project, and ~19% edited-block source
churn in a Markdown-first product. The alternative — never-reveal native
everywhere, with CM6 desktop meanwhile — has no serializer, no round-trip
class, and no open-time cliff (the source IS the model), at the cost of the
desktop unknowns §6 already listed (gpui dogfood, desktop IME, Windows,
packaging) and the still-open U5.

No path is killed, so no park-verdict is written yet: **§5 asks for park
verdicts for whichever path loses, and on this evidence neither has.**
*(Superseded 2026-08-04: the call in §8 parks TipTap and selects never-reveal
on the shared engine as the mobile paradigm carrier.)*

### 7.7 Hygiene closed in this pass

- `playwright.tiptap.config.ts` is wired into CI as `test:e2e:tiptap` (blocking
  on tags and on MRs that touch its paths) and added to `release:gate.needs`
  (M14), with a `test:e2e:tiptap` package script that sets
  `VITE_TIPTAP_EDITOR=true`. The suite was previously runnable only by hand and
  referenced by no CI job. All 19 tests pass against the fixed serializer.
- `LocalizedMarkdownSession.preservationBlocker` now names *why* a note degraded,
  so a blocked note can be diagnosed and counted instead of only observed to be
  unhappy.

**The rich-text-factory scenario source needs no commit** — the handoff's hygiene
item rested on a wrong premise. `factories/rich-text-factory/judge/run.ts:69`
derives its cases from the committed markdown-spec corpus via `loadSpecCases`,
filtered to static cases; the corpus holds **259** such cases, not 107. What was
never recorded is the `--max`/`--only` slice that particular run used, so the fix
is recording the flags, not committing a corpus.

**One fix here is worth porting to `main` regardless of the paradigm decision.**
`src/editor-embed/main.ts:38` on main still carries the same one-shot
"suppress the next change event" latch that caused §7.1's lost first edit. It is
harmless with CM6, which replays a host content push synchronously and consumes
the latch in the same task — but it is a latch whose correctness depends on an
editor implementation detail, and the value-comparison replacement
(`hostContentEcho.ts`) is strictly safer at the same cost.

Still open: U7's cross-parser serializer conformance fixtures — which only need
building if TipTap ships anywhere while CM6 or the Rust engine live elsewhere.

### 7.8 Limits of this evidence

Recorded so the numbers above are not read as more than they are.

- **U3 tested caret motion, not typing.** The properties proven are atomicity,
  progress, and reversibility under Left/Right. The handoff's torture list also
  named typing at `**bold**` edges, backspace across invisible markers, and
  tap-to-caret; none of those was directly exercised, and F6's item (b) —
  mark inheritance / typing attributes without a mark tree — was **not
  implemented at all**. "Never-reveal is coherent" is a claim about where the
  caret can be, not yet about what typing there does.
- **The round-trip verification's typing cost is unmeasured.** Every edited block
  now costs one extra parse of that block per serialization. Editor
  responsiveness is a CRITICAL constraint (AGENTS.md M5), so this needs a
  keystroke-latency measurement before it could ship, not just a correctness
  argument.
- **The corpus sweep's byte check skipped 6 of 268 cases.** Reference definitions
  are re-emitted as orphans once their owning block is dropped, which breaks the
  span derivation, so those cases got no byte check rather than a wrong one. The
  meaning check still ran on all of them.
- **The 18.94% churn figure is one edit shape.** A 3-character insert at each
  block's FIRST text offset — the most churn-prone position, since it perturbs
  list markers and table padding. Deletions, formatting toggles, and mid-block
  typing were not measured. Treat it as directional evidence that churn is
  common, not as the churn rate.
- **`exact-only` = 5 is one person's vault.** Four of those five notes are
  "one Markdown list mixing task items with plain items", which is a shape other
  people may write far more often. The rate is a property of the notes, not of
  the serializer, so it does not generalize.

---

## 8. Paradigm verdict and build plan — never-reveal native mobile (2026-08-04)

> **Status: PARADIGM SET (Justin, 2026-08-04).** Mobile gets a never-reveal
> rich-text editor on the shared Rust engine, behaving like a normal rich-text
> editor (Apple Notes-class), built factory-style against Apple Notes on iOS as
> the recorded behavioral oracle — restricted to what Markdown can persist.
> TipTap is parked on both desktop and mobile. Desktop stays CM6 per the
> 2026-07-17 addendum. This section is the executable plan; an implementing
> agent should be able to follow it phase by phase without further product
> input except where a gate explicitly says "Justin".

### 8.1 The call and its grounds

1. **Mobile paradigm carrier = never-reveal mode on the shared Rust engine**
   (`crates/futo-notes-editor`), rendered by the parked TextKit 2 / EditText
   adapters. Syntax is never visible; formatting is state; checkboxes, tables,
   images are objects. Grounds: U3 cleared the one named structural risk
   (0 violations over 14,534 steps, three bounded fixes); the engine has no
   serializer, no round-trip loss class, and no open-time cliff (the source IS
   the model).
2. **TipTap is parked — desktop and mobile embeds.** Grounds: quadratic open
   time requiring a combined incremental-parse + incremental-block-map project
   (U4); ~19% edited-block source churn in a files-are-truth product (U2);
   permanent serializer/round-trip infrastructure on the highest-churn
   subsystem; and U1's demonstration that swapping webview editors mints new
   seam bugs (the two-year-correct embed latch). Under §1's reversibility
   asymmetry, TipTap needed to win outright and did not. Park verdict →
   `docs/learnings/` (Phase 0).
3. **Design decisions are recorded, not designed.** Justin's direction: the
   editor should "just work like a normal rich text editor — Apple Notes,
   Google Keep." Mark inheritance, backspace semantics, shortcut conversion,
   selection/toggle, and copy/paste behavior are captured from Apple Notes on
   iOS as fixtures. The oracle is the spec.
4. **Scope rule: the Markdown intersection only.** Only behavior Markdown can
   persist is mirrored. Files remain Markdown truth; sync and desktop CM6 are
   untouched by this paradigm.
5. **U5 waived as a decision gate** (Justin, 2026-08-04: assume live-keyboard
   behavior is fine). It survives as a pre-flip QA smoke check (Phase 4), where
   only regressions block — mirroring the §6 treatment of the waived iOS
   physical rechecks.
6. **Desktop stays CM6.** The 2026-07-17 addendum stands. When engine work
   resumes (Phase 2), §6's suspended two-brains guard resumes with it for the
   *rendering* contract: markdown-spec remains the CM6↔engine render contract;
   the new rich-text-spec corpus (Phase 1) is an engine-only input-semantics
   contract with no CM6 consumer.

### 8.2 Scope — the Markdown intersection

| In scope (mirror Apple Notes) | Out of scope (Notes-only, never mirrored) |
| --- | --- |
| Bold, italic, strikethrough | Underline, text color, fonts, highlight |
| Headings | Paper styles, drawings, scanned docs |
| Bullet / numbered lists, indent/outdent | Collaboration affordances |
| Checklists (toggle, reorder behavior) | |
| Tables (cell edit, tab/enter navigation, add/remove row+column) | |
| Links (edit target/text without seeing syntax) | |
| Inline images (caret adjacency, delete) | |
| Blockquotes, horizontal rules | |

Constructs Markdown has but Apple Notes lacks (inline code, code blocks,
wikilinks) get **house cases**: fixtures marked `house: true`, behavior chosen
by nearest analog (e.g. code span ≈ a mark; wikilink ≈ a link object) with a
one-line rationale in the fixture. House cases are the only place a design
decision is made by hand, and each one is reviewable in isolation.

### 8.3 The factory — record the oracle

- **Oracle**: Apple Notes (`com.apple.mobilenotes`) on an iOS simulator,
  driven via `idb`/XCUITest scripted actions. **State extraction**: select-all
  → copy → read the rich flavors off `UIPasteboard` (attributed
  string/HTML) → normalize into the semantic model. No private API.
- **Semantic outcome model** (the comparison unit — never bytes):
  `{ blocks: [{ kind, attrs, inlines: [{ text, marks[] }] }], selection }`.
  Both sides normalize into it: the oracle from the pasteboard, our editor
  from engine state.
- **Corpus**: `rich-text-spec/cases/<NN-topic>/*.yaml` on main, sibling to
  `markdown-spec/` and in its style — `actions:` (typed steps: setCaret,
  type, backspace, select, toggleMark, copy, paste, tab, enter) +
  `expect:` (semantic model, and where relevant the persisted Markdown).
- **Reuse, don't rebuild**: the `factory/` judge/daemon architecture (scenario
  runner, divergence reporting, watch loop); the comparison shape from
  `factories/rich-text-factory/` (`codex/tiptap-lossless-spike`); the
  on-device gesture-diff pattern from `tests/interaction-judge/`
  (`poc/full-native-editors`).

### 8.4 Phases

Each phase names its deliverable, done-when, and kill/iterate rule. Phases 0–2
need no device beyond a simulator; run them before any adapter work.

**Phase 0 — logistics + extraction spike (≈1–2 days).**

- 0a. Write the TipTap park verdict: `docs/learnings/tiptap-park.md`, citing
  §7's evidence rows (same discipline as the factory parking, per §5). The
  spike branches stay parked as-is, never rebased.
- 0b. Port the `hostContentEcho.ts` fix to main, replacing the one-shot
  suppression latch at `src/editor-embed/main.ts:38` (§7.7 — worth landing
  regardless; regression test comes with it).
- 0c. **Extraction spike (the critical path)**: prove Apple Notes can be
  driven and read. Script 5 scenarios (type bold text via toolbar, checklist
  toggle, backspace at a bold boundary, list enter/outdent, partial-word
  toggle), extract the semantic model after each, run the set twice, require
  byte-identical normalized output across runs.
  **Kill/iterate**: if the pasteboard/AX path cannot yield deterministic
  formatted state, fall back to hand-recorded Notes fixtures (screen-recorded
  sessions transcribed into YAML) plus Google Keep web (Playwright) as the
  automated leg for common cases. The architecture is unchanged either way —
  only recording throughput drops.

**Phase 1 — record the contract.** Build the corpus by running scenario
scripts against the oracle and capturing outcomes as fixtures. Categories, in
priority order (these ARE the §8-open design decisions, now as data):

1. Typing attributes / mark inheritance — caret at start/middle/end of each
   mark kind, at mark↔plain boundaries, after selection collapse.
2. Backspace semantics — at a mark boundary, at the start of a
   list/checklist/heading/quote (unwrap vs delete), on an empty formatted
   line, across an object (image, table edge).
3. Shortcut conversion — which typed prefixes convert (`- `, `1. `, `[] `…),
   what the oracle does with literal `**`/`#` (record it; house-case any gap).
4. Selection + toggle — partial word, across a mark boundary, multi-block;
   toggle on mixed-state selections.
5. Copy/paste — internal rich copy→paste, paste plain text, paste external
   rich text, copy-out flavor.
6. Lists/checklists — enter, tab/shift-tab, toggle, enter-on-empty-item.
7. Tables — tab/enter navigation, typing in a cell, add/remove row+column,
   backspace at cell start.
8. Links and images — caret adjacency, editing a link, deleting an object.

Done-when: corpus checked into main under `rich-text-spec/`, runner script
green, and Justin has spot-checked ~20 representative cases (including every
`house: true` case) — that review is the design sign-off.

**Phase 2 — engine, headless.** First transition task per §6: extract the
engine crate from `poc/full-native-editors` onto main (port/cherry-pick;
never rebase the spike branch). Then implement against the corpus:

- Typing-attributes / mark-inheritance model (F6 item b — currently absent).
- Edit primitives whose policy layer decides mark inheritance while edits
  remain span edits on the Markdown source (source-is-model is non-negotiable).
- Backspace-unwrap semantics; shortcut conversions; keep the U3 never-reveal
  caret model (display-space motion, whole-run canonicalization) as-is.
- A Rust corpus runner in the style of the 268-fixture conformance harness.

Done-when: rich-text-spec green headless; the engine's existing 373 tests and
the 268 markdown-spec render fixtures still green.
**Kill/iterate**: a corpus case that cannot be implemented without breaking
source-is-model (the persisted Markdown no longer round-trips the semantic
state) is a paradigm conflict — stop and surface it to Justin (escalation
rule §11.5); do not resolve it by weakening either side silently.

**Phase 3 — adapters + on-device judge.** Per platform (iOS TextKit 2 first,
then Android EditText):

- Never-reveal rendering as the only mode (delete the reveal path in the
  adapter, not the engine); format-state toolbar with active-mark indication —
  toolbar surface stays generated from `packages/editor/src/toolbar.ts` (M8),
  extended with a mark-state channel.
- Object editing UX with no source reveal: in-place table cell editing (the
  grid never dissolves to pipes — this replaces E4's reveal-based editing),
  link edit popover, image adjacency/delete per the corpus.
- Judge leg: extend `tests/interaction-judge/` to drive our app and Apple
  Notes side-by-side on the simulator with identical gestures, diffing
  semantic state (iOS). Android judges against the recorded fixtures (no
  Notes on Android); remember M21 — synthetic input lies, use the playbooks.

Done-when: all judge scenarios green with zero divergence assertions, and the
feature-parity checklist vs `docs/spec/editor.md` (toolbar exec, wikilink
autocomplete, image paste, link follow) passes for that platform.

**Phase 4 — ship gates, then flip.** Per platform, unchanged from §6 except
where noted:

1. 10k perf re-measure in never-reveal mode (widgets are always on by
   definition): open ≤1s, typing p95 ≤2× CM6, scroll hitch ≤2% — and close
   the open Android typing iterate (p50 65ms vs the 64ms gate; suspected
   per-flush lineStarts recompute + span churn).
2. Device a11y pass (VoiceOver/TalkBack) on the engine-derived reading tree —
   blocker, not launch-day surprise.
3. Live-keyboard QA smoke (the U5 waiver's residue): GBoard + FUTO composition
   at object/mark boundaries, iOS dictation on a fresh note. Only regressions
   block.
4. Flip: native editor lands behind the debug pref; default flips per platform
   when 1–3 are green. `docs/spec/editor.md` is updated in the same MR (M19),
   and the mobile-editor spec lines gain platform tags distinguishing the
   never-reveal apps from CM6 desktop.

### 8.5 Standing rules for the implementing agent

- The spike branches (`codex/tiptap-desktop`, `codex/tiptap-lossless-spike`,
  `poc/full-native-editors`) are never rebased; useful pieces are ported onto
  main as small per-concern commits. Worktree map: §7.0.
- Editor responsiveness is CRITICAL (M5): anything per-keystroke stays
  synchronous in the engine hot path; judging, indexing, and extraction stay
  out of it.
- M9 applies throughout Phase 3: rebuild FFI bindings after every
  engine-visible change before building a shell.
- The rich-text-spec corpus is a contract like markdown-spec: behavior changes
  land as fixture changes first, implementation second, and the corpus runner
  joins CI + `release:gate.needs` when it lands (M14).
- Nothing in this plan touches sync, `hash.rs`, the updater trust boundary, or
  desktop CM6 behavior. If a phase appears to require any of those, stop and
  ask (§11).
