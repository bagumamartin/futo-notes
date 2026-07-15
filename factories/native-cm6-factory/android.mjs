#!/usr/bin/env node
// Android native-vs-CM6 parity runner.
//
// Drives the SAME app twice (native-editor pref ON vs OFF → CM6 webview) with
// IDENTICAL real input events and diffs the interaction outcome. The CM6 leg is
// the oracle. See factories/native-cm6-factory/README.md for the run loop.
//
//   node factories/native-cm6-factory/android.mjs [--serial S] [--only name] [--keep]
//
// Native state comes from the debug ContentProvider (content://<pkg>.debug/
// editor); CM6 state comes over CDP against the live EditorView (reached via
// CM6's `.cm-content` DOM back-pointer, see CM6_VIEW). Gestures are injected
// with `adb shell input`, resolved to screen pixels via the state hook so
// nothing is hardcoded per device.

import { execFileSync, spawn } from "node:child_process";
import { readFileSync, writeFileSync, mkdirSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import yaml from "js-yaml";
import WebSocket from "ws";

import {
  androidLaunchArgs,
  caretScenarioPass,
  editorOpenPlan,
  resolveEditorSwipe,
  shouldDismissIme,
} from "./android-launch.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const SCEN_DIR = path.join(HERE, "scenarios");
const CAP_DIR = path.join(HERE, "captures");
const TMP = process.env.TMPDIR || "/tmp";

const args = process.argv.slice(2);
const flag = (name, def) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : def;
};
const has = (name) => args.includes(name);

function discoverSerial() {
  const devices = execFileSync("adb", ["devices"], { encoding: "utf8" })
    .split("\n")
    .slice(1)
    .map((line) => line.trim().split(/\s+/))
    .find(([, state]) => state === "device");
  if (!devices) throw new Error("no authorized Android device or emulator found");
  return devices[0];
}

const SERIAL = flag("--serial", process.env.ANDROID_SERIAL || null) || discoverSerial();
const ONLY = flag("--only", null);
const KEEP = has("--keep");
const PKG = "com.futo.notes.dev";
const AUTH = `${PKG}.debug`;
const VAULT = `/sdcard/Android/data/${PKG}/files/futo-notes`;
const CDP_PORT = Number(process.env.CDP_PORT || 9377);

const delay = (ms) => new Promise((r) => setTimeout(r, ms));

// ── adb plumbing ──────────────────────────────────────────────────────────

function adb(argv, opts = {}) {
  return execFileSync("adb", ["-s", SERIAL, ...argv], {
    encoding: "utf8",
    ...opts,
  });
}
// A single shell string → parsed by the DEVICE shell (so pipes/redirects and
// quoting apply on-device, not locally).
function sh(cmd, opts = {}) {
  return adb(["shell", cmd], opts);
}
function tap(x, y) {
  sh(`input tap ${Math.round(x)} ${Math.round(y)}`);
}
function captureScreenshot(scenario, leg) {
  const dir = path.join(CAP_DIR, "screenshots");
  mkdirSync(dir, { recursive: true });
  const file = path.join(dir, `${scenario}.android.${leg}.png`);
  const png = execFileSync("adb", ["-s", SERIAL, "exec-out", "screencap", "-p"]);
  writeFileSync(file, png);
  return path.relative(HERE, file);
}
function imeVisible() {
  try {
    const dump = sh("dumpsys window insets");
    const matches = [...dump.matchAll(/type=ime[^\n]*visible=(true|false)/gi)];
    if (matches.length) return matches[matches.length - 1][1].toLowerCase() === "true";
  } catch {}
  return null;
}
function clearLogcat() {
  try {
    adb(["logcat", "-c"]);
  } catch {}
}
// Editor + crash tags, for the "capture, don't fix" diagnostics.
function dumpLogcat() {
  try {
    return adb([
      "logcat",
      "-d",
      "-s",
      "FutoNativeEditor:*",
      "FutoEditor:*",
      "FutoToolbarDBG:*",
      "AndroidRuntime:E",
    ]);
  } catch {
    return "";
  }
}
function logcatDiag() {
  const raw = dumpLogcat();
  const lines = raw
    .split("\n")
    .filter((l) =>
      /FutoNativeEditor|FutoEditor|AndroidRuntime|FutoToolbar/.test(l),
    );
  return {
    lineCount: lines.length,
    editEvents: lines.filter((l) => /edit @/.test(l)).length,
    crashes: lines.filter((l) => /AndroidRuntime/.test(l)).length,
    sample: lines.slice(0, 25),
  };
}
function swipe(s) {
  const resolved = resolveEditorSwipe(s, provider("editor").container);
  sh(
    `input swipe ${Math.round(resolved.x)} ${Math.round(resolved.y1)} ${Math.round(resolved.x)} ${Math.round(resolved.y2)} ${resolved.durationMs}`,
  );
}

