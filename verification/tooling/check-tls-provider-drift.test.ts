import assert from "node:assert/strict";
import { resolve } from "node:path";
import { test } from "node:test";
import { driftViolations } from "./check-tls-provider-drift.ts";
import { classifyBuildCommand } from "./tls-build-classification.ts";
import { typeScriptViolations } from "./tls-drift-typescript.ts";
import { workflowViolations } from "./tls-drift-workflows.ts";

const repositoryRoot = resolve(import.meta.dirname, "../..");
const gate = "node verification/tooling/assert-tls-provider-graph.ts";

function step(...lines: string[]): string {
  return [
    "jobs:",
    "  build:",
    "    steps:",
    "      - name: step",
    "        run: |",
    ...lines.map((line) => `          ${line}`),
  ].join("\n");
}

test("the real read-only workflow commands are read-only-inspect, never a catch-all (F7)", () => {
  for (const command of [
    "cargo fmt --all -- --check",
    "cargo tree --locked --color never --target aarch64-apple-darwin -p codex-router-cli -p agent-collaboration -e normal,build,features",
    "cargo deny check",
    "cargo audit",
    "cargo fetch --locked",
    "cargo metadata --locked --no-deps --format-version 1",
  ])
    assert.equal(classifyBuildCommand(command.split(" ")).kind, "read-only-inspect", command);
  assert.equal(classifyBuildCommand(["cargo", "frobnicate"]).kind, "unclassified");
  assert.equal(classifyBuildCommand(["cargo", "nextest", "replay"]).kind, "unclassified");
  assert.equal(classifyBuildCommand(["cargo", "nextest", "list", "-p", "x"]).kind, "graph-build");
  assert.equal(
    classifyBuildCommand(["cargo", "nextest", "run", "--binaries-metadata", "m.json"]).kind,
    "archive-consumer",
  );
  assert.equal(
    classifyBuildCommand(["cargo", "install", "worker-build", "--version", "0.8.7"]).kind,
    "tool-install",
  );
  assert.equal(classifyBuildCommand(["worker-build", "--version"]).kind, "tool-install");
});

test("the repository's workflows and tooling have no ungated build site", () => {
  assert.deepEqual(driftViolations(repositoryRoot), []);
});

test("a workflow build passes only behind an earlier, matching, honoured gate of an accepted role", () => {
  const build = "cargo build --locked -p codex-router-cli --bin codex-router";
  assert.deepEqual(workflowViolations("ci.yml", step(`${gate} native-tls -- ${build}`, build)), []);
  assert.deepEqual(
    workflowViolations(
      "ci.yml",
      step(`set -euo pipefail`, `${gate} native-tls -- ${build}`, `${build} 2>&1 | tee build.log`),
    ),
    [],
  );
  const cases: [string, string, RegExp][] = [
    ["missing", step(build), /missing gate before graph-build/],
    [
      "mismatched",
      step(`${gate} native-tls -- cargo build --locked -p codex-router-cli`, build),
      /mismatched gate/,
    ],
    ["late", step(build, `${gate} native-tls -- ${build}`), /late gate/],
    ["ignored ||", step(`${gate} native-tls -- ${build} || true`, build), /failure ignored/],
    ["ignored set +e", step("set +e", `${gate} native-tls -- ${build}`, build), /failure ignored/],
    ["ignored background", step(`${gate} native-tls -- ${build} &`, build), /failure ignored/],
    ["wrong role", step(`${gate} worker-none -- ${build}`, build), /cannot approve graph-build/],
    [
      "worker native role",
      step(
        `${gate} native-tls -- worker-build crates/w -- --locked`,
        "worker-build crates/w -- --locked",
      ),
      /cannot approve graph-build/,
    ],
    [
      "unknown verb",
      step("cargo frobnicate -p x"),
      /unclassified invocation \(unknown cargo verb frobnicate\)/,
    ],
    [
      "substitution",
      step('graph="$(cargo build -p x)"'),
      /missing gate before graph-build cargo build -p x/,
    ],
    [
      "continued",
      step("cargo nextest archive --locked \\", "  -p x --archive-file a.tar.zst"),
      /missing gate before graph-build cargo nextest archive --locked -p x/,
    ],
  ];
  for (const [name, workflow, expected] of cases)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
});

