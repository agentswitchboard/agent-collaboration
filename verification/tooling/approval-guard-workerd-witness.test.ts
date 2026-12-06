import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import {
  parseGuardManifest,
  selectWorkerdSites,
  type WorkerdSite,
} from "./approval-guard-manifest.ts";
import {
  guardedSource,
  temporaryDirectory,
  witnessedRemoval,
} from "./approval-guard-test-fixtures.ts";
import type { WitnessWorkspace } from "./approval-guard-witness.ts";
import {
  buildWorkerdReceipt,
  classifyCase,
  parseTapSummary,
  witnessWorkerdSites,
  workerdBuildCommand,
  workerdExitCode,
  workerdLinkBuildCommand,
  workerdTestCommand,
} from "./approval-guard-workerd-witness.ts";
import type { CommandResult, CommandRunner } from "./process-command.ts";
import { parseArguments } from "./verify-approval-guards.ts";

const witness = {
  testFile: "verification/targets/workerd-approval-store.test.ts",
  testName: "Workerd refuses another organization",
  expectedFailureSignal: "expected:\n    kind: 'runNotRegistered'",
};

function tap(pass: number, fail: number, body = ""): string {
  return `TAP version 13\n${body}\n# tests ${pass + fail}\n# pass ${pass}\n# fail ${fail}\n# cancelled 0\n# skipped 0\n`;
}

const casePassed: CommandResult = { status: 0, stdout: tap(1, 0), stderr: "" };
const caseFailedWithSignal: CommandResult = {
  status: 1,
  stdout: tap(
    0,
    1,
    `not ok 1 - ${witness.testName}\n  expected:\n    kind: 'runNotRegistered'\n  actual:\n    kind: 'receipt'`,
  ),
  stderr: "",
};
const built: CommandResult = { status: 0, stdout: "", stderr: "" };

function site(overrides: Partial<WorkerdSite> = {}): WorkerdSite {
  return {
    groupId: "G01",
    title: "scope organization",
    site: "organization check",
    file: "src/guard.rs",
    find: "organization == 1",
    replace: "true",
    witness,
    ...overrides,
  };
}

/** A scratch root holding the guarded source, and a runner that answers by command kind. */
function workspace(
  context: TestContext,
  answerCase: (source: string) => CommandResult,
  answerBuild: (source: string) => CommandResult = () => built,
): { workspace: WitnessWorkspace; commands: string[][]; root: string } {
  const root = temporaryDirectory(context, "workerd-witness-");
  mkdirSync(join(root, "src"));
  const path = join(root, "src/guard.rs");
  writeFileSync(path, guardedSource);
  const commands: string[][] = [];
  const runner: CommandRunner = (command) => {
    commands.push([...command]);
    const source = readFileSync(path, "utf8");
    return command[0] === "worker-build" ? answerBuild(source) : answerCase(source);
  };
  let now = 0;
  return {
    root,
    commands,
    workspace: { root, runner, env: {}, elapsedMilliseconds: () => (now += 10) },
  };
}

test("--host selects the Workerd witnesses and refuses --discover there", () => {
  assert.equal(parseArguments(["--all"]).host, "native");
  assert.equal(parseArguments(["--guard", "G10", "--host", "workerd"]).host, "workerd");
  assert.throws(() => parseArguments(["--all", "--host", "tokio"]), /--host is native or workerd/);
  assert.throws(
    () => parseArguments(["--all", "--discover", "--host", "workerd"]),
    /--discover runs only on the native host/,
  );
});

test("the manifest selects only Workerd-witnessed sites and refuses a group without one", () => {
  const manifest = parseGuardManifest({
    guardMap: "map",
    guards: [
      { id: "G01", title: "scope", removals: [witnessedRemoval({ workerd: witness })] },
      { id: "G02", title: "native only", removals: [witnessedRemoval()] },
    ],
    workerdHostGuards: [
      {
        id: "W01",
        title: "transaction rollback",
        removals: [
          {
            site: "rollback",
            file: "src/tx.rs",
            find: "if failed",
            replace: "if false",
            workerd: witness,
          },
        ],
      },
    ],
  });
  assert.deepEqual(
    selectWorkerdSites(manifest, { kind: "all" }).map((selected) => [
      selected.groupId,
      selected.site,
    ]),
    [
      ["G01", "organization check"],
      ["W01", "rollback"],
    ],
  );
  assert.throws(
    () => selectWorkerdSites(manifest, { kind: "ids", ids: ["G02"] }),
    /G02 has no Workerd witness/,
  );
  assert.throws(
    () =>
      parseGuardManifest({
        guardMap: "map",
        guards: [],
        workerdHostGuards: [
          {
            id: "W01",
            title: "a",
            removals: [
              {
                site: "s",
                file: "f",
                find: "a",
                replace: "b",
                workerd: { ...witness, expectedFailureSignal: "2 !== 3" },
              },
            ],
          },
        ],
      }),
    /W01 s \(workerd\): "2 !== 3" is too short/,
  );
});

