import assert from "node:assert/strict";
import { spawnSync, type SpawnSyncReturns } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { job, step } from "./ci-workflow-stage-b.fixtures.ts";

const releaseWorkflow = readFileSync(
  new URL("../../.github/workflows/release.yml", import.meta.url),
  "utf8",
);

function extractShardLeakGateScript(): string {
  const shards = job("test-shards");
  assert.match(shards, /^      RUNNER_NEXTEST_TMP: \/tmp\/ci-t$/mu);
  const prepare = step(shards, "name: Prepare shard test temp root");
  const partition = step(shards, "name: Run workspace test partition");
  const quarantined = step(shards, "name: Quarantined workspace tests (watch)");
  const cutover = step(shards, "name: Test isolated default Router port cutover");
  const leakGate = step(shards, "name: Reject leaked test temp dirs and surviving test processes");

  assert.ok(shards.indexOf(prepare) < shards.indexOf(partition));
  assert.ok(shards.indexOf(cutover) < shards.indexOf(leakGate));
  assert.match(prepare, /mkdir -m 700 -p "\$RUNNER_NEXTEST_TMP"/u);
  for (const testStep of [partition, quarantined, cutover]) {
    assert.match(testStep, /^          TMPDIR: \/tmp\/ci-t$/mu);
  }
  assert.match(leakGate, /^        if: always\(\)$/mu);

  const script = leakGate.split("\n        run: |\n")[1]?.replace(/^ {10}/gmu, "");
  assert.ok(script);
  return script;
}

interface LeakGateRunOptions {
  readonly script: string;
  readonly workspaceRoot: string;
  readonly tempRoot: string;
  readonly pathPrefix?: string;
  readonly fakePsOutput?: string;
  readonly fakePsStatus?: number;
}

function runLeakGate(options: LeakGateRunOptions): SpawnSyncReturns<string> {
  const env: Record<string, string | undefined> = {
    PATH: options.pathPrefix ? `${options.pathPrefix}:${process.env.PATH}` : process.env.PATH,
    GITHUB_WORKSPACE: options.workspaceRoot,
    RUNNER_NEXTEST_TMP: options.tempRoot,
    FAKE_PS_OUTPUT: options.fakePsOutput ?? "",
    FAKE_PS_STATUS: String(options.fakePsStatus ?? 0),
  };
  const result = spawnSync("bash", ["-c", options.script], { env, encoding: "utf8" });
  assert.ifError(result.error);
  return result;
}