function decodeB64Cursor(out) {
  const m = out.match(/b64=([A-Za-z0-9+/=]+)/);
  if (!m) throw new Error(`provider returned no b64 row:\n${out}`);
  return JSON.parse(Buffer.from(m[1], "base64").toString("utf8"));
}
// Instant native state (selection, hashes, rects, container origin).
function provider(query) {
  return decodeB64Cursor(
    sh(`content query --uri "content://${AUTH}/${query}" --projection b64`),
  );
}
// Burst scroll sampler — the query BLOCKS on-device for `ms`, so run it async
// and fire the gesture while it samples. Resolves to [[t_ms, scrollY], …].
function providerScrollAsync(ms, interval) {
  const uri = `content://${AUTH}/editor?scroll=1&ms=${ms}&interval=${interval}`;
  return new Promise((resolve, reject) => {
    const p = spawn("adb", [
      "-s",
      SERIAL,
      "shell",
      `content query --uri "${uri}" --projection b64`,
    ]);
    let out = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", () => {});
    p.on("error", reject);
    p.on("close", () => {
      try {
        resolve(decodeB64Cursor(out).samples);
      } catch (e) {
        reject(e);
      }
    });
  });
}

// ── pref flip (native editor on/off) ────────────────────────────────────────

function readPrefs() {
  try {
    return sh(`run-as ${PKG} cat shared_prefs/futo_prefs.xml`);
  } catch {
    return "";
  }
}
function nativePref() {
  const xml = readPrefs();
  const match = xml.match(/<boolean name="native_editor_enabled" value="(true|false)"/);
  return match ? match[1] === "true" : false;
}
// Flip native_editor_enabled in the app's SharedPreferences. Force-stops first
// (the pref is read at screen composition, and a running app would clobber the
// file on exit). Edits IN PLACE via base64 through run-as so nothing else in
// the prefs (storage_mode!) is lost.
function setNativePref(on) {
  sh(`am force-stop ${PKG}`);
  let xml = readPrefs();
  if (!xml.includes("<map>")) {
    throw new Error(
      "futo_prefs.xml missing/unexpected — refusing to stub (would lose storage_mode)",
    );
  }
  const val = on ? "true" : "false";
  if (/name="native_editor_enabled"/.test(xml)) {
    xml = xml.replace(
      /(<boolean name="native_editor_enabled" value=")(?:true|false)(" ?\/>)/,
      `$1${val}$2`,
    );
  } else {
    xml = xml.replace(
      "</map>",
      `    <boolean name="native_editor_enabled" value="${val}" />\n</map>`,
    );
  }
  const b64 = Buffer.from(xml, "utf8").toString("base64");
  sh(
    `run-as ${PKG} sh -c 'echo ${b64} | base64 -d > shared_prefs/futo_prefs.xml'`,
  );
}

// ── note seeding + navigation ────────────────────────────────────────────────

function pushNote(name, content) {
  const local = path.join(TMP, `${name}.md`);
  writeFileSync(local, content);
  adb(["push", local, `${VAULT}/${name}.md`], { stdio: "ignore" });
}
function removeNote(name) {
  sh(`rm -f "${VAULT}/${name}.md"`);
}

function launchApp() {
  adb(androidLaunchArgs(PKG), {
    stdio: "ignore",
  });
}
function dumpUi() {
  sh("uiautomator dump /sdcard/ui.xml", { stdio: "ignore" });
  return sh("cat /sdcard/ui.xml");
}
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
// Exact-text node bounds → tap center. The `"` right after the title excludes
// the multi-line preview blob node (whose text is title + "\n" + preview).
function findRowCenter(xml, title) {
  const re = new RegExp(
    `text="${escapeRe(title)}"[^>]*bounds="\\[(\\d+),(\\d+)\\]\\[(\\d+),(\\d+)\\]"`,
  );
  const m = xml.match(re);
  if (!m) return null;
  const [x1, y1, x2, y2] = [+m[1], +m[2], +m[3], +m[4]];
  return { x: (x1 + x2) / 2, y: (y1 + y2) / 2 };
}

async function openNoteAndWait(title, leg) {
  // Wait for the row to appear (fresh scan after launch), then tap it.
  let center = null;
  for (let i = 0; i < 30 && !center; i++) {
    center = findRowCenter(dumpUi(), title);
    if (!center) await delay(500);
  }
  if (!center)
    throw new Error(`note row "${title}" never appeared in the list`);
  // An unfocused emulator can expose the Compose row before its rendered frame
  // accepts input. Retry the real row tap while retaining a generous mount
  // window; once navigation succeeds the row disappears and we only poll.
  await delay(350);
  for (const polls of editorOpenPlan()) {
    const currentCenter = findRowCenter(dumpUi(), title);
    if (currentCenter) tap(currentCenter.x, currentCenter.y);
    for (let i = 0; i < polls; i++) {
      await delay(300);
      let s;
      try {
        s = provider("editor");
      } catch {
        continue;
      }
      if (leg === "native" && s.hasEngine) return s;
      if (leg === "cm6" && s.container?.kind === "webview") return s;
    }
  }
  throw new Error(`editor (${leg}) never mounted for "${title}"`);
}

