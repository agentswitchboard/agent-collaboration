import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync, type SpawnSyncReturns } from "node:child_process";

export const workflow = readFileSync(
  new URL("../../.github/workflows/ci.yml", import.meta.url),
  "utf8",
);
export function job(name: string): string {
  const body = workflow.split("\n  " + name + ":\n")[1]?.split(/\n  [\w-]+:\n/u)[0];
  assert.ok(body, name);
  return body;
}

export function step(body: string, marker: string): string {
  const matches = body.split("\n      - ").filter((part) => part.startsWith(marker));
  assert.equal(matches.length, 1, marker);
  const [selected] = matches;
  assert.ok(selected);
  return `${selected.trimEnd()}\n`;
}

const empty = {
  PLAN_RESULT: "success",
  GITHUB_EVENT_NAME: "pull_request",
  BASE_SHA: "",
  MODE: "docs",
  RUN_TS: "false",
  RUN_RUST: "false",
  RUN_VARIANTS: "false",
  RUN_WIRE: "false",
  TEST_BUILDER_RUNNER: "",
  RUN_TESTS: "false",
  RUN_WORKER: "false",
  RUN_QUOTA: "false",
  RUN_E2E: "false",
  HAS_RUNNABLE_TESTS: "",
  CLIPPY_RESULT: "skipped",
  SQLX_RESULT: "skipped",
  E2E_RESULT: "skipped",
  CYCLES_RESULT: "skipped",
  BINS_RESULT: "skipped",
  DEPLOY_RESULT: "skipped",
  TEST_BUILDER_RESULT: "skipped",
  WIRE_CONTRACTS_RESULT: "skipped",
  TEST_SHARDS_RESULT: "skipped",
  WASM_BUILDER_RESULT: "skipped",
  WORKER_SHARDS_RESULT: "skipped",
  WORKER_TS_RESULT: "skipped",
  VERSION_ONLY_RESULT: "skipped",
};
const ts = { ...empty, MODE: "ts_only", RUN_TS: "true", CLIPPY_RESULT: "success" };
const versionOnly = { ...empty, MODE: "version_only", VERSION_ONLY_RESULT: "success" };
const scoped = {
  ...ts,
  MODE: "scoped",
  RUN_RUST: "true",
  RUN_TESTS: "true",
  HAS_RUNNABLE_TESTS: "true",
  SQLX_RESULT: "success",
  TEST_BUILDER_RESULT: "success",
  TEST_SHARDS_RESULT: "success",
};
const variants = {
  ...scoped,
  RUN_VARIANTS: "true",
  CYCLES_RESULT: "success",
  BINS_RESULT: "success",
};
const warm = {
  ...scoped,
  MODE: "cache_warm",
  GITHUB_EVENT_NAME: "push",
  HAS_RUNNABLE_TESTS: "",
  TEST_SHARDS_RESULT: "skipped",
  RUN_WORKER: "true",
  DEPLOY_RESULT: "success",
  WASM_BUILDER_RESULT: "success",
};
const full = {
  ...variants,
  MODE: "full",
  RUN_WIRE: "true",
  RUN_WORKER: "true",
  RUN_QUOTA: "true",
  RUN_E2E: "true",
  E2E_RESULT: "success",
  DEPLOY_RESULT: "success",
  WIRE_CONTRACTS_RESULT: "success",
  WASM_BUILDER_RESULT: "success",
  WORKER_SHARDS_RESULT: "success",
  WORKER_TS_RESULT: "success",
};

export const gatePlans = { empty, ts, versionOnly, scoped, variants, warm, full };

export function gate(env: typeof empty, expected: 0 | 1): void {
  const script = job("ci-gate").split("        run: |\n")[1];
  assert.ok(script);
  const result = spawnSync("bash", ["-c", script], { env, encoding: "utf8" });
  assert.equal(result.status, expected, JSON.stringify(env) + " " + result.stderr);
  if (expected === 0) assert.match(result.stdout, /CI Gate passed/u);
}

interface SchemaPlan {
  readonly mode: "full" | "scoped";
  readonly packages?: string;
  readonly quarantine?: string;
  readonly listing?: string;
}

// Record nextest arguments on stderr so the list command can capture stdout.
// Clear PATH before evaluating the step so the fixture cannot invoke real tools.
export function runSchemaControls(body: string, plan: SchemaPlan): SpawnSyncReturns<string> {
  const script = `PATH=""
    node() { checked_command="$*"; }
    mbx() {
      [[ "$checked_command" == "verification/tooling/assert-tls-provider-graph.ts native-no-ring -- cargo $*" ]] || exit 2
      echo "$*" >&2
      if [[ $2 == list ]]; then echo "$LISTING"; fi
    }
    ${body}`;
  return spawnSync("bash", ["-ec", script], {
    env: {
      CI_MODE: plan.mode,
      TEST_PACKAGES_ARGS: plan.packages ?? "",
      QUARANTINE_EXCLUDE_FILTER: plan.quarantine ?? "",
      LISTING: plan.listing ?? "schema_controls::case",
    },
    encoding: "utf8",
  });
}