test("workspace shard leak gate fails closed on leaked temp dirs, surviving processes, and ps errors", (context): void => {
  const script = extractShardLeakGateScript();
  const root = mkdtempSync(join(tmpdir(), "ci-leak-gate-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));

  const fakeBinDir = join(root, "bin");
  const workspaceRoot = join(root, "workspace");
  const tempRoot = join(root, "ci-t");
  mkdirSync(fakeBinDir, { recursive: true });
  mkdirSync(workspaceRoot, { recursive: true });
  mkdirSync(tempRoot, { recursive: true });

  writeFileSync(
    join(fakeBinDir, "ps"),
    `#!/usr/bin/env bash
set -euo pipefail
if [[ "\${FAKE_PS_STATUS:-0}" != "0" ]]; then
  echo "ps failed" >&2
  exit "\${FAKE_PS_STATUS}"
fi
printf '%s\n' "\${FAKE_PS_OUTPUT:-}"
`,
    { mode: 0o755 },
  );

  // Clean run passes and removes the empty temp root.
  const cleanResult = runLeakGate({
    script,
    workspaceRoot,
    tempRoot,
    pathPrefix: fakeBinDir,
    fakePsOutput: "  100     1 /sbin/init\n  200   100 bash -c true",
  });
  assert.equal(cleanResult.status, 0, cleanResult.stderr);
  assert.equal(existsSync(tempRoot), false);

  // Missing temp root (earlier setup step failed before Prepare) exits cleanly without noise.
  const missingRootResult = runLeakGate({
    script,
    workspaceRoot,
    tempRoot,
    pathPrefix: fakeBinDir,
    fakePsOutput: "  100     1 /sbin/init",
  });
  assert.equal(missingRootResult.status, 0, missingRootResult.stderr);
  assert.equal(missingRootResult.stderr, "");

  // Leaked tXXXXXX directory fails closed and reports the leaked entry on stderr.
  const leakedDir = join(tempRoot, "t123456");
  mkdirSync(leakedDir, { recursive: true });
  const leakedDirResult = runLeakGate({
    script,
    workspaceRoot,
    tempRoot,
    pathPrefix: fakeBinDir,
    fakePsOutput: "  100     1 /sbin/init",
  });
  assert.equal(leakedDirResult.status, 1);
  assert.match(leakedDirResult.stderr, /t123456/u);
  rmSync(leakedDir, { recursive: true, force: true });

  // Surviving target/debug/deps process fails closed and reports the offending process.
  const depsProcess = `${workspaceRoot}/target/debug/deps/leaked_test-0123456789abcdef --nocapture`;
  const leakedProcResult = runLeakGate({
    script,
    workspaceRoot,
    tempRoot,
    pathPrefix: fakeBinDir,
    fakePsOutput: `  100     1 /sbin/init\n  4242     1 ${depsProcess}`,
  });
  assert.equal(leakedProcResult.status, 1);
  assert.match(leakedProcResult.stderr, /leaked_test-0123456789abcdef/u);

  // A failing ps command aborts under pipefail and is never treated as clean.
  const failedPsResult = runLeakGate({
    script,
    workspaceRoot,
    tempRoot,
    pathPrefix: fakeBinDir,
    fakePsStatus: 1,
  });
  assert.notEqual(failedPsResult.status, 0);
});

test("workspace shard leak gate catches a live surviving deps process when host ps is permitted", (context): void => {
  const probePs = spawnSync("ps", ["-eo", "pid=,ppid=,args="], { encoding: "utf8" });
  if (probePs.error || probePs.status !== 0) {
    context.skip("host sandbox blocks /bin/ps execution");
    return;
  }

  const script = extractShardLeakGateScript();
  const workspaceRoot = mkdtempSync(join(tmpdir(), "ci-leak-live-ws-"));
  const tempRoot = mkdtempSync(join(tmpdir(), "ci-leak-live-tmp-"));
  context.after(() => {
    rmSync(workspaceRoot, { recursive: true, force: true });
    rmSync(tempRoot, { recursive: true, force: true });
  });

  // Clean run against real ps must not self-match its own pipeline.
  const cleanResult = runLeakGate({ script, workspaceRoot, tempRoot });
  assert.equal(cleanResult.status, 0, cleanResult.stderr);
  assert.equal(existsSync(tempRoot), false);

  const fakeDepsDir = join(workspaceRoot, "target", "debug", "deps");
  mkdirSync(fakeDepsDir, { recursive: true });
  const fakeBin = join(fakeDepsDir, "leaked_live-0123456789abcdef");
  writeFileSync(fakeBin, '#!/usr/bin/env bash\nprintf "ready\\n" >&6\nread -r _ <&7\n', {
    mode: 0o755,
  });

  const leakedProc = spawnSync(
    "bash",
    [
      "-c",
      `mkfifo "$READY_FIFO" "$HOLD_FIFO"
       exec 6<>"$READY_FIFO" 7<>"$HOLD_FIFO"
       "$FAKE_BIN" &
       pid=$!
       trap 'exec 6>&- 7>&- 2>/dev/null || true; kill -KILL "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT
       read -r _ <&6
       bash -c "$GATE_SCRIPT"`,
    ],
    {
      env: {
        PATH: process.env.PATH,
        FAKE_BIN: fakeBin,
        READY_FIFO: join(workspaceRoot, "ready.fifo"),
        HOLD_FIFO: join(workspaceRoot, "hold.fifo"),
        GATE_SCRIPT: script,
        GITHUB_WORKSPACE: workspaceRoot,
        RUNNER_NEXTEST_TMP: tempRoot,
      },
      encoding: "utf8",
    },
  );
  assert.ifError(leakedProc.error);
  assert.equal(leakedProc.status, 1);
  assert.match(leakedProc.stderr, /leaked_live-0123456789abcdef/u);
});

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

test("release workflow promotes verified assets through promote-release-asset.sh", (): void => {
  const publish = step(releaseWorkflow, "name: Publish GitHub release asset");
  assert.match(publish, /bash automation\/scripts\/tooling\/promote-release-asset\.sh/u);
  for (const envVar of [
    "RELEASE_API=",
    "UPLOADED_ASSET_ID=",
    "ASSET_NAME=",
    "ASSET_SHA256=",
    "EXISTING_ASSET_ID=",
    "PREVIOUS_ASSET_NAME=",
  ]) {
    assert.ok(publish.includes(envVar), envVar);
  }
  assert.doesNotMatch(publish, /gh api -X (?:PATCH|DELETE)/u);
});