// ── CDP (CM6 leg) ────────────────────────────────────────────────────────────

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    ws.on("message", (data) => {
      const msg = JSON.parse(data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(JSON.stringify(msg.error)));
        else resolve(msg.result);
      }
    });
  }
  send(method, params) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expr) {
    const r = await this.send("Runtime.evaluate", {
      expression: expr,
      awaitPromise: true,
      returnByValue: true,
    });
    if (r.exceptionDetails)
      throw new Error(
        JSON.stringify(
          r.exceptionDetails.exception?.description || r.exceptionDetails,
        ),
      );
    return r.result.value;
  }
  close() {
    try {
      this.ws.close();
    } catch {}
  }
}

async function connectCdp() {
  const pid = sh(`pidof ${PKG}`).trim().split(/\s+/)[0];
  if (!pid) throw new Error("app not running — cannot find webview pid");
  const unix = sh("cat /proc/net/unix");
  const socketMatch = unix.match(new RegExp(`webview_devtools_remote_${pid}`));
  if (!socketMatch)
    throw new Error(`no webview devtools socket for pid ${pid}`);
  adb(["forward", `tcp:${CDP_PORT}`, `localabstract:${socketMatch[0]}`]);
  // Find the editor.html page target.
  let pages = [];
  for (let i = 0; i < 20; i++) {
    try {
      pages = await fetch(`http://localhost:${CDP_PORT}/json`).then((r) =>
        r.json(),
      );
      const page = pages.find(
        (p) =>
          p.type === "page" &&
          /editor\.html/.test(p.url) &&
          p.webSocketDebuggerUrl,
      );
      if (page) {
        const ws = new WebSocket(page.webSocketDebuggerUrl);
        await new Promise((res, rej) => {
          ws.once("open", res);
          ws.once("error", rej);
        });
        const cdp = new Cdp(ws);
        await cdp.send("Runtime.enable", {});
        return cdp;
      }
    } catch {}
    await delay(400);
  }
  throw new Error(`no editor.html CDP page after forwarding :${CDP_PORT}`);
}
function teardownCdp() {
  try {
    adb(["forward", "--remove", `tcp:${CDP_PORT}`], { stdio: "ignore" });
  } catch {}
}

// CM6 scroll probe — max of the plausible scroll containers (CSS px).
const CM6_SCROLL = `(()=>{const s=document.querySelector('.cm-scroller');return Math.max(window.scrollY||0,(document.scrollingElement||{}).scrollTop||0,s?s.scrollTop:0)})()`;

// The embed's prod build exposes no getView/__driver, so reach the live
// EditorView through CM6's DOM back-pointer (`.cmTile.view`, with `.cmView` as
// a fallback for other CM6 builds). Inlined into each CDP expression as `V`.
const CM6_VIEW = `(()=>{const c=document.querySelector('.cm-content');const t=c&&(c.cmTile||c.cmView);return t&&t.view})()`;
const cm6 = (body) => `(()=>{const V=${CM6_VIEW};if(!V)return null;${body}})()`;

// ── content generator ────────────────────────────────────────────────────────

function generate(kind) {
  if (kind !== "prose-2500") throw new Error(`unknown generator: ${kind}`);
  const lines = ["# Long scroll note", ""];
  for (let i = 1; i <= 2500; i++) {
    if (i % 25 === 0) lines.push(`## Section ${i / 25}`);
    else if (i % 7 === 0)
      lines.push(`- list item ${i} with a few words to fill the line width`);
    else if (i % 11 === 0) lines.push(`> a quoted aside at line ${i}`);
    else
      lines.push(
        `Paragraph line ${i}: steady prose with a **bold ${i}** and an *aside* moving the eye down.`,
      );
  }
  return lines.join("\n") + "\n";
}

// ── metrics ──────────────────────────────────────────────────────────────────

function travel(samples) {
  if (!samples.length)
    return { start: 0, end: 0, max: 0, travel: 0, settleMs: 0 };
  const ys = samples.map((s) => s[1]);
  const start = ys[0];
  const max = Math.max(...ys);
  const end = ys[ys.length - 1];
  // Settle = last time scroll changed by > 2 units.
  let settleMs = 0;
  for (let i = 1; i < samples.length; i++) {
    if (Math.abs(samples[i][1] - samples[i - 1][1]) > 2)
      settleMs = samples[i][0];
  }
  return { start, end, max, travel: max - start, settleMs };
}

// ══ scenarios ════════════════════════════════════════════════════════════════

