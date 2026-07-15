# AGENTS.md — Native-vs-CM6 factory

This factory makes full-native editor parity measurable. It runs the same app
twice, once with the embedded CM6 editor (oracle) and once with the platform
editor, feeds both legs the same platform-delivered input, and compares the
declared outcomes.

## Non-negotiable rules

- CM6 is the oracle for shipped native-app behavior. Obsidian belongs to the
  sibling `obsidian-factory`; never put Obsidian assumptions here.
- Gestures must enter through the OS (`adb input`, `idb ui`, XCTest UI, or an
  equivalent mounted-window event). Calling `toggleCheckbox`, setting a
  selection, or invoking a command directly may diagnose a failure but cannot
  make a gesture row pass.
- Seed both legs from identical source bytes. A change saved by the oracle leg
  must be reset before the native leg.
- Capture state before and after every action. Interactive rows normally need
  document/hash, selection, focus, keyboard visibility, persistence, geometry,
  and a screenshot. A scenario may omit an observation only when its YAML says
  why it is irrelevant.
- Geometry is structural evidence: compare marker/content rectangles and
  deltas in logical units. Screenshots are supplementary and never the only
  assertion.
- A row is complete only with PASS evidence for Android and iOS or a link to an
  explicit inline gap in `docs/spec/editor.md`.
- Hooks are DEBUG-only and read-only except for the factory fixture itself.
  They never expose the user's note text and must never enter release manifests.
- Always restore the editor preference, remove seeded fixtures, stop the app,
  and remove device-wide forwarding before exit, including failure paths.

## Sources of matrix rows

`matrix.ts` generates the matrix from three canonical sources:

1. Every case in `markdown-spec/cases/**`.
2. Every item in `packages/editor/src/toolbar.ts`.
3. Every real-device interaction scenario in `scenarios/*.yaml`.

Do not hand-edit the generated files in `captures/`. Add the missing canonical
fixture, toolbar item, or scenario and regenerate with `just native-cm6-matrix`.

## Commands

```bash
just native-cm6-check                    # schema + source coverage
just native-cm6-matrix                   # write JSON + Markdown matrix
just native-cm6-android                  # all Android interaction scenarios
just native-cm6-android --only checkbox-toggle
just native-cm6-ios --only checkbox-toggle
just native-cm6-factory --platform all   # both available device legs
```

Device runs write `captures/<platform>-last-run.json` and screenshots. The
matrix consumes those reports the next time it is generated.

## Adding a scenario

Each YAML file needs:

- a unique `name`, `feature`, `kind`, and `spec` reference;
- `platforms` declaring which runners own it;
- `input: real` plus the exact gesture/action;
- `observe`, listing every compared outcome;
- a fixture (`note` or `generate`);
- numeric/semantic assertions with tolerances where appropriate.

Add pure tests for new diff or matrix logic. Then prove the scenario fails on
the broken implementation and passes after the fix; retain both-leg evidence in
the run report.