test("a case run is classified from its TAP summary and exit status", () => {
  assert.deepEqual(parseTapSummary(tap(1, 0)), { pass: 1, fail: 0, cancelled: 0 });
  assert.equal(parseTapSummary("no summary"), undefined);
  assert.equal(classifyCase(casePassed), "passed");
  assert.equal(classifyCase(caseFailedWithSignal), "failed");
  assert.equal(classifyCase({ status: 0, stdout: tap(0, 0), stderr: "" }), "zero_match");
  assert.equal(classifyCase({ status: 0, stdout: tap(2, 0), stderr: "" }), "multiple_matches");
  assert.equal(classifyCase({ status: 1, stdout: "crashed", stderr: "" }), "runner_error");
  assert.deepEqual(workerdTestCommand(witness).slice(-2), [
    "--test-name-pattern=^Workerd refuses another organization$",
    witness.testFile,
  ]);
});

test("a removal is proven only when the rebuilt bundle fails its case with the signal", (context) => {
  const {
    workspace: scratch,
    commands,
    root,
  } = workspace(context, (source) =>
    source.includes("organization == 1") ? casePassed : caseFailedWithSignal,
  );
  const run = witnessWorkerdSites(scratch, [site()]);
  assert.deepEqual(
    run.outcomes.map((outcome) => outcome.status),
    ["proven"],
  );
  assert.equal(readFileSync(join(root, "src/guard.rs"), "utf8"), guardedSource);
  assert.deepEqual(
    commands.map((command) => command[0]),
    [
      "worker-build",
      "worker-build",
      "node",
      "worker-build",
      "worker-build",
      "node",
      "worker-build",
      "worker-build",
    ],
  );
  assert.deepEqual(commands[0], [...workerdBuildCommand]);
  assert.deepEqual(commands[1], [...workerdLinkBuildCommand]);
  assert.equal(workerdExitCode(run), 0);
  const receipt = buildWorkerdReceipt(
    { sourceCommit: "abc", overlayPaths: [], manifest: "m.json", selection: ["G01"] },
    run,
  );
  assert.deepEqual(receipt.removalCounts, { proven: 1 });
});

test("a Rust Workerd witness runs one test with its features and is proven only by its own failure", (context) => {
  const rust = {
    package: "collaboration-central-cloudflare",
    testTarget: "integration",
    testSelector: "workspace_requests::alarm_case",
    features: ["test-support"],
    expectedFailureSignal: "the object did not dispatch a due approval alarm",
  };
  const line = (result: string) =>
    `        ${result} [   1.000s] (1/1) ${rust.package}::${rust.testTarget} ${rust.testSelector}`;
  const passed: CommandResult = {
    status: 0,
    stdout: "",
    stderr: `${line("PASS")}\n────────────\n     Summary [   1.000s] 1 test run: 1 passed, 9 skipped\n`,
  };
  const failed: CommandResult = {
    status: 100,
    stdout: "",
    stderr: `${line("FAIL")}\n  stderr ───\n    Error: "${rust.expectedFailureSignal}"\n────────────\n     Summary [   1.000s] 1 test run: 0 passed, 1 failed, 9 skipped\n`,
  };
  const command = workerdTestCommand(rust);
  assert.deepEqual(command.slice(0, 3), ["cargo", "nextest", "run"]);
  assert.deepEqual(command.slice(-2), ["--features", "test-support"]);
  const statuses = (answer: (source: string) => CommandResult) => {
    const { workspace: scratch } = workspace(context, answer);
    return witnessWorkerdSites(scratch, [site({ witness: rust })]).outcomes.map((outcome) => [
      outcome.status,
      outcome.testFile,
    ]);
  };
  assert.deepEqual(
    statuses((source) => (source.includes("organization == 1") ? passed : failed)),
    [["proven", "collaboration-central-cloudflare::integration"]],
  );
  assert.deepEqual(
    statuses(() => passed),
    [["failed_to_catch", "collaboration-central-cloudflare::integration"]],
  );
});

test("a green, wrongly red, unbuildable or baseline-red removal is never proven", (context) => {
  const statuses = (
    answer: (source: string) => CommandResult,
    build?: (source: string) => CommandResult,
  ) => {
    const { workspace: scratch, root } = workspace(context, answer, build);
    const run = witnessWorkerdSites(scratch, [site()]);
    assert.equal(readFileSync(join(root, "src/guard.rs"), "utf8"), guardedSource);
    assert.equal(workerdExitCode(run), 1);
    return run.outcomes.map((outcome) => outcome.status);
  };
  assert.deepEqual(
    statuses(() => casePassed),
    ["failed_to_catch"],
  );
  assert.deepEqual(
    statuses((source) =>
      source.includes("organization == 1")
        ? casePassed
        : { status: 1, stdout: tap(0, 1, "not ok 1 - other assertion"), stderr: "" },
    ),
    ["wrong_signal"],
  );
  assert.deepEqual(
    statuses(
      () => casePassed,
      (source) =>
        source.includes("organization == 1")
          ? built
          : { status: 1, stdout: "", stderr: "error[E0308]" },
    ),
    ["compile_error"],
  );
  assert.deepEqual(
    statuses(() => caseFailedWithSignal),
    ["baseline_failed"],
  );
  assert.deepEqual(
    (() => {
      const { workspace: scratch } = workspace(context, () => casePassed);
      return witnessWorkerdSites(scratch, [site({ find: "absent anchor" })]).outcomes.map(
        (outcome) => outcome.status,
      );
    })(),
    ["anchor_error"],
  );
});