async function runFling(scn, note) {
  const g = scn.gesture;
  const legs = {};

  // Oracle leg twice (noise floor) + native.
  for (const key of ["cm6", "cm6b", "native"]) {
    const leg = key === "native" ? "native" : "cm6";
    setNativePref(leg === "native");
    launchApp();
    await openNoteAndWait(note.title, leg);
    await delay(1200); // let styling settle / height map warm

    if (leg === "cm6") {
      const cdp = await connectCdp();
      const dpr = await cdp.eval("window.devicePixelRatio");
      await cdp.eval(
        `window.__js=[];window.__jt=performance.now();window.__ji=setInterval(()=>{window.__js.push([performance.now()-window.__jt,${CM6_SCROLL}])},${g.sampleIntervalMs})`,
      );
      await delay(150);
      for (let i = 0; i < g.swipes; i++) {
        swipe(g.swipe);
        await delay(g.gapMs);
      }
      await delay(g.sampleMs - g.swipes * g.gapMs - 150);
      const raw = await cdp.eval(
        `clearInterval(window.__ji);JSON.stringify(window.__js)`,
      );
      cdp.close();
      teardownCdp();
      const curve = JSON.parse(raw);
      const t = travel(curve);
      legs[key] = {
        unit: "css",
        dpr,
        ...t,
        travelCss: t.travel,
        samples: curve.length,
        curve,
        screenshot: captureScreenshot(scn.name, key),
      };
    } else {
      const before = provider("editor").scrollY;
      clearLogcat();
      const p = providerScrollAsync(g.sampleMs, g.sampleIntervalMs);
      await delay(250);
      for (let i = 0; i < g.swipes; i++) {
        swipe(g.swipe);
        await delay(g.gapMs);
      }
      const curve = await p;
      const t = travel(curve);
      legs[key] = {
        unit: "device-px",
        beforeScroll: before,
        ...t,
        samples: curve.length,
        curve,
        logcat: logcatDiag(),
        screenshot: captureScreenshot(scn.name, key),
      };
    }
  }

  const dpr = legs.cm6.dpr || 1;
  legs.native.travelCss = legs.native.travel / dpr;
  const cm6Travel = (legs.cm6.travelCss + legs.cm6b.travelCss) / 2;
  const ratio = cm6Travel > 0 ? legs.native.travelCss / cm6Travel : 0;
  const noiseFloor =
    Math.abs(legs.cm6.travelCss - legs.cm6b.travelCss) / (cm6Travel || 1);

  // Curve shape → which failure class. Peak per-sample velocity in CSS px/ms.
  const peakVel = (leg, div = 1) => {
    const c = leg.curve || [];
    let peak = 0;
    for (let i = 1; i < c.length; i++) {
      const dv = Math.abs(c[i][1] - c[i - 1][1]);
      const dt = Math.max(1, c[i][0] - c[i - 1][0]);
      peak = Math.max(peak, dv / dt);
    }
    return peak / div;
  };
  const nativePeak = peakVel(legs.native, dpr);
  const cm6Peak = peakVel(legs.cm6);
  const frictionClass =
    nativePeak < cm6Peak * 0.5
      ? "uniformly-slower — native never reaches CM6 peak fling velocity (points at ViewConfiguration flingVelocity / nested-scroll interception, not styling frame-steal)"
      : "truncated-fling — comparable peak velocity but momentum dies early (points at frame-steal / touch interception during the fling)";

  const divergences = [];
  const pass = ratio >= scn.assert.nativeTravelRatioMin;
  if (!pass) {
    divergences.push(
      `native fling travel ${legs.native.travelCss.toFixed(0)}css is ${(ratio * 100).toFixed(0)}% of CM6 ${cm6Travel.toFixed(0)}css (min ${(scn.assert.nativeTravelRatioMin * 100).toFixed(0)}%)`,
    );
  }
  return {
    pass,
    ratio,
    ratioMin: scn.assert.nativeTravelRatioMin,
    cm6TravelCss: cm6Travel,
    nativeTravelCss: legs.native.travelCss,
    oracleNoiseFloor: noiseFloor,
    nativeSettleMs: legs.native.settleMs,
    cm6SettleMs: legs.cm6.settleMs,
    diagnostics: {
      nativePeakVelCssPerMs: +nativePeak.toFixed(2),
      cm6PeakVelCssPerMs: +cm6Peak.toFixed(2),
      frictionClass,
      nativeLogcat: legs.native.logcat,
    },
    legs,
    divergences,
  };
}