test("workflow scanning reaches loops, conditionals and single-line runs", () => {
  const loop = step(
    "for crate in a b; do",
    '  if has "$crate"; then',
    `    ${gate} native-no-ring -- cargo check --locked -p "$crate"`,
    '    cargo check --locked -p "$crate"',
    "  fi",
    "done",
  );
  assert.deepEqual(workflowViolations("ci.yml", loop), []);
  const single = [
    "jobs:",
    "  a:",
    "    steps:",
    "      - run: cargo clippy --workspace --all-targets -- -D warnings",
  ].join("\n");
  assert.match(
    workflowViolations("ci.yml", single).join(),
    /missing gate before graph-build cargo clippy --workspace/,
  );
});

const gatedHelper = `import { spawnSync } from "node:child_process";
import { runGatedBuild } from "./assert-tls-provider-graph.ts";
runGatedBuild({ command: ["cargo", "build", "-p", "x"] }, "native-tls", ({ command }) =>
  spawnSync(command[0] ?? "", command.slice(1)));`;

test("a TypeScript build site passes only inside the gate or through a CommandRunner (F8)", () => {
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", gatedHelper), []);
  const runnerOnly = `export const build = ["cargo", "nextest", "run", "-p", "x"];\nexport function go(runner) { return runner(build, {}); }`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", runnerOnly), []);
  const boundConst = `import { spawnSync } from "node:child_process";\nconst build = ["cargo", "clippy", "-p", "x"];\nrunGatedBuild({ command: build }, "native-no-ring", ({ command }) => spawnSync(command[0], command.slice(1)));`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", boundConst), []);
  const readOnly = `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["metadata", "--no-deps"]);\nconst same = name === "cargo";`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", readOnly), []);
  const cases: [string, string, RegExp][] = [
    [
      "missing",
      `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["build", "-p", "x"]);`,
      /helper.ts:2: graph-build `cargo build -p` in a file that spawns processes directly/,
    ],
    [
      "late",
      `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["build", "-p", "x"]);\n${gatedHelper.split("\n").slice(1).join("\n")}`,
      /helper.ts:2: graph-build/,
    ],
    [
      "ignored",
      `import { spawnSync } from "node:child_process";\ntry { runGatedBuild({ command: ["cargo", "build"] }, "native-tls", () => 0); } catch {}\nspawnSync("worker-build", ["crates/w", "--", "--locked"]);`,
      /helper.ts:3: graph-build `worker-build crates\/w --`/,
    ],
    [
      "bound const used outside the gate",
      `import { spawnSync } from "node:child_process";\nconst build = ["cargo", "build", "-p", "x"];\nrunGatedBuild({ command: build }, "native-tls", () => 0);\nspawnSync(build[0], build.slice(1));`,
      /helper.ts:2: graph-build/,
    ],
    [
      "unclassifiable",
      `const args = ["build"];\nrun(["cargo", ...args]);`,
      /unclassifiable cargo call site/,
    ],
    [
      "unknown verb",
      `run(["cargo", "frobnicate"]);`,
      /unclassifiable cargo call site \(unknown cargo verb frobnicate\)/,
    ],
    [
      "ungated import",
      `import { runUngatedProcess } from "./ungated-process.ts";`,
      /imports ungated-process.ts/,
    ],
    [
      "ungated runProcess",
      "export const runProcess: CommandRunner = runUngatedProcess;",
      /runProcess no longer passes through gatedRunner/,
    ],
  ];
  for (const [name, source, expected] of cases) {
    const file =
      name === "ungated runProcess"
        ? "verification/tooling/process-command.ts"
        : "verification/tooling/helper.ts";
    assert.match(typeScriptViolations(file, source).join("\n"), expected, name);
  }
});
