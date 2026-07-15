#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import yaml from "js-yaml";

import {
  hasCheckboxGeometry,
  hasListGeometry,
  roundedTapPoint,
} from "./ios-input.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const SCENARIOS = path.join(HERE, "scenarios");
const CAPTURES = path.join(HERE, "captures");
const PKG = "com.futo.notes.dev";
const args = process.argv.slice(2);
const flag = (name, fallback = null) => {
  const index = args.indexOf(name);
  return index >= 0 ? args[index + 1] : fallback;
};
const ONLY = flag("--only");
const KEEP = args.includes("--keep");
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function command(bin, argv, options = {}) {
  return execFileSync(bin, argv, { encoding: "utf8", ...options });
}

function discoverBootedSimulator() {
  const requested = flag("--udid", process.env.IDB_UDID || null);
  if (requested) return requested;
  const parsed = JSON.parse(
    command("xcrun", ["simctl", "list", "devices", "booted", "-j"]),
  );
  for (const devices of Object.values(parsed.devices ?? {})) {
    const booted = devices.find(
      (device) => device.state === "Booted" && device.isAvailable !== false,
    );
    if (booted) return booted.udid;
  }
  throw new Error(
    "no booted iOS simulator; boot one and install the Debug app first",
  );
}

const UDID = discoverBootedSimulator();
const APP_CONTAINER = command("xcrun", [
  "simctl",
  "get_app_container",
  UDID,
  PKG,
  "data",
]).trim();
const FIXTURE = path.join(APP_CONTAINER, "Documents/parity-fixture.md");
const STATE = path.join(APP_CONTAINER, "Documents/parity-state.json");

function terminate() {
  try {
    command("xcrun", ["simctl", "terminate", UDID, PKG], { stdio: "ignore" });
  } catch {}
}

function seed(markdown) {
  mkdirSync(path.dirname(FIXTURE), { recursive: true });
  writeFileSync(FIXTURE, markdown);
  rmSync(STATE, { force: true });
}

function launch(leg) {
  terminate();
  command("xcrun", [
    "simctl",
    "launch",
    "--terminate-running-process",
    UDID,
    PKG,
    "-futo.parityHarness",
    leg === "native" ? "-futo.parityNative" : "-futo.parityCM6",
  ]);
}

function notifyDump() {
  command("xcrun", [
    "simctl",
    "spawn",
    UDID,
    "notifyutil",
    "-p",
    "futo.parity.dump",
  ]);
}

async function state(accept = () => true) {
  for (let attempt = 0; attempt < 30; attempt++) {
    try {
      notifyDump();
      await delay(150);
      if (existsSync(STATE)) {
        const parsed = JSON.parse(readFileSync(STATE, "utf8"));
        if (!parsed.error && accept(parsed)) return parsed;
      }
    } catch {}
    await delay(200);
  }
  throw new Error(
    "parity state hook did not answer; install a current Debug build",
  );
}

function tap(x, y) {
  command("idb", ["ui", "tap", "--udid", UDID, String(x), String(y)]);
}

function screenshot(scenario, leg) {
  const dir = path.join(CAPTURES, "screenshots");
  mkdirSync(dir, { recursive: true });
  const file = path.join(dir, `${scenario}.ios.${leg}.png`);
  command("idb", ["screenshot", "--udid", UDID, file]);
  return path.relative(HERE, file);
}

function sameSelection(a, b) {
  return a?.anchor === b?.anchor && a?.head === b?.head;
}

async function openLeg(scenario, markdown, leg, accept) {
  seed(markdown);
  launch(leg);
  await delay(900);
  const before = await state(accept);
  return { before, screenshotBefore: screenshot(scenario, `${leg}-before`) };
}

async function runCheckbox(scenario) {
  const out = { legs: {}, divergences: [] };
  for (const leg of ["cm6", "native"]) {
    const opened = await openLeg(
      scenario.name,
      scenario.note,
      leg,
      hasCheckboxGeometry,
    );
    const checkbox = opened.before.checkboxes?.[0];
    if (!checkbox) throw new Error(`${leg}: checkbox geometry missing`);
    const point = roundedTapPoint(checkbox);
    tap(point.x, point.y);
    await delay(650);
    const after = await state();
    const persisted = readFileSync(FIXTURE, "utf8").includes(
      scenario.assert.checkedMarker,
    );
    out.legs[leg] = {
      before: opened.before,
      after,
      tapped: point,
      checkedPresent: after.checkedPresent === true,
      selectionStable: sameSelection(opened.before.selection, after.selection),
      focusStable: opened.before.focused === after.focused,
      keyboardStable: opened.before.keyboardVisible === after.keyboardVisible,
      persisted,
      screenshotBefore: opened.screenshotBefore,
      screenshotAfter: screenshot(scenario.name, `${leg}-after`),
    };
  }
  const verdict = (leg) =>
    leg.checkedPresent &&
    leg.persisted &&
    (!scenario.assert.selectionUnchanged || leg.selectionStable) &&
    (!scenario.assert.focusUnchanged || leg.focusStable) &&
    (!scenario.assert.keyboardUnchanged || leg.keyboardStable);
  out.cm6Pass = verdict(out.legs.cm6);
  out.nativePass = verdict(out.legs.native);
  out.pass = out.cm6Pass && out.nativePass;
  if (!out.cm6Pass)
    out.divergences.push("CM6 checkbox oracle did not baseline clean");
  if (!out.nativePass) {
    out.divergences.push(
      `native checkbox: checked=${out.legs.native.checkedPresent}, selectionStable=${out.legs.native.selectionStable}, focusStable=${out.legs.native.focusStable}, keyboardStable=${out.legs.native.keyboardStable}, persisted=${out.legs.native.persisted}`,
    );
  }
  return out;
}

