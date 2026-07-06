# iOS TextKit 2 Native Editor — Proof of Concept

> **Status: plan, POC branch `poc/ios-textkit2-editor`.**
> Based off `worktree-gpui-desktop-rewrite` — deliberately, because that branch
> contains `crates/futo-notes-editor`: the pure-Rust live-preview editor engine
> (buffer, markdown parse, decorations, cursor reveal, motion, commands) that
> passes all 268 `markdown-spec` fixtures headlessly. This POC reuses that
> engine as-is and adds a thin native iOS render/input layer on top of it.

## 1. Goal

Answer one question: **does a fully native iOS editor — TextKit 2 + the shared
Rust editor engine — feel meaningfully better than the current WKWebView/CM6
editor, at an engineering cost we can sustain across three platforms?**

Deliverable: a debug build of the native iOS app where a settings toggle
switches the note editor between the existing `EditorWebView` and a new
TextKit 2 implementation, plus a written verdict covering feel, IME
correctness, fixture conformance, and typing latency.

This is a POC. It must be honest enough to kill the idea if the answer is no.

### Success criteria

| Criterion | How measured |
| --- | --- |
| Live-preview semantics match the spec | Layer-2 adapter harness green on the POC fixture scope (§6) |
| IME is correct | Manual checklist: Japanese romaji composition, autocorrect, dictation, swipe typing — no dropped/duplicated/mangled text |
| Typing feels instant | Keystroke→frame latency ≤ the webview editor's on the same device (CADisplayLink probe, §7 P5) |
| Scroll/selection feel native | Side-by-side A/B on device via the editor toggle |
| Cost is sustainable | The Swift layer stays *thin* — if markdown semantics start leaking into Swift, the architecture failed |

## 2. Why this architecture (context)

The strategic direction (discussed 2026-07-06) is full native on every
platform: native iOS, native Android, one unified Rust desktop (GPUI trial in
`apps/gpui`). The way to make N native editors sustainable is to **never write
N editors** — write one editor *engine* in Rust and N thin render/input
layers, exactly the pattern that already keeps the note domain identical
across the three apps (`futo-notes-model` behind Tauri commands / UniFFI).

The engine already exists and is proven:

| Asset (this branch) | What it gives the POC |
| --- | --- |
| `crates/futo-notes-editor` pure layers (`buffer`, `parse/*`, `decor/*`, `motion`, `commands`, `list_continuation`, `history`) | Markdown semantics, decoration computation, cursor-reveal, editing commands. **gpui-free by architecture rule** (enforced by the headless harness; gpui only appears in `editor.rs`, `element.rs`, `popups/*`, `tag_bar.rs`, `adopt.rs`, `display/wrap.rs` production impls) |
| `crates/futo-notes-editor/src/headless.rs` | The reference for "engine state → renderable elements" — the iOS adapter mirrors this shape |
| `crates/futo-notes-editor/tests/markdown-spec-conformance.rs` | Layer-1 harness: the full 268-case YAML corpus (`markdown-spec/cases/**`) running as plain `cargo test` in milliseconds. Already green |
| Incremental reparse (`perf(editor): incremental block reclassify per edit`) | Per-edit damage tracking — the iOS layer only restyles damaged lines |
| `crates/futo-notes-ffi` (UniFFI) + `scripts/build-rust-ios.sh` | The existing xcframework pipeline the engine FFI rides on |
| `apps/ios` SwiftUI shell (`NoteEditorView`, `EditorWebView`, `EditorToolbar`, generated `ToolbarSpec.swift`) | The shell, toolbar manifest, image plumbing, and the webview editor we A/B against |

### The three harness layers

1. **Engine conformance (Linux, ms):** the existing cargo conformance test.
   Markdown semantics are proven *here*, once, for all platforms. This is the
   inner agent loop — no simulator, no Mac.
2. **Platform-adapter conformance (simulator, seconds):** proves the *Swift
   layer* faithfully applies what the engine computes (§6). It does **not**
   re-prove markdown semantics.
3. **Feel (device, judgment):** the existing `/verify` + app-qa machinery,
   plus the manual IME/latency checklists. Deterministic layers can't measure
   feel; don't pretend they can.