async function runCheckbox(scn, note) {
  const out = { legs: {}, divergences: [] };

  // CM6 (oracle): resolve the checkbox wrapper rect, tap, read content.
  setNativePref(false);
  launchApp();
  await openNoteAndWait(note.title, "cm6");
  await delay(800);
  {
    const cdp = await connectCdp();
    const dpr = await cdp.eval("window.devicePixelRatio");
    const before = await cdp.eval("window.FutoEditor.getContent()");
    const stateBefore = await cdp.eval(
      cm6("return {anchor:V.state.selection.main.anchor,head:V.state.selection.main.head,focused:V.hasFocus}"),
    );
    const keyboardBefore = imeVisible();
    const rect = await cdp.eval(
      `(()=>{const el=document.querySelector('.cm-md-task-checkbox-wrapper');if(!el)return null;const r=el.getBoundingClientRect();return{left:r.left,top:r.top,right:r.right,bottom:r.bottom}})()`,
    );
    const container = provider("editor").container;
    let tapped = null;
    if (rect) {
      tapped = {
        x: container.x + ((rect.left + rect.right) / 2) * dpr,
        y: container.y + ((rect.top + rect.bottom) / 2) * dpr,
      };
      tap(tapped.x, tapped.y);
      await delay(700);
    }
    const after = await cdp.eval("window.FutoEditor.getContent()");
    const stateAfter = await cdp.eval(
      cm6("return {anchor:V.state.selection.main.anchor,head:V.state.selection.main.head,focused:V.hasFocus}"),
    );
    const keyboardAfter = imeVisible();
    const screenshot = captureScreenshot(scn.name, "cm6");
    cdp.close();
    teardownCdp();
    out.legs.cm6 = {
      foundCheckbox: !!rect,
      tapped,
      docChanged: before !== after,
      checkedPresent: after.includes(scn.assert.checkedMarker),
      selectionBefore: stateBefore,
      selectionAfter: stateAfter,
      selectionStable:
        stateBefore?.anchor === stateAfter?.anchor && stateBefore?.head === stateAfter?.head,
      focusStable: stateBefore?.focused === stateAfter?.focused,
      keyboardBefore,
      keyboardAfter,
      keyboardStable: keyboardBefore == null || keyboardAfter == null || keyboardBefore === keyboardAfter,
      screenshot,
    };
  }

  // Native: resolve the task line rect, tap near its left (checkbox glyph).
  // Re-seed first — the CM6 leg SAVED its toggle ("- [x]") to the shared note
  // file, so without this the native leg would open "- [x]" and correctly
  // toggle it back to "- [ ]", failing the checkedMarker check on a working
  // editor. Both legs must start from the same unchecked source.
  setNativePref(true);
  pushNote(note.title, scn.note ?? generate(scn.generate));
  launchApp();
  await openNoteAndWait(note.title, "native");
  await delay(600);
  {
    const before = provider(`editor?line=${scn.target.taskLine}`);
    const lr = before.lineRect;
    const hashBefore = before.textHash;
    const keyboardBefore = imeVisible();
    let tapped = null;
    clearLogcat();
    if (lr?.valid) {
      // Checkbox glyph sits at the line's left; tap ~28px in, vertical centre.
      tapped = { x: lr.left + 28, y: (lr.top + lr.bottom) / 2 };
      tap(tapped.x, tapped.y);
      await delay(700);
    }
    const diag = logcatDiag();
    const after = provider("editor");
    const keyboardAfter = imeVisible();
    // Read the file to report the actual marker state on disk.
    let fileHasChecked = false;
    try {
      fileHasChecked = sh(`cat "${VAULT}/${note.title}.md"`).includes(
        scn.assert.checkedMarker,
      );
    } catch {}
    out.legs.native = {
      lineRectValid: !!lr?.valid,
      tapped,
      docChanged: hashBefore !== after.textHash,
      caretMovedTo: after.selStart,
      checkedPresent: fileHasChecked,
      persisted: fileHasChecked,
      selectionBefore: { anchor: before.selStart, head: before.selEnd },
      selectionAfter: { anchor: after.selStart, head: after.selEnd },
      selectionStable: before.selStart === after.selStart && before.selEnd === after.selEnd,
      focusStable: before.focused === after.focused,
      keyboardBefore,
      keyboardAfter,
      keyboardStable: keyboardBefore == null || keyboardAfter == null || keyboardBefore === keyboardAfter,
      screenshot: captureScreenshot(scn.name, "native"),
      logcat: diag, // where the tap went: an "edit @" would mean a doc mutation
    };
  }

  const cm6Pass =
    out.legs.cm6.docChanged &&
    out.legs.cm6.checkedPresent &&
    (!scn.assert.selectionUnchanged || out.legs.cm6.selectionStable) &&
    (!scn.assert.focusUnchanged || out.legs.cm6.focusStable) &&
    (!scn.assert.keyboardUnchanged || out.legs.cm6.keyboardStable);
  const nativePass =
    out.legs.native.docChanged &&
    out.legs.native.checkedPresent &&
    (!scn.assert.selectionUnchanged || out.legs.native.selectionStable) &&
    (!scn.assert.focusUnchanged || out.legs.native.focusStable) &&
    (!scn.assert.keyboardUnchanged || out.legs.native.keyboardStable) &&
    (!scn.assert.persisted || out.legs.native.persisted);
  out.cm6Pass = cm6Pass;
  out.nativePass = nativePass;
  out.pass = cm6Pass && nativePass;
  if (!nativePass) {
    out.divergences.push(
      `native checkbox tap diverged: changed=${out.legs.native.docChanged}, checked=${out.legs.native.checkedPresent}, selectionStable=${out.legs.native.selectionStable}, focusStable=${out.legs.native.focusStable}, keyboardStable=${out.legs.native.keyboardStable}, persisted=${out.legs.native.persisted}`,
    );
  }
  if (!cm6Pass) out.divergences.push("CM6 checkbox oracle did not baseline clean; inspect instrumentation");
  return out;
}

function listGeometryVerdict(leg, expectedGlyphs, expectedStep, tolerance) {
  const glyphsPass = JSON.stringify(leg.glyphs) === JSON.stringify(expectedGlyphs);
  const stepsPass = leg.indentSteps.length === expectedGlyphs.length - 1 &&
    leg.indentSteps.every((step) => Math.abs(step - expectedStep) <= tolerance);
  return { glyphsPass, stepsPass, pass: glyphsPass && stepsPass };
}

