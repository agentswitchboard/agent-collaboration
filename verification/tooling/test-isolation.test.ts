import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse } from "smol-toml";

const root = fileURLToPath(new URL("../../", import.meta.url));
const worker = "package(=collaboration-central-cloudflare) & binary(=integration)";
function boundedWorkerTests(source: string): boolean {
  const config = parse(source) as {
    profile?: {
      default?: {
        overrides?: {
          filter?: string;
          "slow-timeout"?: { period?: string; "terminate-after"?: number };
        }[];
      };
    };
  };
  const limit = config.profile?.default?.overrides?.find((rule) => rule.filter === worker)?.[
    "slow-timeout"
  ];
  return limit?.period === "60s" && limit["terminate-after"] === 5;
}
test("Worker integration has a finite default timeout", () => {
  assert.ok(boundedWorkerTests(readFileSync(root + ".config/nextest.toml", "utf8")));
});
test("a CI timeout cannot mask a missing default timeout", () => {
  const entry = 'filter = "' + worker + '"';
  const limit = 'slow-timeout = { period = "60s", terminate-after = 5 }';
  const missing = [
    "[[profile.default.overrides]]",
    entry,
    "[[profile.ci.overrides]]",
    entry,
    limit,
  ].join("\n");
  assert.equal(boundedWorkerTests(missing), false);
  assert.ok(boundedWorkerTests(missing.replace(entry, entry + "\n" + limit)));
});

function sharedPaths(source: string): string[] {
  const issues: string[] = [];
  const text = source.replaceAll(/\s+/gu, "");
  if (/temp_dir\(\)\.join\((?:format!\()?"[^"]*\.sqlite/u.test(text)) issues.push("bare database");
  if (text.includes("/tmp/router-acp-tests/")) issues.push("shared scratch");
  if (/"tmp\/[^"]*\.sock"/u.test(text)) issues.push("relative socket");
  for (const match of text.matchAll(/let(\w+)=(?:std::)?env::temp_dir\(\)\.join\(([^;]+);/gu)) {
    const name = match[1];
    if (!name) continue;
    const tail = text.slice(match.index + match[0].length).split("fn")[0] ?? "";
    const removal = new RegExp("remove_dir_all\\(&?" + name + "\\)", "u").exec(tail);
    if (
      removal &&
      !new RegExp("(?:create_dir(?:_all)?|create)\\(&?" + name + "\\)", "u").test(
        tail.slice(0, removal.index),
      )
    )
      issues.push("pre-create removal");
  }
  return issues;
}
test("each shared-path regression trips its own rule", () => {
  assert.deepEqual(
    sharedPaths('let db = std::env::temp_dir().join(format!("x-{}.sqlite", pid));'),
    ["bare database"],
  );
  assert.deepEqual(sharedPaths('"/tmp/router-acp-tests/scratch/session-x"'), ["shared scratch"]);
  assert.deepEqual(sharedPaths('format!("tmp/d{:04x}.sock", pid)'), ["relative socket"]);
  const rootStatement = 'let path = env::temp_dir().join(format!("test-{}",pid));';
  const remove = "fs::remove_dir_all(&path);";
  const create = "fs::create_dir(&path);";
  assert.deepEqual(sharedPaths(rootStatement + remove + create), ["pre-create removal"]);
  assert.deepEqual(sharedPaths(rootStatement + create + remove), []);
});
test("Rust test fixtures isolate databases, socket names and cleanup", () => {
  const files = execFileSync("git", ["ls-files", "-z", "--", "crates/**/*.rs"], {
    cwd: root,
    encoding: "utf8",
  }).split("\0");
  const violations: string[] = [];
  for (const file of files) {
    if (!file) continue;
    const source = readFileSync(root + file, "utf8");
    if (!/test|fixture|support/u.test(file) && !source.includes("#[cfg(test)]")) continue;
    for (const issue of sharedPaths(source)) violations.push(file + " " + issue);
  }
  assert.deepEqual(violations, []);
});
