import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as yaml from "js-yaml";

import type { SpecCase } from "../../markdown-spec/schema.ts";
import { TOOLBAR_ITEMS } from "../../packages/editor/src/toolbar.ts";

export type Platform = "android" | "ios";
export type RowStatus = "PASS" | "FAIL" | "ERROR" | "GAP" | "NOT_RUN";

export interface PlatformResult {
  status: RowStatus;
  evidence?: string;
  detail?: string;
}

export interface MatrixRow {
  id: string;
  kind: "markdown-spec" | "toolbar" | "interaction";
  feature: string;
  source: string;
  spec: string;
  input: "fixture" | "real";
  observations: string[];
  android: PlatformResult;
  ios: PlatformResult;
}

interface InteractionScenario {
  name: string;
  feature: string;
  kind: string;
  spec: string;
  platforms: Platform[];
  oracle: string;
  input: "real";
  observe: string[];
  note?: string;
  generate?: string;
}

interface GapEntry {
  spec: string;
  reason: string;
}

type GapMap = Record<string, Partial<Record<Platform, GapEntry>>>;

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "../..");
const CASES_DIR = path.join(REPO, "markdown-spec/cases");
const SCENARIOS_DIR = path.join(HERE, "scenarios");
const CAPTURES_DIR = path.join(HERE, "captures");
const GAPS_FILE = path.join(HERE, "gaps.yaml");

function yamlFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...yamlFiles(full));
    else if (/\.ya?ml$/.test(entry.name)) out.push(full);
  }
  return out.sort();
}

function parseYaml<T>(file: string): T {
  return yaml.load(readFileSync(file, "utf8")) as T;
}

export function loadInteractionScenarios(): InteractionScenario[] {
  return yamlFiles(SCENARIOS_DIR).map((file) => {
    const scenario = parseYaml<InteractionScenario>(file);
    validateInteractionScenario(scenario, file);
    return scenario;
  });
}

function validateInteractionScenario(
  scenario: InteractionScenario,
  file: string,
): void {
  const missing = ["name", "feature", "kind", "spec", "oracle", "input"].filter(
    (key) => !(scenario as unknown as Record<string, unknown>)[key],
  );
  if (missing.length) throw new Error(`${file}: missing ${missing.join(", ")}`);
  if (scenario.oracle !== "cm6") throw new Error(`${file}: oracle must be cm6`);
  if (scenario.input !== "real")
    throw new Error(`${file}: interaction input must be real`);
  if (!scenario.note && !scenario.generate)
    throw new Error(`${file}: needs note or generate`);
  if (!Array.isArray(scenario.observe) || scenario.observe.length === 0) {
    throw new Error(`${file}: observe must name at least one outcome`);
  }
  for (const platform of ["android", "ios"] as const) {
    if (!scenario.platforms?.includes(platform)) {
      throw new Error(`${file}: platforms must include ${platform}`);
    }
  }
}

function loadMarkdownRows(): Omit<MatrixRow, "android" | "ios">[] {
  const rows: Omit<MatrixRow, "android" | "ios">[] = [];
  for (const file of yamlFiles(CASES_DIR)) {
    const cases = parseYaml<SpecCase[]>(file);
    if (!Array.isArray(cases))
      throw new Error(`${file}: expected a YAML array`);
    for (const specCase of cases) {
      const observations = new Set([
        "document",
        "selection",
        "rendered-semantics",
      ]);
      if (specCase.moves?.length || specCase.start_cursor)
        observations.add("cursor");
      if (
        specCase.expect?.widgets?.length ||
        specCase.expect?.decorations?.length
      ) {
        observations.add("geometry");
      }
      rows.push({
        id: `markdown:${specCase.name}`,
        kind: "markdown-spec",
        feature: specCase.name,
        source: path.relative(REPO, file),
        spec: "docs/spec/editor.md",
        input: "fixture",
        observations: [...observations],
      });
    }
  }
  return rows;
}

function loadToolbarRows(): Omit<MatrixRow, "android" | "ios">[] {
  return TOOLBAR_ITEMS.map((item) => ({
    id: `toolbar:${item.id}`,
    kind: "toolbar" as const,
    feature: item.label,
    source: "packages/editor/src/toolbar.ts",
    spec: "docs/spec/editor.md#formatting-toolbar-native-mobile",
    input: "real" as const,
    observations: ["document", "selection", "focus", "keyboard", "persistence"],
  }));
}

function loadInteractionRows(): Omit<MatrixRow, "android" | "ios">[] {
  return loadInteractionScenarios().map((scenario) => ({
    id: `interaction:${scenario.name}`,
    kind: "interaction" as const,
    feature: scenario.feature,
    source: `factories/native-cm6-factory/scenarios/${scenario.name}.yaml`,
    spec: scenario.spec,
    input: scenario.input,
    observations: scenario.observe,
  }));
}

function loadGaps(): GapMap {
  return existsSync(GAPS_FILE) ? parseYaml<GapMap>(GAPS_FILE) : {};
}

function loadRunResults(platform: Platform): Map<string, PlatformResult> {
  const file = path.join(CAPTURES_DIR, `${platform}-last-run.json`);
  if (!existsSync(file)) return new Map();
  const parsed = JSON.parse(readFileSync(file, "utf8")) as {
    reports?: Array<{
      name?: string;
      pass?: boolean;
      error?: string;
      skipped?: boolean;
      divergences?: string[];
    }>;
  };
  const results = new Map<string, PlatformResult>();
  for (const report of parsed.reports ?? []) {
    if (!report.name) continue;
    if (report.skipped) continue;
    const id = `interaction:${report.name}`;
    if (report.error) {
      results.set(id, {
        status: "ERROR",
        evidence: path.relative(REPO, file),
        detail: report.error,
      });
    } else {
      results.set(id, {
        status: report.pass ? "PASS" : "FAIL",
        evidence: path.relative(REPO, file),
        detail: report.divergences?.join("; "),
      });
    }
  }
  return results;
}