async function runListGeometry(scn, note) {
  const out = { legs: {}, divergences: [] };

  setNativePref(false);
  launchApp();
  await openNoteAndWait(note.title, "cm6");
  await delay(800);
  let dpr = 1;
  {
    const cdp = await connectCdp();
    dpr = await cdp.eval("window.devicePixelRatio");
    const markers = await cdp.eval(`(()=>[...document.querySelectorAll('.cm-md-bullet')]
      .filter(el => ['•','◦','▪'].includes((el.textContent||'').trim()))
      .map(el => { const r=el.getBoundingClientRect(); return {glyph:(el.textContent||'').trim(),left:r.left,right:r.right}; }))()`);
    const lefts = markers.map((marker) => marker.left);
    out.legs.cm6 = {
      glyphs: markers.map((marker) => marker.glyph),
      markerLefts: lefts,
      indentSteps: lefts.slice(1).map((left, index) => left - lefts[index]),
      selection: await cdp.eval(cm6("return {anchor:V.state.selection.main.anchor,head:V.state.selection.main.head}")),
      screenshot: captureScreenshot(scn.name, "cm6"),
    };
    cdp.close();
    teardownCdp();
  }

  setNativePref(true);
  launchApp();
  await openNoteAndWait(note.title, "native");
  await delay(600);
  {
    const geometries = [0, 1, 2].map((line) => provider(`editor?line=${line}`).lineGeometry);
    const lefts = geometries.map((geometry) => geometry?.markerLeft / dpr);
    out.legs.native = {
      glyphs: geometries.map((geometry) => geometry?.glyph ?? ""),
      markerLefts: lefts,
      contentLefts: geometries.map((geometry) => geometry?.contentLeft / dpr),
      reportedIndents: geometries.map((geometry) => geometry?.indentPx / dpr),
      indentSteps: lefts.slice(1).map((left, index) => left - lefts[index]),
      selection: (() => {
        const state = provider("editor");
        return { anchor: state.selStart, head: state.selEnd };
      })(),
      screenshot: captureScreenshot(scn.name, "native"),
    };
  }

  const expectedGlyphs = scn.assert.glyphs;
  const expectedStep = scn.assert.indentStep;
  const tolerance = scn.assert.tolerance;
  const cm6Verdict = listGeometryVerdict(out.legs.cm6, expectedGlyphs, expectedStep, tolerance);
  const nativeVerdict = listGeometryVerdict(out.legs.native, expectedGlyphs, expectedStep, tolerance);
  out.cm6Pass = cm6Verdict.pass;
  out.nativePass = nativeVerdict.pass;
  out.pass = cm6Verdict.pass && nativeVerdict.pass;
  if (!cm6Verdict.pass) {
    out.divergences.push(
      `CM6 list oracle did not baseline clean: glyphs=${out.legs.cm6.glyphs.join(" ")} steps=${out.legs.cm6.indentSteps.map((n) => n.toFixed(1)).join(",")}`,
    );
  }
  if (!nativeVerdict.glyphsPass) {
    out.divergences.push(
      `native list glyphs ${out.legs.native.glyphs.join(" ")} != CM6 contract ${expectedGlyphs.join(" ")}`,
    );
  }
  if (!nativeVerdict.stepsPass) {
    out.divergences.push(
      `native nesting steps ${out.legs.native.indentSteps.map((n) => n.toFixed(1)).join(",")} logical px != ${expectedStep}±${tolerance}`,
    );
  }
  return out;
}

