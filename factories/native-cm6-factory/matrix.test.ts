import assert from "node:assert/strict";
import test from "node:test";

import {
  buildParityMatrix,
  loadInteractionScenarios,
  validateParityMatrix,
} from "./matrix.ts";

test("matrix covers every canonical source without duplicate rows", () => {
  const rows = buildParityMatrix();
  validateParityMatrix(rows);
  assert.ok(rows.filter((row) => row.kind === "markdown-spec").length >= 250);
  assert.ok(rows.filter((row) => row.kind === "toolbar").length >= 10);
  assert.ok(rows.some((row) => row.id === "interaction:checkbox-toggle"));
  assert.ok(rows.some((row) => row.id === "interaction:nested-list-geometry"));
  assert.equal(new Set(rows.map((row) => row.id)).size, rows.length);
});

test("every interaction scenario uses real input on both native platforms", () => {
  for (const scenario of loadInteractionScenarios()) {
    assert.equal(scenario.input, "real", scenario.name);
    assert.deepEqual([...scenario.platforms].sort(), ["android", "ios"]);
    assert.ok(
      scenario.observe.includes("geometry"),
      `${scenario.name} needs geometry evidence`,
    );
    assert.ok(
      scenario.observe.includes("screenshot"),
      `${scenario.name} needs screenshot evidence`,
    );
  }
});

test("known implementation differences are explicit matrix gaps", () => {
  const rows = buildParityMatrix();
  const nested = rows.find(
    (row) => row.id === "interaction:nested-list-geometry",
  );
  const checkbox = rows.find((row) => row.id === "interaction:checkbox-toggle");
  assert.equal(nested?.android.status, "GAP");
  assert.equal(nested?.ios.status, "GAP");
  assert.equal(checkbox?.ios.status, "GAP");
});