## 3. Load-bearing design decisions

### D1 — UITextView owns text and input; the engine is the semantic authority

The platform text stack (UITextView on TextKit 2) keeps ownership of the
text storage, keyboard input, IME composition, autocorrect, dictation,
selection handles, magnifier, and accessibility. The engine is consulted, it
never renders:

```
keystroke/IME/paste ──► UITextView (NSTextStorage mutates)
                          │ textDidChange: (range, replacement)
                          ▼
                    EditorEngine.replaceRange(...)        [FFI]
                          │ returns damaged line range
                          ▼
                    EditorEngine.lineDecor(line)          [FFI, damaged lines only]
                          │ spans: StyleKind/LineStyle/WidgetKind, source coords
                          ▼
                    Swift applies NSAttributedString attributes
                    to exactly those lines
```

Selection change is the same loop through `EditorEngine.setSelection(...)` →
reveal damage → restyle affected lines.

**Why not engine-owns-text** (intercept `shouldChangeTextIn`, apply through
the engine, set attributed text back): that path fights IME composition —
setting text during an active composition session cancels/mangles it. That
failure class is precisely why this POC uses the platform text view. The
engine buffer is a *mirror*, reconciled per edit delta; a debug-build
assertion compares full text hashes after every edit to catch divergence
immediately.

**Commands invert the flow** (toolbar bold, list continuation on return,
checkbox toggle): the engine computes an edit plan `{replacements,
newSelection}` and Swift *applies it through NSTextStorage*, so
`UndoManager` records it natively and the mirror stays in sync via the
normal did-change path.

### D2 — Undo/redo: platform-owned for the POC

`UITextView`'s `UndoManager` owns undo (free coalescing, shake-to-undo,
three-finger gestures). The engine's `history.rs` is not driven on iOS for
the POC. Known tradeoff: undo granularity may differ from desktop; acceptable
for a POC, revisit only if the POC graduates.

### D3 — Decouple the engine crate from gpui (prerequisite, P0)

`futo-notes-editor` currently hard-depends on `gpui` (0.2.2), which does not
build for iOS targets. Make it a cargo feature:

```toml
[features]
default = ["gpui"]
gpui = ["dep:gpui"]
```

- Always compiled: `buffer`, `parse/*`, `decor/*`, `motion`, `commands`,
  `list_continuation`, `history`, `headless`, `display/map` (the trait),
  the `MonoLayout` test layout.
- Behind `#[cfg(feature = "gpui")]`: `editor`, `element`, `popups/*`,
  `tag_bar`, `adopt`, the gpui `TextLayout` impl in `display/wrap`.
- `apps/gpui` depends with default features; `futo-notes-ffi` depends with
  `default-features = false`.

A feature gate (not a crate split) keeps churn low on an active branch; split
into `futo-notes-editor-core` later if the gate gets messy.

**Gate check (runs on Linux, CI-able):**
`cargo check -p futo-notes-editor --no-default-features --target aarch64-apple-ios`
(rustup target add only; no linker needed for `check`) and
`cargo test -p futo-notes-editor` stays green with and without the feature.

### D4 — FFI surface: UTF-16 code units, damage-based, platform-neutral

New `EditorEngine` UniFFI object in `futo-notes-ffi` (feature-gated module,
compiled into the existing xcframework — no new build pipeline):

```
interface EditorEngine {
  constructor(markdown: String)

  // Mirror maintenance — offsets/lengths in UTF-16 CODE UNITS.
  replace_range(start: u64, end: u64, replacement: String) -> DamagedLines
  set_selection(anchor: u64, head: u64) -> DamagedLines   // reveal recompute
  text() -> String                                        // debug divergence check
  text_hash() -> u64

  // Render queries — called only for damaged/visible lines.
  line_count() -> u32
  line_decor(line: u32) -> LineRender
  // LineRender { line_styles: Vec<LineStyle>, spans: Vec<StyleSpan>,
  //              widgets: Vec<WidgetAt>, concealed: Vec<Utf16Range> }
  // StyleSpan ranges are LINE-LOCAL UTF-16 ranges + Vec<StyleKind>.

  // Commands — engine computes, platform applies via NSTextStorage (D1).
  command(cmd: EditorCommand) -> EditPlan
  // EditorCommand: ToggleBold | ToggleItalic | ... | InsertNewline (list
  //   continuation) | ToggleCheckbox { at } | IndentListItem | ...
  // EditPlan { replacements: Vec<Replacement>, selection: Utf16Range }

  // Context for the shell (toolbar active-states, tag bar, wikilinks).
  cursor_context() -> CursorContext
  set_note_ids(ids: Vec<String>)                          // wikilink resolution
}
```

