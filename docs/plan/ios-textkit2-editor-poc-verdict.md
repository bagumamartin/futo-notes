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
