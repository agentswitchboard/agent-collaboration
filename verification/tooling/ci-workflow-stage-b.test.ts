import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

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
test("cache warming requires the five common writers, exact flags and no consumers", () => {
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

test("cache warming requires the exact wire flag and job result for the selected builder", () => {
  for (const runner of [
    "ubuntu-latest",
    "ubicloud-standard-8-arm",
    "ubicloud-standard-32",
    " ubicloud-standard-16 ",
    "other",
    "",
  ]) {
    const github = { ...warm, TEST_BUILDER_RUNNER: runner };
    gate(github, 0);
    gate({ ...github, WIRE_CONTRACTS_RESULT: "success" }, 1);
    gate({ ...github, RUN_WIRE: "true", WIRE_CONTRACTS_RESULT: "success" }, 1);
  }
  for (const runner of [
    "ubicloud-standard-2",
    "ubicloud-standard-4",
    "ubicloud-standard-8",
    "Ubicloud-STANDARD-16",
  ]) {
    const ubicloud = { ...warm, TEST_BUILDER_RUNNER: runner };
    gate(ubicloud, 1);
    gate({ ...ubicloud, RUN_WIRE: "true", WIRE_CONTRACTS_RESULT: "success" }, 0);
    for (const result of ["skipped", "failure", "cancelled"])
      gate({ ...ubicloud, RUN_WIRE: "true", WIRE_CONTRACTS_RESULT: result }, 1);
  }
});

function step(body: string, marker: string) {
  const matches = body.split("\n      - ").filter((part) => part.startsWith(marker));
  assert.equal(matches.length, 1, marker);
  const [selected] = matches;
  assert.ok(selected);
  return selected;
}

test("plan and gate read the same runner and cache warming selects every wire package", () => {
  const runner = "TEST_BUILDER_RUNNER: ${{ vars.TEST_BUILDER_RUNNER || '' }}";
  assert.ok(step(job("plan"), "name: Compute Cargo graph CI plan").includes(runner));
  assert.ok(job("ci-gate").includes(runner));
  const selector = job("wire-contracts-doctests").match(/has_package\(\) \{[^}]+\}/u)?.[0];
  assert.ok(selector);
  for (const mode of ["full", "cache_warm", "scoped"]) {
    const status: number | null = spawnSync(
      "bash",
      ["-c", selector + "\nhas_package fleet-contracts"],
      {
        env: { CI_MODE: mode, TEST_PACKAGES_ARGS: "" },
      },
    ).status;
    assert.equal(status, mode === "scoped" ? 1 : 0);
  }
});

test("SQLx owns the main SQLite shell and shards restore or build without saving", () => {
  const main = "github.event_name == 'push' && github.ref == 'refs/heads/main'";
  const miss = "steps.sqlite_scan.outputs.cache-hit != 'true'";
  const path = "path: ${{ runner.temp }}/session-sqlite-scan/sqlite3";
  const sqlx = job("checks-sqlx");
  const shards = job("test-shards");
  for (const body of [sqlx, shards]) {
    const restore = step(body, "name: Restore the pinned SQLite scan-status shell");
    assert.ok(restore.includes("uses: actions/cache/restore@v4"));
    assert.ok(restore.includes("id: sqlite_scan"));
    assert.ok(restore.includes(path));
    assert.ok(
      restore.includes("key: ${{ runner.os }}-${{ runner.arch }}-sqlite-scan-3510300-acb1e6f5"),
    );
    const build = step(body, "name: Build the pinned SQLite scan-status shell");
    assert.ok(
      build.includes(
        'run: bash scripts/tooling/build-sqlite-scan-shell.sh "$RUNNER_TEMP/session-sqlite-scan"',
      ),
    );
    if (body === sqlx) assert.ok(restore.includes("if: " + main + "\n"));
    else assert.doesNotMatch(restore, /if:/u);
    assert.ok(build.includes("if: " + (body === sqlx ? main + " && " : "") + miss + "\n"));
  }
  const save = step(sqlx, "name: Save the pinned SQLite scan-status shell");
  assert.ok(save.includes("if: " + main + " && " + miss + "\n"));
  assert.ok(save.includes("uses: actions/cache/save@v4"));
  assert.ok(save.includes(path));
  assert.ok(save.includes("key: ${{ steps.sqlite_scan.outputs.cache-primary-key }}"));
  assert.ok(shards.includes("SESSION_SQLITE_SCAN_CLI=$RUNNER_TEMP/session-sqlite-scan/sqlite3"));
  assert.doesNotMatch(shards, /actions\/cache\/save|Save the pinned SQLite/u);
});

test("mbx leaves writable target outputs for tools that invoke Cargo directly", () => {
  const workflowEnv = workflow.match(/^env:\n(?:  .*\n)+/mu)?.[0];
  assert.ok(workflowEnv);
  assert.match(workflowEnv, /^  MBX_RESTORE_HARDLINK: "0"$/mu);
  assert.match(workflowEnv, /^  MBX_STORE_HARDLINK: "0"$/mu);
});

test("TUI checks and shard selection use the same runner as their preceding builds", () => {
  for (const helper of [
    step(job("checks-clippy-ts"), "name: Challenge TUI terminal input ownership"),
    step(job("test-builder"), "name: Select non-empty test shards"),
  ]) {
    assert.match(helper, /^        env:\n(?:          .*\n)*          CI_CARGO_RUNNER: mbx$/mu);
  }
});

test("TUI preflight validates the Cargo runner even in check mode", () => {
  const cli = fileURLToPath(new URL("./check-tui-input-ownership.ts", import.meta.url));
  for (const runner of ["mbx", "cargo", "invalid"]) {
    const result = spawnSync(process.execPath, [cli, "--check"], {
      env: { ...process.env, CI_CARGO_RUNNER: runner },
      encoding: "utf8",
    });
    assert.ifError(result.error);
    if (runner === "invalid") {
      assert.equal(result.status, 1);
      assert.match(result.stderr, /CI_CARGO_RUNNER/u);
    } else {
      assert.equal(result.status, 0, result.stderr);
      assert.match(result.stdout, /no Cargo command or mutation ran/u);
    }
  }
});

test("nine pinned mbx steps isolate writers and wrap compilation only", () => {
  const action = "uses: jdx/mr-boxington-action@fa2438baea736deb5fc7c78eb80d1d1625f34bed # v1.10.2";
  assert.equal(workflow.split(action).length - 1, 9);
  assert.doesNotMatch(
    workflow,
    /Swatinem\/rust-cache|CI_RUST_CACHE_|assert-tls-provider-graph\.ts .* -- mbx /u,
  );
  const allowlist = `contains(fromJSON('["ubicloud-standard-2","ubicloud-standard-4","ubicloud-standard-8","ubicloud-standard-16"]'), vars.TEST_BUILDER_RUNNER)`;
  for (const [name, family, access, commands] of [
    ["checks-clippy-ts", "static", "writer", { clippy: 4 }],
    ["checks-sqlx", "static", "read", {}],
    ["checks-local-e2e", "static", "read", { build: 3, "nextest run": 3 }],
    ["variants-cycles", "static", "read", { check: 1, "nextest run": 3 }],
    ["variants-bins-guard", "static", "read", { build: 3, "nextest run": 2 }],
    ["test-builder", "test", "writer", { "nextest archive": 1 }],
    [
      "wire-contracts-doctests",
      "wire-contracts",
      "conditional",
      { check: 2, "nextest run": 11, test: 5 },
    ],
    ["deploy-wasm", "wasm-release", "writer", { clippy: 2, check: 1 }],
    ["wasm-test-builder", "wasm", "writer", { "nextest archive": 1 }],
  ] as const) {
    const body = job(name);
    const cache = body.split("\n      - ").find((part) => part.includes(action));
    assert.ok(cache, name);
    for (const input of [
      "backend: github",
      'version: "2.6.1"',
      "toolchain: ${{ env.RUST_TOOLCHAIN }}",
      'incremental: "false"',
      'compiler-warm: "false"',
    ])
      assert.ok(cache.includes(input), name + " " + input);
    if (family === "static") assert.ok(body.includes('\n      CARGO_BUILD_JOBS: "4"\n'), name);
    if (access === "conditional") {
      const expression = cache.replaceAll(/\s+/gu, " ");
      assert.ok(
        expression.includes(
          "env: ACTIONS_CACHE_MODE: >- ${{ " + allowlist + " && 'write' || 'read' }}",
        ),
      );
      assert.ok(
        expression.includes(
          "cache-generation: >- ${{ " + allowlist + " && 'v1-wire-contracts' || 'v1-test' }}",
        ),
      );
    } else {
      assert.ok(cache.includes("cache-generation: v1-" + family + "\n"), name);
      if (access === "read")
        assert.ok(cache.includes("env:\n          ACTIONS_CACHE_MODE: read"), name);
      else assert.doesNotMatch(body, /ACTIONS_CACHE_MODE/u);
    }
    assert.doesNotMatch(body, /^ +(?:run: )?cargo (?:build|clippy|check|nextest|test) /mu);
    const counts: Record<string, number> = {};
    for (const [, command] of body.matchAll(/^ +mbx (nextest \w+|\w+) /gmu)) {
      assert.ok(command);
      counts[command] = (counts[command] ?? 0) + 1;
    }
    assert.deepEqual(counts, commands, name);
  }
  assert.ok(job("checks-sqlx").includes("prepare-sqlx.ts --check"));
  for (const name of ["test-shards", "worker-shards"]) {
    assert.match(job(name), /cargo nextest run/u);
    assert.doesNotMatch(job(name), /mr-boxington-action|mbx nextest/u);
  }
});