Points that are load-bearing:

- **UTF-16 code units** at the boundary — native for NSString *and* for
  Java/Kotlin, so the same surface serves the Android editor later. The
  engine converts to byte offsets internally (ropey does this cheaply).
  Off-by-emoji bugs are the #1 predicted defect class → dedicated Rust unit
  tests for the UTF-16↔byte mapping (emoji, ZWJ sequences, astral plane,
  CRLF) before any Swift is written.
- **Damage, not snapshots**: every mutation returns the line range to
  restyle. Full-document restyles are banned outside initial load — this is
  the perf model that keeps 10k-line notes typing at 60fps.
- The types mirror the engine's existing `StyleKind` / `LineStyle` /
  `WidgetKind` enums (`decor/mod.rs`) — semantic kinds, no CSS class names.
  The `cm-md-*` translation table stays where it is (`headless.rs`,
  fixtures-only).

### D5 — Concealment strategy: attribute-based, source == display

**This is the primary technical risk and the thing the POC exists to
de-risk.** Live preview means hiding `**`, `#`, `[[` etc. unless the caret is
inside. Approaches, in recommended order:

1. **POC approach — conceal via text attributes, keep 1:1 source↔display
   mapping.** Markers stay in the text storage; when concealed they get
   `{ .font: 0.01pt, .foregroundColor: .clear }` (near-zero advance width).
   Reveal = swap those attributes back for the affected ranges.
   - Why: caret positions, selection, and hit-testing all stay in *source*
     coordinates — the entire display-map problem (which `display/map.rs`
     solves for gpui) disappears on iOS. Copy naturally yields raw markdown.
     Bear and Ulysses-class editors ship variants of this.
   - Known sharp edges to verify early: line-height stability when a line is
     all-marker (heading `#`), double-tap word selection across concealed
     runs, VoiceOver reading concealed runs (may need
     `accessibilitySpeechPunctuation` shaping or a custom rotor later).
2. **Fallback — `NSTextContentStorageDelegate` paragraph substitution**
   (render a marker-stripped paragraph). True hiding, but display≠source, so
   the Swift layer would need the engine's display map for caret math.
   Significantly more code; only if (1)'s edge cases prove fatal.

Widgets: bullets/ordered numbers/checkboxes render by concealing the marker
chars and drawing the glyph via `NSTextAttachment` (checkbox handles taps).
HR and images as simple attachments/placeholder boxes for the POC.

**TextKit 2 trap:** never touch `textView.layoutManager` (or any TextKit 1
API) — a single access silently downgrades the whole view to TextKit 1
compatibility mode. Add a debug assertion that `textView.textLayoutManager`
is non-nil after setup.

**Input traps:** `smartQuotesType`/`smartDashesType` = `.no` (smart quotes
corrupt markdown syntax — `**` becomes `"*"`…); keep autocorrect ON (it's
part of the feel being evaluated) and verify it against marker boundaries.

### D6 — The webview editor stays; runtime toggle

`EditorWebView` is not touched. `NoteEditorView` gets a debug-settings toggle
(`nativeEditorEnabled`) choosing between `EditorWebView` and the new
`EditorTextKitView`. This gives an on-device A/B for the feel verdict and
keeps the POC branch shippable-off. The toolbar already speaks a manifest
(`ToolbarSpec.swift`, generated) — both editors implement the same toolbar
action protocol so `EditorToolbar` doesn't fork.

## 4. What is explicitly OUT of POC scope

- **In-place table editing** (engine has it, M-E6) — tables render decorated
  but edit as plain source. Cut: table UX on mobile is its own project.
