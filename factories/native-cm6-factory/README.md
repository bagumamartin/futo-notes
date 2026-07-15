# Native-vs-CM6 editor factory

This factory compares the full-native iOS and Android editors with the CM6
editor embedded in the same native app. CM6 is the oracle. Both legs start from
identical Markdown and receive real platform input; the report compares state,
persistence, geometry, and screenshots.

It is the interaction/adapter counterpart to `../obsidian-factory/`, which
compares CM6 markdown semantics with Obsidian.

## Generated parity matrix

`matrix.ts` builds the acceptance ledger from canonical sources instead of a
hand-maintained checklist:

- all `markdown-spec/cases/**` cases;
- all toolbar items from `packages/editor/src/toolbar.ts`;
- all real-device scenarios under `scenarios/`.

Each row records required observations and Android/iOS status. A platform is
complete only with a captured PASS or a link to an explicit spec gap.

```bash
just native-cm6-check
just native-cm6-matrix
```

Generated JSON and Markdown land in `captures/` and are ignored. Device reports
are consumed automatically on the next matrix generation.

## Android runner

The Android leg grew from the earlier `tests/interaction-judge` prototype. It:

1. seeds an isolated `_judge-*.md` note into the debug vault;
2. flips `native_editor_enabled` after force-stopping the app;
3. opens the note and sends identical `adb input` taps/swipes;
4. reads native state through the debug-only read-only ContentProvider and CM6
   state through WebView CDP;
5. captures selection, focus, keyboard state, hashes, persistence, scroll
   curves, logical geometry, and screenshots;
6. restores the original editor preference and removes fixtures on exit.

```bash
just native-cm6-android
just native-cm6-android --only checkbox-toggle
just native-cm6-android --serial <adb-serial>
```

The installed debug app must include `EditorStateProvider`:

```bash
ANDROID_SERIAL=<id> just android-native
```

## iOS runner

The iOS runner uses a DEBUG-only full-screen parity host built from the real
`EditorTextKitView` and `EditorWebView` wrappers. It seeds
`Documents/parity-fixture.md`, launches each leg with arguments, drives taps
through `idb ui`, requests read-only state over a Darwin notification, and
captures screenshots. The hook reports fixture hashes/booleans and geometry,
never arbitrary note text, and is compiled out of Release.

```bash
just ios-native
just native-cm6-ios --only checkbox-toggle
just native-cm6-ios --udid <booted-simulator-udid>
```

Checkbox and nested-list geometry currently have full iOS runners. Scroll-curve
scenario adapters remain visible as NOT_RUN matrix rows until their real-input
iOS drivers are added; a skipped row never counts as parity.

## Scenario contract

Every scenario declares:

- the feature and authoritative spec section;
- both native platforms and CM6 as oracle;
- `input: real`;
- the outcomes it observes;
- identical fixture bytes;
- semantic/numeric assertions and tolerances.

The first two precise regression scenarios are:

- `checkbox-toggle`: tap toggles and persists without changing selection,
  focus, or keyboard visibility;
- `nested-list-geometry`: rendered glyphs are `•`, `◦`, `▪`, and each depth
  advances exactly 24 logical pt/dp within tolerance.

Exit codes: `0` all selected rows pass, `1` parity failure or an unimplemented
selected adapter, `2` infrastructure error.
