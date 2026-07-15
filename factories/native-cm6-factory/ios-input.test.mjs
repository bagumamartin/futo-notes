import assert from "node:assert/strict";
import test from "node:test";

import {
  hasCheckboxGeometry,
  hasListGeometry,
  roundedTapPoint,
} from "./ios-input.mjs";

test("idb tap coordinates are rounded to integers", () => {
  assert.deepEqual(
    roundedTapPoint({ left: 32, right: 48, top: 76.25, bottom: 94.625 }),
    { x: 40, y: 85 },
  );
});

test("wait predicates reject an early editor snapshot without geometry", () => {
  assert.equal(hasCheckboxGeometry({ checkboxes: [] }), false);
  assert.equal(hasCheckboxGeometry({ checkboxes: [{}] }), true);
  assert.equal(hasListGeometry({ bullets: [{}, {}] }), false);
  assert.equal(hasListGeometry({ bullets: [{}, {}, {}] }), true);
});