export function buildParityMatrix(): MatrixRow[] {
  const gaps = loadGaps();
  const runResults = {
    android: loadRunResults("android"),
    ios: loadRunResults("ios"),
  };
  const bases = [
    ...loadMarkdownRows(),
    ...loadToolbarRows(),
    ...loadInteractionRows(),
  ];
  const ids = new Set<string>();
  return bases.map((base) => {
    if (ids.has(base.id)) throw new Error(`duplicate matrix row: ${base.id}`);
    ids.add(base.id);
    const result = (platform: Platform): PlatformResult => {
      const fromRun = runResults[platform].get(base.id);
      const gap = gaps[base.id]?.[platform];
      // Infrastructure errors must stay visible, but a reproduced, documented
      // behavior difference remains a GAP until its spec gap is explicitly
      // closed. This keeps expected red evidence from masquerading as a new
      // regression while still recording the latest live outcome.
      if (fromRun?.status === "ERROR") return fromRun;
      if (gap) {
        const latest = fromRun
          ? ` Latest live run: ${fromRun.status}${fromRun.detail ? ` — ${fromRun.detail}` : ""}.`
          : "";
        return {
          status: "GAP",
          evidence: gap.spec,
          detail: `${gap.reason}${latest}`,
        };
      }
      if (fromRun) return fromRun;
      return { status: "NOT_RUN" };
    };
    return { ...base, android: result("android"), ios: result("ios") };
  });
}

export function validateParityMatrix(rows = buildParityMatrix()): void {
  if (rows.length === 0) throw new Error("parity matrix is empty");
  const ids = new Set<string>();
  const specText = readFileSync(path.join(REPO, "docs/spec/editor.md"), "utf8");
  for (const row of rows) {
    if (ids.has(row.id)) throw new Error(`duplicate matrix row: ${row.id}`);
    ids.add(row.id);
    if (!row.observations.length) throw new Error(`${row.id}: no observations`);
    if (row.kind === "interaction" && row.input !== "real") {
      throw new Error(`${row.id}: interaction is not platform-delivered`);
    }
    for (const platform of ["android", "ios"] as const) {
      const result = row[platform];
      if (result.status === "GAP") {
        if (!result.evidence || !result.detail || !specText.includes("**Gap")) {
          throw new Error(
            `${row.id}/${platform}: gap lacks explicit spec evidence`,
          );
        }
      }
    }
  }
}

function statusCounts(
  rows: MatrixRow[],
  platform: Platform,
): Record<RowStatus, number> {
  const counts: Record<RowStatus, number> = {
    PASS: 0,
    FAIL: 0,
    ERROR: 0,
    GAP: 0,
    NOT_RUN: 0,
  };
  for (const row of rows) counts[row[platform].status]++;
  return counts;
}

function complete(result: PlatformResult): boolean {
  return result.status === "PASS" || result.status === "GAP";
}

export function renderMatrixMarkdown(rows: MatrixRow[]): string {
  const completeRows = rows.filter(
    (row) => complete(row.android) && complete(row.ios),
  ).length;
  const android = statusCounts(rows, "android");
  const ios = statusCounts(rows, "ios");
  const lines = [
    "# Native-vs-CM6 parity matrix",
    "",
    `Generated from ${rows.filter((r) => r.kind === "markdown-spec").length} Markdown fixtures, ` +
      `${rows.filter((r) => r.kind === "toolbar").length} toolbar items, and ` +
      `${rows.filter((r) => r.kind === "interaction").length} interaction scenarios.`,
    "",
    `Completion: ${completeRows}/${rows.length} rows complete on both platforms.`,
    "",
    `Android — PASS ${android.PASS}, GAP ${android.GAP}, FAIL ${android.FAIL}, ERROR ${android.ERROR}, NOT_RUN ${android.NOT_RUN}.`,
    `iOS — PASS ${ios.PASS}, GAP ${ios.GAP}, FAIL ${ios.FAIL}, ERROR ${ios.ERROR}, NOT_RUN ${ios.NOT_RUN}.`,
    "",
    "| Row | Kind | Required observations | Android | iOS | Source |",
    "|---|---|---|---|---|---|",
  ];
  for (const row of rows) {
    lines.push(
      `| ${row.id} | ${row.kind} | ${row.observations.join(", ")} | ` +
        `${row.android.status} | ${row.ios.status} | ${row.source} |`,
    );
  }
  return `${lines.join("\n")}\n`;
}

function main(): void {
  const rows = buildParityMatrix();
  validateParityMatrix(rows);
  const args = new Set(process.argv.slice(2));
  if (args.has("--write")) {
    mkdirSync(CAPTURES_DIR, { recursive: true });
    writeFileSync(
      path.join(CAPTURES_DIR, "parity-matrix.json"),
      `${JSON.stringify(rows, null, 2)}\n`,
    );
    writeFileSync(
      path.join(CAPTURES_DIR, "parity-matrix.md"),
      renderMatrixMarkdown(rows),
    );
    console.log(
      `wrote ${path.join(CAPTURES_DIR, "parity-matrix.md")} (${rows.length} rows)`,
    );
  } else {
    const markdown = renderMatrixMarkdown(rows);
    console.log(markdown.split("\n").slice(0, 9).join("\n"));
  }
  if (
    args.has("--gate") &&
    rows.some((row) => !complete(row.android) || !complete(row.ios))
  ) {
    process.exitCode = 1;
  }
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main();
