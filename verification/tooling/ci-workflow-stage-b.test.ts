import assert from "node:assert/strict";
import { spawnSync, type SpawnSyncReturns } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import verificationPackage from "../package.json" with { type: "json" };
import {
  gate,
  gatePlans,
  job,
  runSchemaControls,
  step,
  workflow,
} from "./ci-workflow-stage-b.fixtures.ts";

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

const { empty, ts, scoped, variants, warm, full } = gatePlans;
test("real gate accepts all selected job sets and restricts merge groups to full, ts_only, or docs", () => {
  for (const env of [empty, ts, scoped, variants, warm, full]) gate(env, 0);
  gate({ ...full, GITHUB_EVENT_NAME: "merge_group" }, 0);
  for (const env of [empty, ts, scoped, variants, warm])
    gate({ ...env, GITHUB_EVENT_NAME: "merge_group" }, 1);
  gate({ ...warm, GITHUB_EVENT_NAME: "pull_request" }, 1);
  for (const env of [empty, ts]) gate({ ...env, RUN_VARIANTS: "true" }, 1);
  gate({ ...full, RUN_VARIANTS: "false" }, 1);
  gate({ ...variants, BINS_RESULT: "skipped" }, 1);
  gate({ ...variants, CYCLES_RESULT: "skipped" }, 1);
  gate({ ...scoped, RUN_VARIANTS: "" }, 1);
  const noTests = { ...ts, MODE: "scoped", RUN_RUST: "true", SQLX_RESULT: "success" };
  gate(noTests, 0);
  for (const env of [noTests, scoped, variants, warm, full])
    gate({ ...env, SQLX_RESULT: "failure" }, 1);
});
test("cache warming requires the five common jobs, exact flags and no consumers", () => {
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

const clippyJob = job("checks-clippy-ts");
const guidanceCheck = "Check agent skills and CLI guidance drift";
const bridgeCheck = "Check embedded Claude SDK bridge";
const reviewCheck = "Check review checks package";
const tuiCheck = "Check Quota and Sessions verification TypeScript";
const harnessCheck = "Check and test TypeScript verification harness";
const earlyScripts = [
  tuiCheck,
  "Test cargo debug signing runner",
  bridgeCheck,
  reviewCheck,
  "Test release cache pruning",
  "Test main cache pruning",
  guidanceCheck,
];
const rustOnly = "if: needs.plan.outputs.run_rust == 'true'";

function clippyStep(name: string): string {
  return step(clippyJob, `name: ${name}\n`);
}

test("Clippy starts all eight script checks in the background before linting", (): void => {
  const lint = clippyJob.indexOf(clippyStep("Lint Rust workspace"));
  for (const name of [...earlyScripts, harnessCheck]) {
    const script = clippyStep(name);
    assert.match(script, /^        background: true$/mu, name);
    assert.ok(clippyJob.indexOf(script) < lint, name);
  }
});

test("Clippy installs shared verification dependencies before starting consumers", (): void => {
  const install = clippyStep("Install TypeScript verification dependencies");
  const position = clippyJob.indexOf(install);
  assert.doesNotMatch(install, /^        (?:background|if):/mu);
  assert.match(install, /^          pnpm --dir verification install --frozen-lockfile$/mu);
  assert.match(install, /^          sudo install -d -m 1777 \/private\/tmp$/mu);
  assert.ok(clippyJob.indexOf(clippyStep("Restore pnpm store")) < position);
  assert.ok(position < clippyJob.indexOf(clippyStep("Wait for runner disk cleanup")));
  assert.ok(position < clippyJob.indexOf("uses: actions/setup-node@v5"));
  for (const name of [...earlyScripts, harnessCheck])
    assert.ok(position < clippyJob.indexOf(clippyStep(name)), name);
  assert.doesNotMatch(clippyStep(harnessCheck), /pnpm --dir verification install|sudo install/u);
});

test("Clippy never ignores background step failures", (): void => {
  for (const body of clippyJob.split(/^      - /mu).slice(1)) {
    if (/^(?: {8})?background: +true/mu.test(body))
      assert.doesNotMatch(body, /^(?: {8})?continue-on-error: +true/mu);
  }
});

test("Clippy keeps shared scripts enabled on TypeScript-only plans", (): void => {
  for (const name of [...earlyScripts, harnessCheck]) {
    if (name === tuiCheck || name === bridgeCheck || name === guidanceCheck) continue;
    assert.doesNotMatch(clippyStep(name), /^        if:/mu, name);
  }
  const tsOrRust =
    "if: needs.plan.outputs.run_ts == 'true' || needs.plan.outputs.run_rust == 'true'";
  assert.ok(clippyStep(guidanceCheck).includes(`\n        ${tsOrRust}\n`));
});

test("CI wait and wait-all steps are unconditional in every job", (): void => {
  const steps = workflow.split(/^      - /mu).slice(1);
  const waits = steps.filter((body) => /^(?: {8})?wait(?:-all)?:/mu.test(body));
  assert.ok(waits.length > 0);
  for (const body of waits) assert.doesNotMatch(body, /^(?: {8})?if:/mu);
});

test("Clippy waits for disk cleanup after pnpm restore and before launching scripts", (): void => {
  const cleanup = clippyStep("Wait for runner disk cleanup");
  assert.doesNotMatch(cleanup, /^        if:/mu);
  assert.match(cleanup, /^        wait-all:$/mu);
  assert.ok(clippyJob.indexOf(clippyStep("Restore pnpm store")) < clippyJob.indexOf(cleanup));
  for (const name of earlyScripts)
    assert.ok(clippyJob.indexOf(cleanup) < clippyJob.indexOf(clippyStep(name)), name);
  assert.equal(clippyJob.match(/^ +(?:- )?wait-all:/gmu)?.length, 2);
});

test("Clippy launches the longest early scripts first", (): void => {
  const start = clippyJob.indexOf("uses: actions/setup-node@v5");
  const end = clippyJob.indexOf("uses: dtolnay/rust-toolchain@stable");
  const scripts = clippyJob.slice(start, end).matchAll(/^      - name: (.+)$/gmu);
  assert.deepEqual(
    Array.from(scripts, (match) => match[1]),
    earlyScripts,
  );
});

test("Clippy launches the longest Rust static checks first", (): void => {
  const start = clippyJob.indexOf(clippyStep("Verify and install pinned Rust tools"));
  const end = clippyJob.indexOf("      - name: Lint Rust workspace");
  const checks = clippyJob.slice(start, end).split("\n      - ").slice(1);
  for (const check of checks) assert.match(check, /^        background: true$/mu);
  assert.deepEqual(
    checks.map((check) => check.match(/^        id: (\w+)$/mu)?.[1]),
    [
      "format",
      "dependency_audit",
      "dependency_policy",
      "rust_file_size",
      "shipping_support_early_warning",
    ],
  );
});

test("Clippy preserves verification Node before switching to TUI Node", (): void => {
  const setup = step(clippyJob, "uses: actions/setup-node@v4");
  const store = clippyStep("Locate pnpm store");
  const tuiNode = step(clippyJob, `${rustOnly}\n        uses: actions/setup-node@v5`);
  assert.match(setup, /^          node-version-file: verification\/package\.json$/mu);
  assert.ok(clippyJob.indexOf(setup) < clippyJob.indexOf(store));
  assert.ok(store.includes('node_26_11_bin="$(dirname "$(command -v node)")"'));
  assert.ok(store.includes('echo "NODE_26_11_BIN=$node_26_11_bin" >> "$GITHUB_ENV"'));
  assert.ok(clippyJob.indexOf(store) < clippyJob.indexOf(tuiNode));
  assert.match(tuiNode, /^          node-version: '26\.13\.0'$/mu);
  assert.ok(clippyJob.indexOf(tuiNode) < clippyJob.indexOf(clippyStep(tuiCheck)));
  const pinnedPath = 'run: |\n          export PATH="$NODE_26_11_BIN:$PATH"\n';
  for (const name of [guidanceCheck, bridgeCheck, reviewCheck, harnessCheck])
    assert.ok(clippyStep(name).includes(pinnedPath), name);
  assert.doesNotMatch(clippyStep(tuiCheck), /NODE_26_11_BIN|\bnice\b/u);
});

test("Clippy starts TUI before Rust setup and the unconditional harness before mbx", (): void => {
  const rust = step(clippyJob, `${rustOnly}\n        uses: dtolnay/rust-toolchain@stable`);
  const mbx = step(clippyJob, `${rustOnly}\n        uses: jdx/mr-boxington-action@`);
  assert.match(clippyStep(tuiCheck), /^        id: tui_verification$/mu);
  for (const name of earlyScripts)
    assert.ok(clippyJob.indexOf(clippyStep(name)) < clippyJob.indexOf(rust), name);
  const harness = clippyStep(harnessCheck);
  const fetch = clippyStep("Fetch locked dependencies for release metadata");
  assert.ok(clippyJob.indexOf(rust) < clippyJob.indexOf(fetch));
  assert.ok(clippyJob.indexOf(fetch) < clippyJob.indexOf(harness));
  assert.match(fetch, /^        run: cargo fetch --locked$/mu);
  assert.doesNotMatch(fetch, /background: true/u);
  assert.match(harness, /^          CARGO_NET_OFFLINE: "true"$/mu);
  assert.ok(clippyJob.indexOf(harness) < clippyJob.indexOf(mbx));
  assert.match(harness, /^        id: verification_tests$/mu);
  assert.doesNotMatch(harness, /^        if:/mu);
  assert.ok(harness.includes("env:\n          RUN_RUST: ${{ needs.plan.outputs.run_rust }}\n"));
});

test("Clippy limits harness workers and lowers CPU and I/O priority only on Rust plans", (): void => {
  const testPrefix =
    'node --test ${NODE_TEST_CONCURRENCY:+--test-concurrency=$NODE_TEST_CONCURRENCY} "*.test.ts"';
  assert.ok(verificationPackage.scripts.test.startsWith(testPrefix));
  const harness = clippyStep(harnessCheck);
  assert.doesNotMatch(harness, /\bchrt\b/u);
  const run = harness.split("\n        run: |\n")[1];
  assert.ok(run);
  // Read the cap in a child shell so a missing export fails the test.
  const script = `
    PATH=""
    node() { :; }
    record_command() { /bin/sh -c 'echo "\${NODE_TEST_CONCURRENCY-unset} $*"' _ "$@"; }
    ionice() { if [[ $3 == true ]]; then [[ $IO == yes ]]; else echo "ionice $*"; fi; }
    nice() { record_command nice "$@"; }
    pnpm() { record_command pnpm "$@"; }
    ${run}
  `;
  const commands = ["run check", "run lint", "run format:check", "test"];
  for (const [RUN_RUST, IO, prefix, limit] of [
    ["true", "yes", "nice -n 10 ionice -c 3 ", "2"],
    ["true", "no", "nice -n 10 ", "2"],
    ["false", "yes", "", "unset"],
  ] as const) {
    const result = spawnSync("bash", ["-ec", script], { env: { RUN_RUST, IO }, encoding: "utf8" });
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    const expected = commands.map((args) => `${limit} ${prefix}pnpm --dir verification ${args}`);
    assert.deepEqual(result.stdout.trimEnd().split("\n").slice(1), expected);
  }
});

test("Clippy always joins background checks after linting and before cache writes", (): void => {
  const wait = clippyStep("Wait for background static checks");
  assert.match(wait, /^        wait-all:$/mu);
  assert.doesNotMatch(wait, /^        if:/mu);
  const lastLint = clippyJob.lastIndexOf("mbx clippy ");
  assert.ok(lastLint >= 0 && lastLint < clippyJob.indexOf(wait));
  const afterWait = clippyJob.slice(clippyJob.indexOf(wait));
  assert.ok(afterWait.includes(clippyStep("Measure pinned tool cache footprint")));
  assert.ok(afterWait.includes(clippyStep("Save pinned Rust tools")));
  assert.ok(afterWait.includes(clippyStep("Save pnpm store")));
});

test("worker-shards hash partitions the workerd storage cases three ways", (): void => {
  const shards = job("worker-shards");
  const storage = step(shards, "name: Run storage boundary cases in workerd");
  assert.ok(storage.includes('--partition "hash:${{ matrix.partition }}/3"'));
  assert.doesNotMatch(shards, /count:/u);
});

const guardWorkflow = readFileSync(
  new URL("../../.github/workflows/runner-cap-guard.yml", import.meta.url),
  "utf8",
);

test("the runner guard defaults to a 360-second soft deadline", (): void => {
  const check = step(guardWorkflow, "name: Check Ubicloud spend and queued jobs");
  assert.ok(
    check.includes(
      "UBICLOUD_SOFT_DEADLINE_SECONDS: ${{ vars.UBICLOUD_SOFT_DEADLINE_SECONDS || '360' }}",
    ),
  );
});

function ledgerLookup(context: TestContext) {
  const lookup = step(guardWorkflow, "name: Find previous guard ledger");
  const script = lookup.split("\n        run: |\n")[1];
  assert.ok(script);
  const bash = script.replace(/^ {10}/gmu, "");
  const root = mkdtempSync(join(tmpdir(), "guard-lookup-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const output = join(root, "output");
  const pages = join(root, "pages");
  const attempts = join(root, "attempts");
  writeFileSync(
    join(root, "gh"),
    `#!/bin/bash
set -eu
[[ "$1" == api ]]
if [[ -n "$FAIL_ROUTE" && "$2" == *"/$FAIL_ROUTE?"* ]]; then
  echo "$2" >> "$ATTEMPTS"
  if (( $(wc -l < "$ATTEMPTS") <= FAIL_COUNT )); then
    echo 'partial output'
    exit 23
  fi
fi
case "$2" in
  repos/example/repo/actions/workflows/runner-cap-guard.yml/runs\\?status=completed*)
    page="\${2##*&page=}"
    echo "$page" >> "$PAGES"
    jq --argjson page "$page" '.workflow_runs |= .[($page - 1) * 20 : $page * 20]' <<< "$RUNS" ;;
  repos/example/repo/actions/runs/*/artifacts\\?name=ubicloud-guard-ledger\\&per_page=100)
    case "$2" in
      */runs/12/*|*/runs/1??/*) [[ "$NEWEST" != error ]] || exit 23; echo "$NEWEST" ;;
      */runs/11/*|*/runs/10/*) echo '{"artifacts":[{"name":"ubicloud-guard-ledger","expired":false}]}' ;;
      *) exit 24 ;;
    esac ;;
  *) exit 25 ;;
esac
`,
    { mode: 0o755 },
  );
  const eligible = {
    id: 12,
    conclusion: "failure",
    event: "schedule",
    head_branch: "main",
    head_repository: { full_name: "example/repo" },
  };
  const runs = [
    { ...eligible, id: 16, head_repository: { full_name: "fork/repo" } },
    { ...eligible, id: 15, head_branch: "other" },
    { ...eligible, id: 14, event: "pull_request" },
    { ...eligible, id: 13, conclusion: "cancelled" },
    eligible,
    { ...eligible, id: 11, conclusion: "success", event: "workflow_dispatch" },
    { ...eligible, id: 10 },
  ];
  function findLedger(
    workflow_runs: typeof runs,
    newest: string,
    status = 0,
    failRoute = "",
    failCount = 0,
  ): string {
    writeFileSync(output, "");
    writeFileSync(pages, "");
    writeFileSync(attempts, "");
    const result = spawnSync("bash", ["-c", bash], {
      env: {
        PATH: `${root}:${process.env.PATH}`,
        GITHUB_REPOSITORY: "example/repo",
        GITHUB_OUTPUT: output,
        GUARD_LOOKUP_RETRY_SLEEP_SECONDS: "0",
        ATTEMPTS: attempts,
        FAIL_ROUTE: failRoute,
        FAIL_COUNT: String(failCount),
        PAGES: pages,
        RUNS: JSON.stringify({ workflow_runs, total_count: workflow_runs.length }),
        NEWEST: newest,
      },
      encoding: "utf8",
    });
    assert.ifError(result.error);
    assert.equal(result.status, status, result.stderr);
    return readFileSync(output, "utf8");
  }
  return { findLedger, eligible, runs, pages, attempts };
}

for (const route of ["runs", "artifacts"]) {
  for (const failures of [1, 3]) {
    test(`guard ledger ${route} lookup ${failures === 1 ? "recovers on attempt two" : "fails after three attempts"}`, (context): void => {
      const { findLedger, eligible, attempts } = ledgerLookup(context);
      const found = '{"artifacts":[{"name":"ubicloud-guard-ledger","expired":false}]}';
      const output = findLedger([eligible], found, failures === 1 ? 0 : 23, route, failures);
      assert.equal(output, failures === 1 ? "run_id=12\n" : "");
      const calls = readFileSync(attempts, "utf8").trim().split("\n");
      assert.equal(calls.length, failures === 1 ? 2 : 3);
      assert.equal(new Set(calls).size, 1);
    });
  }
}

test("the guard finds the newest eligible unexpired ledger and surfaces API errors", (context): void => {
  const { findLedger, eligible, runs, pages } = ledgerLookup(context);
  const missing = '{"artifacts":[]}';
  const expired = '{"artifacts":[{"name":"ubicloud-guard-ledger","expired":true}]}';
  assert.equal(findLedger(runs, missing), "run_id=11\n");
  assert.equal(findLedger(runs, expired), "run_id=11\n");
  assert.equal(findLedger([eligible], expired), "run_id=\n");
  assert.equal(
    findLedger([eligible], '{"artifacts":[{"name":"other","expired":false}]}'),
    "run_id=\n",
  );
  assert.equal(findLedger([], missing), "run_id=\n");
  assert.equal(findLedger(runs, "error", 23), "");
  const firstPage = [
    { ...eligible, id: 120, conclusion: "cancelled" },
    ...Array.from({ length: 19 }, (_, index) => ({ ...eligible, id: 119 - index })),
  ];
  const available = { ...eligible, id: 11 };
  assert.equal(findLedger([...firstPage, available], missing), "run_id=11\n");
  assert.equal(findLedger([...firstPage, eligible, available], missing), "run_id=\n");
  const cancelled = Array.from({ length: 120 }, (_, index) => ({
    ...eligible,
    id: 200 - index,
    conclusion: "cancelled",
  }));
  assert.equal(findLedger(cancelled, missing), "run_id=\n");
  assert.equal(readFileSync(pages, "utf8"), "1\n2\n3\n4\n5\n");
});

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

const sqliteScanBuild =
  'bash scripts/tooling/build-sqlite-scan-shell.sh "$RUNNER_TEMP/session-sqlite-scan"';
const rustPushToMain =
  "needs.plan.outputs.run_rust == 'true' && github.event_name == 'push' && github.ref == 'refs/heads/main'";

for (const tool of [
  {
    name: "pinned SQLx tool",
    reader: "checks-sqlx",
    id: "sqlx_tools",
    path: "|\n            tmp/rust-tools/bin/sqlx\n            tmp/rust-tools/bin/cargo-sqlx",
    key: "${{ runner.os }}-${{ runner.arch }}-rust-tools-sqlx-${{ hashFiles('scripts/tooling/tool-versions.tsv', 'scripts/tooling/bootstrap-tools.sh', 'rust-toolchain.toml') }}",
    build: "scripts/tooling/bootstrap-tools.sh sqlx",
  },
  {
    name: "the pinned SQLite scan-status shell",
    reader: "test-shards",
    id: "sqlite_scan",
    path: "${{ runner.temp }}/session-sqlite-scan/sqlite3",
    key: "${{ runner.os }}-${{ runner.arch }}-sqlite-scan-3510300-acb1e6f5",
    build: sqliteScanBuild,
  },
]) {
  test(`Clippy warms the ${tool.id} cache consumed by ${tool.reader} only on main misses`, (): void => {
    const writer = job("checks-clippy-ts");
    const restore = step(job(tool.reader), `name: Restore ${tool.name}`);
    const lookup = step(writer, `name: Look up ${tool.name}`);
    const build = step(writer, `name: Build ${tool.name}`);
    const save = step(writer, `name: Save ${tool.name}`);
    const lookupId = `${tool.id}_lookup`;
    const onMiss = `${rustPushToMain} && steps.${lookupId}.outputs.cache-hit != 'true'`;

    for (const coreStep of [
      "Measure pinned tool cache footprint",
      "Save pinned Rust tools",
      "Save pnpm store",
    ]) {
      const position = writer.indexOf(step(writer, `name: ${coreStep}`));
      assert.ok(position >= 0 && position < writer.indexOf(lookup), coreStep);
    }
    assert.ok(
      writer.indexOf(lookup) < writer.indexOf(build) &&
        writer.indexOf(build) < writer.indexOf(save),
    );
    assert.ok(restore.includes(`\n        id: ${tool.id}\n`));
    assert.doesNotMatch(restore, /if:|lookup-only:/u);
    assert.ok(lookup.includes(`\n        id: ${lookupId}\n`));
    assert.ok(lookup.includes(`\n        if: ${rustPushToMain}\n`));
    const cacheInputs = `          path: ${tool.path}\n          key: ${tool.key}\n`;
    for (const source of [restore, lookup]) {
      assert.match(source, /^        uses: actions\/cache\/restore@v4$/mu);
    }
    assert.equal(restore.split("\n        with:\n")[1], cacheInputs);
    assert.equal(
      lookup.split("\n        with:\n")[1],
      `          lookup-only: true\n${cacheInputs}`,
    );
    assert.ok(build.includes(`\n        if: ${onMiss}\n`));
    assert.ok(build.includes(`\n        run: ${tool.build}\n`));
    assert.ok(save.includes(`\n        if: ${onMiss}\n`));
    assert.match(save, /^        uses: actions\/cache\/save@v4$/mu);
    const primaryKey = "${{ steps." + lookupId + ".outputs.cache-primary-key }}";
    assert.equal(
      save.split("\n        with:\n")[1],
      `          path: ${tool.path}\n          key: ${primaryKey}\n`,
    );
  });
}

const schemaStep = "name: Check SQLx schema compile-fail controls";
const schemaFilter = "test(/^schema_controls::/)";
const schemaPackages = ["fleet-signin", "fleet-workspace-service"];

test("workspace shards leave only the SQLx integration controls to checks-sqlx", (): void => {
  const exclusions = [
    "package(=agent-collaboration) & binary(=e2e)",
    "package(=workspace-architecture-check)",
    ...schemaPackages.map((pkg) => `package(=${pkg}) & binary(=integration) & ${schemaFilter}`),
  ];
  const filter = workflow.match(/^  WORKSPACE_TEST_FILTER: '(.+)'$/mu)?.[1];
  assert.equal(filter, exclusions.map((expression) => `not(${expression})`).join(" & "));
});

test("SQLx checks metadata without saving tools or preparing the shard shell", (): void => {
  const sqlx = job("checks-sqlx");
  assert.doesNotMatch(
    sqlx,
    /actions\/cache\/save|sqlite_scan|sqlite-scan|SQLite scan-status shell/u,
  );
  const metadata = step(sqlx, "name: Check SQLx query metadata against native migrations");
  assert.match(
    metadata,
    /^          scripts\/tooling\/bootstrap-tools\.sh sqlx\n          node verification\/tooling\/prepare-sqlx\.ts --check$/mu,
  );
});

test("SQLx installs test tools before cleanup and runs controls after metadata", (): void => {
  const sqlx = job("checks-sqlx");
  assert.match(sqlx, /^    timeout-minutes: 30$/mu);
  const guard =
    "        if: needs.plan.outputs.run_tests == 'true' && needs.plan.outputs.mode != 'cache_warm'\n";
  for (const name of ["Restore pinned Rust tools", "Verify and install pinned Rust tools"]) {
    const marker = `name: ${name}`;
    const tool = step(sqlx, marker);
    assert.ok(tool.includes(guard));
    assert.equal(tool.replace(guard, ""), step(job("checks-local-e2e"), marker));
    assert.ok(sqlx.indexOf(tool) < sqlx.indexOf("name: Wait for runner disk cleanup"));
  }
  const controls = step(sqlx, schemaStep);
  assert.ok(controls.includes(guard));
  assert.match(controls, /^        id: sqlite_schema_controls$/mu);
  assert.match(controls, /^        shell: bash$/mu);
  for (const key of ["CI_MODE", "TEST_PACKAGES_ARGS", "QUARANTINE_EXCLUDE_FILTER"]) {
    const output = key === "CI_MODE" ? "mode" : key.toLowerCase();
    assert.ok(controls.includes(key + ": ${{ needs.plan.outputs." + output + " }}"));
  }
  const metadata = step(sqlx, "name: Check SQLx query metadata");
  assert.ok(sqlx.includes(`${metadata}      - ${schemaStep}`));
  assert.doesNotMatch(metadata + controls, /^        (background|continue-on-error):/mu);
  const comment = metadata.split("\n      #").slice(1).join(" ");
  assert.match(comment, /after prepare-sqlx.*replaceQueryMetadata/u);
  assert.match(comment, /\.sqlx\/.*target\/\.cargo-lock/u);
  assert.match(comment, /critical path.*target\/tests\/trybuild/u);
});

test("SQLx selects exact packages and refuses missing controls before quarantine", (): void => {
  const body = step(job("checks-sqlx"), schemaStep).split("run: |\n")[1];
  assert.ok(body);
  assert.match(body, /has_package "\$pkg"/u);
  const skip = runSchemaControls(body, {
    mode: "scoped",
    packages: "-p fleet-signin-extra -p vendor-protocol",
  });
  assert.equal(skip.status, 0);
  assert.equal(skip.stderr, "");
  assert.match(skip.stdout, /skip/iu);
  const fullRun = runSchemaControls(body, { mode: "full" });
  assert.equal(fullRun.status, 0);
  const command = "nextest run --locked --profile ci --no-tests=";
  const target = (pkg: string): string => `-p ${pkg} --test integration -E`;
  const levels = "--status-level all --final-status-level all";
  assert.deepEqual(
    fullRun.stderr.trim().split("\n"),
    schemaPackages.map((pkg) => `${command}fail ${levels} ${target(pkg)} ${schemaFilter}`),
  );
  for (const pkg of schemaPackages) {
    const exclude = "not(package(=other))";
    const list = `nextest list --locked --profile ci ${target(pkg)} ${schemaFilter}`;
    const plan = { mode: "scoped", packages: `-p ${pkg}`, quarantine: exclude } as const;
    const selected = runSchemaControls(body, plan);
    assert.equal(selected.status, 0);
    assert.deepEqual(selected.stderr.trim().split("\n"), [
      list,
      `${command}pass ${levels} ${target(pkg)} (${schemaFilter}) & (${exclude})`,
    ]);
    const missing = runSchemaControls(body, { ...plan, listing: "other::case" });
    assert.equal(missing.status, 1);
    assert.ok(missing.stderr.startsWith(list));
    assert.doesNotMatch(missing.stderr, /nextest run/u);
  }
});

test("shards build the SQLite shell on misses without saving it", (): void => {
  const shards = job("test-shards");
  const build = step(shards, "name: Build the pinned SQLite scan-status shell");
  assert.match(build, /^        if: steps\.sqlite_scan\.outputs\.cache-hit != 'true'$/mu);
  assert.ok(build.includes(`\n        run: ${sqliteScanBuild}\n`));
  assert.ok(shards.includes("SESSION_SQLITE_SCAN_CLI=$RUNNER_TEMP/session-sqlite-scan/sqlite3"));
  assert.doesNotMatch(shards, /actions\/cache\/save|Save the pinned SQLite/u);
});

test("pruning waits for the plan, four writers and CI Gate", (): void => {
  assert.deepEqual(job("prune-caches").match(/^    needs:.*$/gmu), [
    "    needs: [plan, checks-clippy-ts, test-builder, wasm-test-builder, deploy-wasm, ci-gate]",
  ]);
});

function cacheTarget(context: TestContext): string {
  const target = mkdtempSync(join(tmpdir(), "test cache-"));
  context.after(() => rmSync(target, { recursive: true, force: true }));
  return target;
}

function writeArtifact(path: string, mode = 0o644): void {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, path, { mode });
}

function runCachePrune(target: string, expectedStatus = 0): string {
  const [builder] = job("test-builder").split(/\n  #/u);
  assert.ok(builder);
  const upload = step(builder, "name: Upload workspace test archive");
  const prune = step(builder, "name: Prune linked test executables before cache save");
  assert.ok(builder.includes(upload) && builder.indexOf(upload) < builder.indexOf(prune));
  assert.ok(builder.trimEnd().endsWith(prune.trimEnd()));
  const [header, script] = prune.split("\n        run: |\n");
  assert.equal(
    header,
    "name: Prune linked test executables before cache save\n" +
      "        if: github.event_name == 'push' && github.ref == 'refs/heads/main'\n" +
      "        shell: bash",
  );
  assert.ok(script);
  const result = spawnSync("bash", ["-c", script.replace(/^ {10}/gmu, "")], {
    cwd: target,
    env: { CARGO_TARGET_DIR: target, PATH: process.env.PATH },
    encoding: "utf8",
  });
  assert.ifError(result.error);
  assert.equal(result.status, expectedStatus, result.stderr);
  return expectedStatus === 0 ? result.stdout : result.stderr;
}

test("main trims linked tests, bins and examples after upload and keeps reusable artifacts", (context): void => {
  const target = cacheTarget(context);
  const debug = join(target, "debug");
  const preserved = [
    "deps/libexternal-0123456789abcdef.rlib",
    "deps/libworkspace-0123456789abcdef.rlib",
    "deps/libworkspace-0123456789abcdef.rmeta",
    "deps/libworkspace-0123456789abcdef.so",
    "deps/libworkspace-0123456789abcdef.d",
    ".fingerprint/workspace-aaaaaaaaaaaaaaaa/lib-workspace",
    ".fingerprint/workspace-bbbbbbbbbbbbbbbb/build-script-build",
    ".fingerprint/workspace-cccccccccccccccc/run-build-script-build",
    "build/workspace/out/generated",
    ".mbx-build-script-shims/workspace",
  ];
  for (const path of preserved) writeArtifact(join(debug, path), 0o755);
  const removed: string[] = [];
  for (const [name, hash, marker] of [
    ["integration", "0123456789abcdef", "test-integration-test-integration"],
    ["codex-router", "123456789abcdef0", "bin-codex-router"],
    ["sample_name", "23456789abcdef01", "example-sample_name"],
  ] as const) {
    const bin = join(debug, "deps", `${name}-${hash}`);
    const fp = join(debug, ".fingerprint", `workspace-${hash}`);
    writeFileSync(bin, Buffer.alloc(512 * 1024), { mode: 0o755 });
    writeArtifact(`${bin}.d`);
    for (const entry of [marker, `${marker}.json`, `dep-${marker}`, "invoked.timestamp"]) {
      writeArtifact(join(fp, entry));
    }
    removed.push(bin, `${bin}.d`, fp);
  }
  const second = join(debug, ".fingerprint", "another-0123456789abcdef");
  writeArtifact(join(second, "test-lib-another"));
  removed.push(second);

  const summary = runCachePrune(target);

  assert.match(
    summary,
    /Pruned 3 .*\(1 MiB\) and 4 fingerprint dirs; preserved 2 library archives/u,
  );
  for (const path of removed) assert.equal(existsSync(path), false, path);
  for (const path of preserved) {
    const file = join(debug, path);
    assert.equal(readFileSync(file, "utf8"), file);
  }
});

test("ambiguous fingerprints, links and non-binaries leave the entire cache intact", (context): void => {
  const target = cacheTarget(context);
  const deps = join(target, "debug/deps");
  const fingerprints = join(target, "debug/.fingerprint");
  writeArtifact(join(deps, "libkeep.rlib"));
  let nextHash = 0;
  function candidateFingerprint(
    name: string,
    hash = (++nextHash).toString(16).padStart(16, "0"),
  ): string {
    const bin = join(deps, `${name}-${hash}`);
    if (name === "linked-bin") {
      writeArtifact(join(target, "real-bin"), 0o755);
      symlinkSync(join(target, "real-bin"), bin);
    } else {
      writeArtifact(bin, name === "non-executable" ? 0o644 : 0o755);
    }
    if (name === "linked-sidecar") symlinkSync(bin, `${bin}.d`);
    else writeArtifact(`${bin}.d`);
    return join(fingerprints, `pkg-${hash}`);
  }

  candidateFingerprint("missing");
  mkdirSync(candidateFingerprint("empty"), { recursive: true });
  writeArtifact(join(candidateFingerprint("dep-only"), "dep-test-good"));
  for (const entry of [
    "lib-target",
    "dep-lib-target",
    "build-script-build",
    "run-build-script-build",
    "test-build-script-build",
    "unexpected",
    ".hidden",
  ]) {
    const fp = candidateFingerprint("mixed");
    writeArtifact(join(fp, "test-good"));
    writeArtifact(join(fp, entry));
  }
  const sharedHash = "aaaaaaaaaaaaaaaa";
  writeArtifact(join(candidateFingerprint("collision", sharedHash), "test-good"));
  writeArtifact(join(fingerprints, `second-${sharedHash}/lib-other`));
  writeArtifact(join(target, "real-dir/test-good"));
  symlinkSync(join(target, "real-dir"), candidateFingerprint("linked-dir"));
  const linkedMarker = candidateFingerprint("linked-marker");
  mkdirSync(linkedMarker);
  symlinkSync(join(target, "real-dir/test-good"), join(linkedMarker, "test-good"));
  for (const name of ["linked-bin", "linked-sidecar", "non-executable", "invalid.name"]) {
    writeArtifact(join(candidateFingerprint(name), "test-good"));
  }
  writeArtifact(join(candidateFingerprint("short", "abcd"), "test-good"));
  writeArtifact(join(candidateFingerprint("upper", "BB1234567890ABCD"), "test-good"));

  const before = readdirSync(target, { recursive: true }).sort();
  assert.match(runCachePrune(target), /Pruned 0 .*preserved 1 library/u);
  assert.deepEqual(readdirSync(target, { recursive: true }).sort(), before);
});

test("cache trimming requires both directories and a real library, but no binaries", (context): void => {
  const target = cacheTarget(context);
  assert.match(runCachePrune(target, 1), /deps/u);
  mkdirSync(join(target, "debug/deps"), { recursive: true });
  assert.match(runCachePrune(target, 1), /\.fingerprint/u);
  mkdirSync(join(target, "debug/.fingerprint"));
  assert.match(runCachePrune(target, 1), /library archives/u);
  writeArtifact(join(target, "debug/deps/libonly.rlib"));
  assert.match(runCachePrune(target), /Pruned 0 .*preserved 1 library/u);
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

test("cache mode is never overridden through the runner environment", (): void => {
  assert.equal(workflow.includes("ACTIONS_CACHE_MODE"), false);
});

test("ten pinned mbx steps isolate writers and wrap compilation only", () => {
  const action = "uses: jdx/mr-boxington-action@fa2438baea736deb5fc7c78eb80d1d1625f34bed # v1.10.2";
  assert.equal(workflow.split(action).length - 1, 10);
  assert.doesNotMatch(
    workflow,
    /Swatinem\/rust-cache|CI_RUST_CACHE_|assert-tls-provider-graph\.ts .* -- mbx /u,
  );
  for (const [name, generation, access, commands] of [
    ["checks-clippy-ts", "v2-static", "writer", { clippy: 5 }],
    ["checks-sqlx", "v2-static", "read", { "nextest run": 2 }],
    ["checks-local-e2e", "v2-static", "read", { build: 3, "nextest run": 3 }],
    ["variants-cycles", "v2-static", "read", { check: 1, "nextest run": 3 }],
    ["variants-bins-guard", "v2-static", "read", { build: 3, "nextest run": 2 }],
    ["checks-version-only", "v2-static", "read", { check: 1, test: 1 }],
    ["test-builder", "v3-test", "writer", { "nextest archive": 1 }],
    ["wire-contracts-doctests", "v3-test", "read", { check: 2, "nextest run": 11, test: 5 }],
    ["deploy-wasm", "v1-wasm-release", "writer", { clippy: 2, check: 1 }],
    ["wasm-test-builder", "v1-wasm", "writer", { "nextest archive": 1 }],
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
    if (generation === "v2-static")
      assert.ok(body.includes('\n      CARGO_BUILD_JOBS: "4"\n'), name);
    assert.deepEqual(
      cache.match(/^ +cache-generation:.*$/gmu),
      [`          cache-generation: ${generation}`],
      name,
    );
    const modes = body.match(/^ +cache-mode:.*$/gmu) ?? [];
    assert.deepEqual(modes, access === "read" ? ["    cache-mode: read"] : [], name);
    if (access === "read") assert.doesNotMatch(body, /actions\/cache\/save/u);
    assert.doesNotMatch(body, /^ +(?:run: )?cargo (?:build|clippy|check|nextest|test) /mu);
    const counts: Record<string, number> = {};
    for (const [, command] of body.matchAll(/^ +mbx (nextest \w+|\w+) /gmu)) {
      assert.ok(command);
      counts[command] = (counts[command] ?? 0) + 1;
    }
    assert.deepEqual(counts, commands, name);
  }
  for (const name of ["test-shards", "worker-shards"]) {
    assert.match(job(name), /cargo nextest run/u);
    assert.doesNotMatch(job(name), /mr-boxington-action|mbx nextest/u);
  }
});

test("Worker integration Clippy has a native TLS graph guard and uses mbx", () => {
  const lint = step(job("checks-clippy-ts"), "name: Lint Worker integration tests");
  const args =
    "clippy --locked -p collaboration-central-cloudflare --features test-support --test integration -- -D warnings";
  assert.ok(lint.includes("assert-tls-provider-graph.ts native-no-ring -- cargo " + args));
  assert.ok(lint.includes("\n          mbx " + args));
});

const releaseWorkflow = readFileSync(
  new URL("../../.github/workflows/release.yml", import.meta.url),
  "utf8",
);

test("release metadata uses dispatch automation for normal and hotfix checkouts", (): void => {
  assert.match(
    releaseWorkflow,
    /release_kind:\n +description: .*\n +required: true\n +type: choice\n +options: \['normal', 'hotfix'\]\n +default: 'normal'/u,
  );
  assert.match(
    releaseWorkflow,
    /base_tag:\n +description: .*main.*\n +required: false\n +type: string/u,
  );
  assert.ok(releaseWorkflow.includes("RELEASE_KIND: ${{ inputs.release_kind }}"));
  assert.ok(releaseWorkflow.includes("RELEASE_BASE_TAG: ${{ inputs.base_tag }}"));
  const source = step(releaseWorkflow, "name: Checkout tagged release source");
  const automation = step(releaseWorkflow, "name: Checkout release automation");
  const node = step(releaseWorkflow, "name: Install Node for release formula checks");
  const validation = step(releaseWorkflow, "name: Validate release metadata and architecture");
  assert.ok(source.includes("ref: ${{ inputs.tag != '' && inputs.tag || github.sha }}"));
  assert.ok(automation.includes("ref: ${{ github.sha }}"));
  assert.ok(automation.includes("path: automation"));
  assert.ok(automation.includes("persist-credentials: false"));
  assert.ok(node.includes("node-version-file: automation/verification/package.json"));
  assert.doesNotMatch(automation + node, /\n +if:/u);
  assert.ok(releaseWorkflow.indexOf(automation) < releaseWorkflow.indexOf(node));
  assert.ok(releaseWorkflow.indexOf(node) < releaseWorkflow.indexOf(validation));
  for (const token of [
    "node ../automation/verification/tooling/validate-release-ref.ts",
    "--require-head-match",
    "--dry-run",
    "--base-tag",
    "--release-kind",
    "--github-ref",
    ".sourceCommit",
    "cargo metadata --locked",
    "arm64",
  ])
    assert.ok(validation.includes(token), token);
});

test("only an untagged dry run may adopt the Cargo version", (): void => {
  const validation = step(releaseWorkflow, "name: Validate release metadata and architecture");
  assert.ok(releaseWorkflow.includes("RELEASE_INPUT_TAG: ${{ inputs.tag }}"));
  assert.ok(validation.includes('tag="${RELEASE_INPUT_TAG}"'));
  assert.ok(validation.includes('--tag "${tag}"'));
  assert.ok(validation.includes("jq -er '.version'"));
  const check = validation.split('\n          )"\n')[1]?.split("\n          {")[0];
  assert.ok(check, "expected version comparison after Cargo metadata");
  assert.ok(check.includes('release_version="${cargo_version}"'));
  for (const [dryRun, tag, releaseVersion, status] of [
    ["true", "", "", 0],
    ["true", "v1.0.0", "1.0.0", 0],
    ["true", "v1.0.1", "1.0.1", 1],
    ["false", "", "", 1],
  ] as const) {
    const result: SpawnSyncReturns<string> = spawnSync("bash", ["-c", check], {
      env: {
        RELEASE_DRY_RUN: dryRun,
        RELEASE_INPUT_TAG: tag,
        RELEASE_KIND: "normal",
        cargo_version: "1.0.0",
        release_version: releaseVersion,
      },
      encoding: "utf8",
    });
    assert.equal(result.status, status, result.stderr);
    if (status === 1) assert.match(result.stderr, /version does not match/u);
  }
});

test("only normal releases on main can save and prune Darwin release caches", (): void => {
  const condition = "github.ref == 'refs/heads/main' && inputs.release_kind == 'normal'";
  assert.ok(
    step(releaseWorkflow, "name: Report cache save policy").includes(
      "CACHE_SAVE_ALLOWED: ${{ " + condition + " }}",
    ),
  );
  assert.ok(
    step(releaseWorkflow, "name: Cache release dependencies").includes(
      "save-if: ${{ " + condition + " }}",
    ),
  );
  assert.ok(
    releaseWorkflow
      .split("\n  prune-release-caches:\n")[1]
      ?.includes("if: always() && " + condition + " && needs.release.result == 'success'"),
  );
});
