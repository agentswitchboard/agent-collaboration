import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { gate, gatePlans, job } from "./ci-workflow-stage-b.fixtures.ts";

const { empty, ts, scoped, variants, warm, full } = gatePlans;
const validMergeGroupBaseSha = "0123456789abcdef0123456789abcdef01234567";

test("plan and ci-gate wire full history and merge_group base_sha for merge queues", () => {
  const plan = job("plan");
  assert.ok(
    plan.includes(
      "if: github.event_name == 'pull_request' || github.event_name == 'merge_group'\n        uses: actions/checkout@v5\n        with:\n          fetch-depth: 0",
    ),
  );
  assert.equal(
    plan.split(
      "CI_DIFF_BASE: ${{ github.event.pull_request.base.sha || github.event.merge_group.base_sha }}",
    ).length,
    3,
  );
  assert.ok(job("ci-gate").includes("BASE_SHA: ${{ github.event.merge_group.base_sha || '' }}"));
});

test("ci-gate accepts docs and ts_only on merge_group only with a valid base SHA and still rejects scoped/cache_warm", () => {
  gate({ ...full, GITHUB_EVENT_NAME: "merge_group" }, 0);
  gate({ ...full, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: validMergeGroupBaseSha }, 0);

  for (const env of [empty, ts]) {
    gate({ ...env, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: validMergeGroupBaseSha }, 0);
    for (const badBase of ["", "not-a-sha", "0".repeat(40), "0123456789abcdef"]) {
      gate({ ...env, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: badBase }, 1);
    }
  }

  for (const badResult of ["skipped", "failure", "cancelled"]) {
    gate(
      {
        ...ts,
        GITHUB_EVENT_NAME: "merge_group",
        BASE_SHA: validMergeGroupBaseSha,
        CLIPPY_RESULT: badResult,
      },
      1,
    );
  }

  for (const env of [scoped, variants, warm]) {
    gate({ ...env, GITHUB_EVENT_NAME: "merge_group" }, 1);
    gate({ ...env, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: validMergeGroupBaseSha }, 1);
  }
});

test("merge_group CLI resolves base_sha diffs for docs/ts_only and falls back to full when base_sha is missing or invalid", (context) => {
  const repo = mkdtempSync(join(tmpdir(), "select-ci-plan-mq-"));
  context.after(() => rmSync(repo, { recursive: true, force: true }));
  const git = (args: readonly string[]): string =>
    execFileSync("git", ["-C", repo, ...args], { encoding: "utf8" }).trim();
  const commitFiles = (message: string, files: Readonly<Record<string, string>>): string => {
    for (const [relativePath, content] of Object.entries(files)) {
      const fullPath = join(repo, relativePath);
      mkdirSync(dirname(fullPath), { recursive: true });
      writeFileSync(fullPath, content);
      git(["add", "--", relativePath]);
    }
    git([
      "-c",
      "user.name=CI Planner Test",
      "-c",
      "user.email=ci@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "--no-gpg-sign",
      "--quiet",
      "-m",
      message,
    ]);
    return git(["rev-parse", "HEAD"]);
  };

  git(["init", "--quiet"]);
  const baseSha = commitFiles("base", {
    "README.md": "# base\n",
    ".github/workflows/ci.yml": "name: Validate changes\n",
    "verification/tooling/flake-quarantine.json": "[]\n",
    "crates/demo/Cargo.toml": '[package]\nname = "demo"\nversion = "0.1.0"\n',
    "crates/demo/src/lib.rs": "pub fn ok() {}\n",
  });
  const docsSha = commitFiles("docs only", { "docs/note.md": "hello\n" });
  const tsSha = commitFiles("ts only", { "verification/tooling/proof.test.ts": "export {};\n" });
  const mixedSha = commitFiles("mixed ts and rust", {
    "crates/demo/src/lib.rs": "pub fn ok() -> bool { true }\n",
  });

  const planner = fileURLToPath(new URL("./select-ci-plan.ts", import.meta.url));
  const runPlanner = (
    flag: "--precheck" | "--plan",
    base: string | undefined,
    head: string,
  ): Readonly<Record<string, string>> => {
    const outputFile = join(repo, `out-${flag.slice(2)}-${Math.random().toString(16).slice(2)}`);
    writeFileSync(outputFile, "");
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      CI_EVENT_NAME: "merge_group",
      CI_MERGE_QUEUE_ACTIVE: "true",
      CI_DIFF_HEAD: head,
      GITHUB_OUTPUT: outputFile,
    };
    if (base !== undefined) env.CI_DIFF_BASE = base;
    else delete env.CI_DIFF_BASE;
    const result = spawnSync(process.execPath, [planner, flag], {
      cwd: repo,
      env,
      encoding: "utf8",
    });
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    return Object.fromEntries(
      readFileSync(outputFile, "utf8")
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((line) => {
          const index = line.indexOf("=");
          return [line.slice(0, index), line.slice(index + 1)];
        }),
    );
  };

  assert.equal(runPlanner("--precheck", baseSha, docsSha).docs_only, "true");
  assert.equal(runPlanner("--plan", baseSha, docsSha).mode, "docs");

  assert.equal(runPlanner("--precheck", docsSha, tsSha).ts_only, "true");
  assert.equal(runPlanner("--plan", docsSha, tsSha).mode, "ts_only");

  assert.equal(runPlanner("--precheck", baseSha, mixedSha).ts_only, "false");
  assert.equal(runPlanner("--plan", baseSha, mixedSha).mode, "full");

  for (const invalidBase of [undefined, "", "0".repeat(40), "not-a-commit", mixedSha, docsSha]) {
    assert.equal(
      runPlanner("--plan", invalidBase, docsSha).mode,
      "full",
      String(invalidBase ?? "<unset>"),
    );
  }
});