- **Slash menu / autocomplete popups** — engine `popups/*` are gpui-side;
  mobile popup UX differs anyway. Toolbar covers formatting for the POC.
- Engine-driven undo (D2), image picking/rendering beyond a placeholder
  attachment (the `EditorImages.swift` plumbing stays webview-only for now),
  find-in-note, print/export.
- Android. But every FFI decision here (UTF-16, damage model, semantic span
  types) is chosen to serve the Compose/EditText-spans version next.

## 5. Fixture scope for the POC

Layer-1 (cargo) stays at the full 268. The **layer-2 adapter scope** is the
categories that exercise the render/input adapter:

- In: `01-headings`, `02-emphasis`, `03-code`, `04-links`, `05-blockquotes`,
  `06-lists`, `08-wikilinks`, `09-tags`, `10-cursor-reveal`,
  `11-interactions`, `14-commonmark-extras`.
- Out: `07-tables` (render-only assertion subset), `12-server` (server
  concern; its `chunk_count` cases are already counted skips in layer 1),
  `13-adversarial` (run render-only; interaction subset later).

## 6. Layer-2: the adapter conformance harness

Layer 2 proves *the Swift adapter agrees with the engine*, so it diffs
**TextKit-applied attributes against engine output directly** — no CSS-class
translation, no YAML parsing in Swift:

1. A small Rust bin (`futo-notes-editor/src/bin/export-spec.rs` or an
   `--example`) exports the YAML corpus to one `spec-cases.json`, bundled
   into the test target as a resource. (The Rust harness already owns the
   schema; Swift never parses YAML.)
2. A Swift Testing target (`FutoNotesNativeTests`, the target
   `apps/ios/MODERNIZATION_PLAN.md` workstream D already calls for)
   instantiates the real `EditorTextKitView` off-screen in the simulator,
   loads each case's markdown, sets the cursor, applies moves, then dumps
   semantic state: per line → visible text (concealed runs excluded),
   styled runs as `(utf16Range, [StyleKind])`, widget positions, caret.
3. The same dump is compared against `EditorEngine.line_decor(...)` for
   every line. Any diff = adapter bug by construction.
4. **Agent-loop hook:** the dump is also exposed in debug app builds via a
   dev URL scheme (`futonotes-dev://dump-editor-state`) that writes
   `editor-state.json` into the app container — readable with
   `xcrun simctl get_app_container ... data`, same pattern as
   `just sim-container`. This is the `window.__driver` equivalent for
   agents driving the simulator (`/verify` references/ios.md playbook).

Run it: `just test-ios-native` (already wired to xcodebuild test; the target
finally exists after this POC).

## 7. Milestones

Each milestone has a verification gate; do not start the next until it holds.

| # | Work | Where | Verify |
| --- | --- | --- | --- |
| **P0** | Feature-gate gpui in `futo-notes-editor` (D3). Optionally merge `main` (2 commits behind). | Linux | `cargo test -p futo-notes-editor` green (268/268 unchanged); `cargo check -p futo-notes-editor --no-default-features --target aarch64-apple-ios` green |
| **P1** | `EditorEngine` FFI module in `futo-notes-ffi` (D4): UTF-16 mapping, replace/selection/damage, `line_decor`, core commands. Spec-JSON exporter (§6.1). | Linux | Rust unit tests: UTF-16↔byte fuzz (emoji/ZWJ/astral/CRLF), mirror-hash property test (random edit sequences), damage-range correctness; `cargo test -p futo-notes-ffi` green |
| **P2** | xcframework rebuild; `EditorTextKitView` skeleton: read-only render — attributes + concealment + widgets from `line_decor`, no editing. | Mac | `just build-ios-native` green; layer-2 harness green on render-only cases (§5 categories, `cursor: null` cases); screenshot pass on the seed notes |
| **P3** | Editing loop (D1): did-change → mirror sync → damaged restyle; selection → reveal. Divergence assertion on. | Mac | Layer-2 green including cursor/moves/interaction cases; manual IME checklist (JP composition, autocorrect at marker boundaries, dictation, swipe) recorded in the verdict doc |
| **P4** | Commands: toolbar protocol shared with webview editor (D6), return-key list continuation, checkbox tap, wikilink tap → `openNote` (same shell callback the webview bridge uses). | Mac | Layer-2 command cases; manual toolbar sweep against `ToolbarSpec.swift` |
| **P5** | Feel evaluation: debug settings toggle, keystroke→frame latency probe (CADisplayLink, log p50/p95 over a 200-keystroke script), 10k-line note scroll test, A/B on device via `just ios-native-device`. | Mac + device | **The verdict doc** (`docs/plan/ios-textkit2-editor-poc-verdict.md`): criteria table from §1 filled in, with numbers, screenshots, and a graduate/kill/iterate recommendation |

