import assert from "node:assert/strict";
import test from "node:test";

import {
  androidLaunchArgs,
  caretScenarioPass,
  editorOpenPlan,
  resolveEditorSwipe,
  shouldDismissIme,
} from "./android-launch.mjs";

test("launches the resolved activity directly instead of monkey", () => {
  assert.deepEqual(androidLaunchArgs("com.futo.notes.dev"), [
    "shell",
    "am",
    "start",
    "-n",
    "com.futo.notes.dev/com.futo.notes.MainActivity",
  ]);
});

test("retries a stale Compose row tap while waiting for the editor", () => {
  assert.deepEqual(editorOpenPlan(), [15, 15, 15]);
});

test("resolves gestures relative to the mounted editor on any emulator size", () => {
  assert.deepEqual(
    resolveEditorSwipe(
      { xFraction: 0.5, y1Fraction: 0.8, y2Fraction: 0.2, durationMs: 120 },
      { x: 0, y: 129, width: 320, height: 487 },
    ),
    { x: 160, y1: 518.6, y2: 226.4, durationMs: 120 },
  );
});

test("does not turn Back into navigation when the editor never focused", () => {
  assert.equal(shouldDismissIme({ focused: false }, null), false);
  assert.equal(shouldDismissIme({ focused: true }, null), false);
  assert.equal(shouldDismissIme({ focused: false }, true), true);
});

test("caret scenario cannot pass when the CM6 oracle or initial tap is dirty", () => {
  const native = {
    offsetStable: true,
    caretOnscreenBefore: true,
    caretLineScrolledOff: true,
    caretOffscreenWhenScrolled: true,
    caretReanchoredOnReturn: true,
  };
  assert.equal(caretScenarioPass(native, true), true);
  assert.equal(caretScenarioPass(native, false), false);
  assert.equal(
    caretScenarioPass({ ...native, caretOnscreenBefore: false }, true),
    false,
  );
});