async function runCaretScroll(scn, note) {
  const out = { legs: {}, divergences: [] };
  const g = scn.gesture;
  const line = scn.setup.caretLine;

  // ── CM6 oracle ──
  setNativePref(false);
  launchApp();
  await openNoteAndWait(note.title, "cm6");
  await delay(1000);
  {
    const cdp = await connectCdp();
    // Place the caret at line `line` programmatically (no scrollIntoView). A
    // real tap can't be aimed at a specific line here: focusing raises the IME,
    // which shifts the visual viewport and makes screen→line non-linear. The
    // invariant under test (scroll must not move the selection) is independent
    // of HOW the caret was placed, so this keeps the CM6 leg keyboard-free while
    // the native leg tap-places (documented asymmetry in the README).
    await cdp.eval(
      cm6(
        `V.dispatch({selection:{anchor:V.state.doc.line(${line}).from+4}});return true`,
      ),
    );
    await delay(400);
    const cm6H = await cdp.eval("window.innerHeight");
    // coordsAtPos measures the layout position even when it's scrolled out of
    // view (returns a rect with a negative/overshoot top), so "off-screen" is a
    // BAND test against the CSS viewport, not a null check.
    const CARET_RECT = cm6(
      `const c=V.coordsAtPos(V.state.selection.main.head);return c?{top:Math.round(c.top),bottom:Math.round(c.bottom)}:null`,
    );
    const HEAD = cm6("return V.state.selection.main.head");
    const headBefore = await cdp.eval(HEAD);
    const rectBefore = await cdp.eval(CARET_RECT);
    for (let i = 0; i < g.downSwipes; i++) {
      swipe(g.swipe);
      await delay(g.gapMs);
    }
    await delay(g.settleMs);
    const headAfterDown = await cdp.eval(HEAD);
    const rectAfterDown = await cdp.eval(CARET_RECT);
    for (let i = 0; i < g.upSwipes; i++) {
      swipe({
        ...g.swipe,
        y1Fraction: g.swipe.y2Fraction,
        y2Fraction: g.swipe.y1Fraction,
      });
      await delay(g.gapMs);
    }
    await delay(g.settleMs);
    const headAfterUp = await cdp.eval(HEAD);
    const rectAfterUp = await cdp.eval(CARET_RECT);
    cdp.close();
    teardownCdp();
    const inBandCss = (r) => !!r && r.bottom > 0 && r.top < cm6H;
    out.legs.cm6 = {
      headBefore,
      headAfterDown,
      headAfterUp,
      offsetStable:
        headBefore === headAfterDown && headAfterDown === headAfterUp,
      caretOnscreenBefore: inBandCss(rectBefore),
      caretOffscreenWhenScrolled: !inBandCss(rectAfterDown),
      caretReanchoredOnReturn: inBandCss(rectAfterUp),
      viewportCss: cm6H,
      rects: {
        before: rectBefore,
        afterDown: rectAfterDown,
        afterUp: rectAfterUp,
      },
      screenshot: captureScreenshot(scn.name, "cm6"),
    };
  }

  // ── native ──
  setNativePref(true);
  launchApp();
  await openNoteAndWait(note.title, "native");
  await delay(800);
  {
    const target = provider(`editor?line=${line - 1}`); // 0-based doc line
    const lr = target.lineRect;
    if (lr?.valid) {
      tap((lr.left + lr.right) / 2, (lr.top + lr.bottom) / 2);
      await delay(500);
    }
    const focusedState = provider("editor");
    if (shouldDismissIme(focusedState, imeVisible())) {
      sh("input keyevent KEYCODE_BACK"); // drop the IME, never navigate back
      await delay(400);
    }
    const before = provider("editor");
    clearLogcat();
    for (let i = 0; i < g.downSwipes; i++) {
      swipe(g.swipe);
      await delay(g.gapMs);
    }
    await delay(g.settleMs);
    const scrollDiag = logcatDiag(); // did onSelectionChanged/edit fire during scroll?
    const afterDown = provider("editor");
    for (let i = 0; i < g.upSwipes; i++) {
      swipe({
        ...g.swipe,
        y1Fraction: g.swipe.y2Fraction,
        y2Fraction: g.swipe.y1Fraction,
      });
      await delay(g.gapMs);
    }
    await delay(g.settleMs);
    const afterUp = provider("editor");

    const band = (s) => ({
      top: s.container.y,
      bottom: s.container.y + s.container.height,
    });
    const caretInBand = (s) => {
      if (!s.caret) return false;
      const b = band(s);
      return s.caret.bottom > b.top && s.caret.top < b.bottom;
    };
    const caretLineScrolledOff =
      afterDown.firstVisibleDocLine > line - 1 ||
      afterDown.lastVisibleDocLine < line - 1;
    out.legs.native = {
      headBefore: before.selStart,
      headAfterDown: afterDown.selStart,
      headAfterUp: afterUp.selStart,
      offsetStable:
        before.selStart === afterDown.selStart &&
        afterDown.selStart === afterUp.selStart,
      caretOnscreenBefore: caretInBand(before),
      caretLineScrolledOff,
      caretOnscreenWhenScrolled: caretInBand(afterDown),
      // Correct behaviour: if the line scrolled off, the caret should NOT be in-band.
      caretOffscreenWhenScrolled: caretLineScrolledOff
        ? !caretInBand(afterDown)
        : null,
      caretReanchoredOnReturn: caretInBand(afterUp),
      rects: {
        before: before.caret,
        afterDown: afterDown.caret,
        afterUp: afterUp.caret,
      },
      visibleAfterDown: [
        afterDown.firstVisibleDocLine,
        afterDown.lastVisibleDocLine,
      ],
      logcat: scrollDiag,
      screenshot: captureScreenshot(scn.name, "native"),
    };
  }

  const n = out.legs.native;
  const c = out.legs.cm6;
  // Invariant (a): scrolling must not move the SOURCE selection.
  if (!n.offsetStable) {
    out.divergences.push(
      `(a) native caret OFFSET drifts on scroll: ${n.headBefore}→${n.headAfterDown}→${n.headAfterUp}; CM6 holds it at ${c.headBefore}`,
    );
  }
  // Invariant (b): when the caret's line scrolls off, the caret leaves the
  // viewport with it. On native the offset drift makes the caret jump to a
  // new on-screen line instead — so it stays in-band while its original line
  // (${line}) is gone. CM6 keeps the offset and its caret rect leaves the band.
  if (
    n.caretLineScrolledOff &&
    n.caretOnscreenWhenScrolled &&
    c.caretOffscreenWhenScrolled
  ) {
    out.divergences.push(
      `(b) native caret stays in the viewport (rect top ${n.rects.afterDown?.top}px) though line ${line} scrolled off [visible ${n.visibleAfterDown.join("..")}]; CM6 caret correctly left the viewport (rect top ${c.rects.afterDown?.top}px, viewport ${c.viewportCss}css)`,
    );
  }
  // The CM6 oracle should satisfy all three; flag if it didn't (instrumentation).
  const cm6Clean =
    c.offsetStable && c.caretOffscreenWhenScrolled && c.caretReanchoredOnReturn;
  if (!cm6Clean) {
    out.divergences.push(
      `oracle (CM6) did NOT baseline clean: offsetStable=${c.offsetStable} offscreen=${c.caretOffscreenWhenScrolled} reanchor=${c.caretReanchoredOnReturn} — check instrumentation`,
    );
  }
  out.cm6Clean = cm6Clean;
  out.pass = caretScenarioPass(n, cm6Clean);
  return out;
}