Division of labor: P0–P1 run entirely on this Linux machine (the engine and
FFI are pure Rust; the layer-1 harness needs no Apple toolchain). P2–P5 need
the Mac + simulator/device (`apps/ios/run.sh`, `run-device.sh`).

## 8. Risks and open questions

| Risk | Likelihood | Mitigation |
| --- | --- | --- |
| Attribute-based concealment has fatal edge cases (line height, selection across concealed runs) | Medium — **the** POC question | Test headings + selection cases first in P2; fallback is paragraph substitution + engine display map (D5.2) |
| IME composition interacts badly with live restyling (attribute churn during marked-text) | Medium | Suppress restyle while `textView.markedTextRange != nil`; flush on composition commit. Verify in P3 checklist |
| UTF-16 offset bugs | High without tests, low with | The P1 fuzz suite is a gate, not optional |
| Autocorrect/smart-input corrupts syntax | Medium | `smartQuotes/Dashes = .no`; P3 checklist covers autocorrect-at-marker |
| Attribute application too slow on huge notes | Low | Damage model (D4); only visible+damaged lines; P5 latency probe on 10k-line note is the gate |
| Divergence between NSTextStorage and engine mirror | Low | Debug hash assertion every edit (D1); any hit is a P0 bug |
| Basing on the gpui branch couples the POC to unmerged desktop work | Accepted | The branch is only 2 commits behind main and the engine only lands via this branch anyway. If desktop work churns underneath, `futo-notes-editor`'s pure layers are gated by the 268-fixture harness — churn is detectable |
| VoiceOver on concealed runs | Unknown | Explicitly a *measured* item in the P5 verdict, not a blocker for POC |

Open questions to answer during the POC (record answers in the verdict doc):

1. Does TextKit 2's rendering-attribute path let us do reveal without
   re-setting storage attributes (cheaper, no undo pollution)? Investigate
   `NSTextLayoutManager.addRenderingAttribute` for color/dim; concealment
   still needs storage attributes (rendering attributes can't change metrics).
2. Where does keystroke latency actually go (FFI hop? attribute application?
   layout invalidation?) — profile before optimizing.
3. Is the shared toolbar protocol clean enough that `EditorToolbar` truly
   doesn't fork? If it forks, that's a smell the "thin layer" claim is wrong.

## 9. Relationship to the spec system

`docs/spec/` remains the behavioral source of truth. This POC changes no
specified behavior; the native editor is held to the *same*
`markdown-spec/cases` corpus as CM6 and the GPUI editor. If the POC
graduates, add an `> **Gap:**` sweep for any spec line the native editor
doesn't yet satisfy (and run `just spec-gaps`) — during the POC, the D6
toggle keeps the shipping behavior untouched.

## 10. File map (planned)

| Path | Change |
| --- | --- |
| `crates/futo-notes-editor/Cargo.toml`, `src/lib.rs` | gpui feature gate (P0) |
| `crates/futo-notes-ffi/src/editor.rs` (new) | `EditorEngine` UniFFI surface (P1) |
| `crates/futo-notes-editor/src/bin/export-spec.rs` (new) | fixture→JSON exporter (P1) |
| `apps/ios/Sources/EditorTextKitView.swift` (new) | TextKit 2 render/input adapter (P2–P4) |
| `apps/ios/Sources/NoteEditorView.swift` | editor toggle (D6) (P2) |
| `apps/ios/Tests/…` + `apps/ios/project.yml` | `FutoNotesNativeTests` target + layer-2 harness (P2) |
| `apps/ios/Sources/EditorToolbar.swift` | shared toolbar action protocol (P4) |
