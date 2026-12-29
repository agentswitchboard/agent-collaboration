import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
function job(name: string) {
  const body = workflow.split("\n  " + name + ":\n")[1]?.split(/\n  [\w-]+:\n/u)[0];
  assert.ok(body, name);
  return body;
}

test("merge groups cancel obsolete runs on the same queue ref and both planner phases read the opt-in", () => {
  assert.ok(workflow.includes("  merge_group:\n    types: [checks_requested]"));
  assert.ok(
    workflow.includes(
      "group: ci-${{ github.workflow }}-${{ github.event.pull_request.number || (github.event_name == 'merge_group' && format('mq-{0}', github.ref)) || github.ref }}",
    ),
  );
  assert.ok(
    workflow.includes(
      "cancel-in-progress: ${{ github.event_name == 'pull_request' || github.event_name == 'merge_group' }}",
    ),
  );
  const plan = job("plan");
  assert.equal(
    plan.split("CI_MERGE_QUEUE_ACTIVE: ${{ vars.CI_MERGE_QUEUE_ACTIVE || 'false' }}").length,
    3,
  );
  for (const output of ["run_variants", "quarantine_exclude_filter", "quarantine_include_filter"])
    assert.ok(plan.includes(output + ": ${{ steps.plan.outputs." + output + " }}"));
  const sqlx = job("checks-sqlx");
  assert.ok(sqlx.includes("fetch-depth: ${{ github.event_name == 'pull_request' && '0' || '2' }}"));
  assert.match(
    sqlx,
    /Check new SQLx migration filenames[\s\S]*check-sqlx-migration-names\.ts\n +- name: Check SQLx query/u,
  );
  for (const name of ["variants-bins-guard", "variants-cycles"])
    assert.ok(job(name).includes("if: needs.plan.outputs.run_variants == 'true'"));
  for (const name of ["worker-shards", "worker-ts", "test-shards"])
    assert.match(job(name), /\n    if: .*mode != 'cache_warm'/u);
  for (const name of ["test-builder", "deploy-wasm", "wasm-test-builder"])
    assert.match(job(name), /name: Upload .*\n +if: needs.plan.outputs.mode != 'cache_warm'/u);
  for (const name of ["test-builder", "test-shards"])
    assert.ok(job(name).includes("($WORKSPACE_TEST_FILTER) & ($QUARANTINE_EXCLUDE_FILTER)"));
  assert.ok(
    job("test-shards").includes(
      "matrix.shard == 1 && needs.plan.outputs.quarantine_include_filter != ''",
    ),
  );
});

const empty = {
  PLAN_RESULT: "success",
  GITHUB_EVENT_NAME: "pull_request",
  MODE: "docs",
  RUN_TS: "false",
  RUN_RUST: "false",
  RUN_VARIANTS: "false",
  RUN_WIRE: "false",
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
};
const ts = { ...empty, MODE: "ts_only", RUN_TS: "true", CLIPPY_RESULT: "success" };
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

function gate(env: typeof empty, expected: 0 | 1) {
  const script = job("ci-gate").split("        run: |\n")[1];
  assert.ok(script);
  const result = spawnSync("bash", ["-c", script], { env, encoding: "utf8" });
  assert.equal(result.status, expected, JSON.stringify(env) + " " + result.stderr);
  if (expected === 0) assert.match(result.stdout, /CI Gate passed/u);
}
test("real gate accepts all selected job sets and requires full validation on merge groups", () => {
  for (const env of [
    empty,
    ts,
    scoped,
    variants,
    warm,
    full,
    { ...full, GITHUB_EVENT_NAME: "merge_group" },
  ])
    gate(env, 0);
  for (const env of [empty, ts, scoped, variants, warm])
    gate({ ...env, GITHUB_EVENT_NAME: "merge_group" }, 1);
  gate({ ...warm, GITHUB_EVENT_NAME: "pull_request" }, 1);
  for (const env of [empty, ts]) gate({ ...env, RUN_VARIANTS: "true" }, 1);
  gate({ ...full, RUN_VARIANTS: "false" }, 1);
  gate({ ...variants, BINS_RESULT: "skipped" }, 1);
  gate({ ...variants, CYCLES_RESULT: "skipped" }, 1);
  gate({ ...scoped, RUN_VARIANTS: "" }, 1);
});
test("cache warming requires all five writers, exact flags and no consumers", () => {
  for (const key of ["RUN_TS", "RUN_RUST", "RUN_WORKER", "RUN_TESTS"])
    gate({ ...warm, [key]: "false" }, 1);
  for (const key of ["RUN_E2E", "RUN_VARIANTS", "RUN_WIRE", "RUN_QUOTA"])
    gate({ ...warm, [key]: "true" }, 1);
  for (const key of [
    "CLIPPY_RESULT",
    "SQLX_RESULT",
    "DEPLOY_RESULT",
    "TEST_BUILDER_RESULT",
    "WASM_BUILDER_RESULT",
  ])
    gate({ ...warm, [key]: "skipped" }, 1);
  for (const key of ["TEST_SHARDS_RESULT", "WORKER_SHARDS_RESULT", "WORKER_TS_RESULT"])
    gate({ ...warm, [key]: "success" }, 1);
});
