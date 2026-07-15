#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const argv = process.argv.slice(2);
const platformAt = argv.indexOf("--platform");
const platform = platformAt >= 0 ? argv[platformAt + 1] : "all";
const forwarded = argv.filter(
  (_, index) => index !== platformAt && index !== platformAt + 1,
);

if (!["android", "ios", "all"].includes(platform)) {
  console.error(`unknown platform ${platform}; expected android, ios, or all`);
  process.exit(2);
}

function run(script, args) {
  const result = spawnSync(
    process.execPath,
    [path.join(HERE, script), ...args],
    {
      stdio: "inherit",
      env: process.env,
    },
  );
  return result.status ?? 2;
}

const statuses = [];
if (platform === "android" || platform === "all")
  statuses.push(run("android.mjs", forwarded));
if (platform === "ios" || platform === "all")
  statuses.push(run("ios.mjs", forwarded));

process.exit(
  statuses.includes(2) ? 2 : statuses.some((status) => status !== 0) ? 1 : 0,
);