// ══ driver ═══════════════════════════════════════════════════════════════════

const RUNNERS = {
  fling: runFling,
  checkbox: runCheckbox,
  "list-geometry": runListGeometry,
  "caret-scroll": runCaretScroll,
};

async function main() {
  mkdirSync(CAP_DIR, { recursive: true });
  const originalNativePref = nativePref();
  const files = readdirSync(SCEN_DIR).filter((f) => /\.ya?ml$/.test(f));
  const scenarios = files
    .map((f) => yaml.load(readFileSync(path.join(SCEN_DIR, f), "utf8")))
    .filter((s) => !ONLY || s.name === ONLY);

  console.log(
    `native-cm6 factory (Android) — device ${SERIAL}, ${scenarios.length} scenario(s)\n`,
  );
  const reports = [];
  const seeded = [];
  try {
    for (const scn of scenarios) {
      const title = `_judge-${scn.name}`;
      const content = scn.note ?? generate(scn.generate);
      pushNote(title, content);
      seeded.push(title);
      const note = { title };
      console.log(`▶ ${scn.name} — ${scn.kind}`);
      let report;
      try {
        report = await RUNNERS[scn.kind](scn, note);
      } catch (e) {
        report = { error: String(e.stack || e) };
        console.log(`  ERROR ${e.message}`);
      }
      report.name = scn.name;
      report.kind = scn.kind;
      reports.push(report);
      printReport(report);
      console.log("");
    }
  } finally {
    if (!KEEP) for (const t of seeded) removeNote(t);
    setNativePref(originalNativePref);
    sh(`am force-stop ${PKG}`);
    teardownCdp();
  }

  writeFileSync(
    path.join(CAP_DIR, "android-last-run.json"),
    JSON.stringify(
      { device: SERIAL, when: new Date().toISOString(), reports },
      null,
      2,
    ),
  );
  console.log(`\nwrote ${path.join(CAP_DIR, "android-last-run.json")}`);
  const failed = reports.filter((r) => r.error || r.pass === false);
  const errored = reports.filter((r) => r.error);
  console.log(
    `\n${reports.length - errored.length}/${reports.length} scenarios ran; ${failed.length} failed parity.`,
  );
  process.exit(errored.length ? 2 : failed.length ? 1 : 0);
}

function printReport(r) {
  if (r.error) return;
  for (const d of r.divergences ?? []) console.log(`  ✗ ${d}`);
  if (r.kind === "fling") {
    console.log(
      `  native ${r.nativeTravelCss.toFixed(0)}css vs CM6 ${r.cm6TravelCss.toFixed(0)}css → ratio ${(r.ratio * 100).toFixed(0)}% (min ${(r.ratioMin * 100).toFixed(0)}%), oracle noise ±${(r.oracleNoiseFloor * 100).toFixed(1)}%`,
    );
    console.log(
      `  settle: native ${Math.round(r.nativeSettleMs)}ms, CM6 ${Math.round(r.cm6SettleMs)}ms`,
    );
    console.log(
      `  peak vel: native ${r.diagnostics.nativePeakVelCssPerMs}css/ms, CM6 ${r.diagnostics.cm6PeakVelCssPerMs}css/ms`,
    );
    console.log(`  friction class → ${r.diagnostics.frictionClass}`);
  } else if (r.kind === "checkbox") {
    console.log(`  CM6 toggled=${r.cm6Pass}  native toggled=${r.nativePass}`);
    console.log(
      `  native: caret moved to offset ${r.legs.native.caretMovedTo}, ${r.legs.native.logcat.editEvents} edit event(s) in logcat (0 = no doc mutation)`,
    );
  } else if (r.kind === "caret-scroll") {
    console.log(
      `  native offsetStable=${r.legs.native.offsetStable} reanchor=${r.legs.native.caretReanchoredOnReturn}; CM6 baseline clean=${r.cm6Clean}`,
    );
    console.log(
      `  native scroll fired ${r.legs.native.logcat.editEvents} edit event(s), ${r.legs.native.logcat.lineCount} editor log line(s)`,
    );
  } else if (r.kind === "list-geometry") {
    console.log(
      `  CM6 glyphs=${r.legs.cm6.glyphs.join(" ")} steps=${r.legs.cm6.indentSteps.map((n) => n.toFixed(1)).join(",")}; native glyphs=${r.legs.native.glyphs.join(" ")} steps=${r.legs.native.indentSteps.map((n) => n.toFixed(1)).join(",")}`,
    );
  }
  if ((r.divergences ?? []).length === 0)
    console.log("  ✓ parity");
}

main().catch((e) => {
  console.error(e);
  teardownCdp();
  process.exit(2);
});