function geometry(leg) {
  const bullets = (leg.bullets ?? []).slice(0, 3);
  const lefts = bullets.map((bullet) => Number(bullet.left));
  return {
    glyphs: bullets.map((bullet) => bullet.glyph),
    markerLefts: lefts,
    indentSteps: lefts.slice(1).map((left, index) => left - lefts[index]),
    reportedIndents: bullets
      .map((bullet) => bullet.indent)
      .filter((value) => value != null),
  };
}

async function runListGeometry(scenario) {
  const out = { legs: {}, divergences: [] };
  for (const leg of ["cm6", "native"]) {
    const opened = await openLeg(
      scenario.name,
      scenario.note,
      leg,
      hasListGeometry,
    );
    out.legs[leg] = {
      ...geometry(opened.before),
      selection: opened.before.selection,
      screenshot: screenshot(scenario.name, leg),
    };
  }
  const verdict = (leg) =>
    JSON.stringify(leg.glyphs) === JSON.stringify(scenario.assert.glyphs) &&
    leg.indentSteps.length === 2 &&
    leg.indentSteps.every(
      (step) =>
        Math.abs(step - scenario.assert.indentStep) <=
        scenario.assert.tolerance,
    );
  out.cm6Pass = verdict(out.legs.cm6);
  out.nativePass = verdict(out.legs.native);
  out.pass = out.cm6Pass && out.nativePass;
  if (!out.cm6Pass) {
    out.divergences.push(
      `CM6 geometry baseline failed: ${JSON.stringify(out.legs.cm6)}`,
    );
  }
  if (!out.nativePass) {
    out.divergences.push(
      `native list glyphs=${out.legs.native.glyphs.join(" ")} steps=${out.legs.native.indentSteps.map((n) => n.toFixed(1)).join(",")} expected ${scenario.assert.indentStep}±${scenario.assert.tolerance}`,
    );
  }
  return out;
}

const RUNNERS = { checkbox: runCheckbox, "list-geometry": runListGeometry };

async function main() {
  mkdirSync(CAPTURES, { recursive: true });
  const scenarios = readdirSync(SCENARIOS)
    .filter((file) => /\.ya?ml$/.test(file))
    .map((file) => yaml.load(readFileSync(path.join(SCENARIOS, file), "utf8")))
    .filter((scenario) => !ONLY || scenario.name === ONLY);
  const reports = [];
  try {
    for (const scenario of scenarios) {
      console.log(`▶ ${scenario.name} — ${scenario.kind}`);
      const runner = RUNNERS[scenario.kind];
      if (!runner) {
        reports.push({
          name: scenario.name,
          kind: scenario.kind,
          skipped: true,
          divergences: [
            "iOS real-input runner not implemented for this interaction class",
          ],
        });
        console.log(
          "  SKIP — iOS real-input adapter not implemented for this scenario class",
        );
        continue;
      }
      try {
        const report = await runner(scenario);
        reports.push({ ...report, name: scenario.name, kind: scenario.kind });
        for (const divergence of report.divergences)
          console.log(`  ✗ ${divergence}`);
        if (report.pass) console.log("  ✓ parity");
      } catch (error) {
        reports.push({
          name: scenario.name,
          kind: scenario.kind,
          error: String(error.stack || error),
        });
        console.log(`  ERROR ${error.message}`);
      }
    }
  } finally {
    terminate();
    if (!KEEP) {
      rmSync(FIXTURE, { force: true });
      rmSync(STATE, { force: true });
    }
  }
  const output = path.join(CAPTURES, "ios-last-run.json");
  writeFileSync(
    output,
    `${JSON.stringify({ device: UDID, when: new Date().toISOString(), reports }, null, 2)}\n`,
  );
  console.log(`wrote ${output}`);
  const errors = reports.filter((report) => report.error);
  const incomplete = reports.filter(
    (report) => report.skipped || report.pass === false,
  );
  process.exit(errors.length ? 2 : incomplete.length ? 1 : 0);
}

main().catch((error) => {
  console.error(error);
  terminate();
  process.exit(2);
});
