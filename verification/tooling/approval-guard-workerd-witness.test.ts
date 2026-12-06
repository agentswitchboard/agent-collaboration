import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import {
  isNextestWorkerdWitness,
  loadGuardManifest,
  parseGuardManifest,
  selectWorkerdSites,
  type WorkerdNodeWitness,
  type WorkerdSite,
} from "./approval-guard-manifest.ts";
import {
  guardedSource,
  temporaryDirectory,
  witnessedRemoval,
} from "./approval-guard-test-fixtures.ts";
import type { WitnessWorkspace } from "./approval-guard-witness.ts";
import { classifyTapCase, parseTapSummary } from "./approval-guard-tap.ts";
import {
  doubleQuotedMessageRed,
  g05NullRed,
  g05StopStandsRed,
  g05WrongRefusalRed,
  genuineAssertionRed,
  messagelessDeepEqualRed,
  nodeTapWitnessName,
  nodeTapWitnessSignal,
  setupTypeErrorRed,
  signalOnlyInOperandRed,
  signalOnlyInStackRed,
} from "./approval-guard-tap-node-fixtures.ts";
import {
  buildWorkerdReceipt,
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
  expectedFailureIn: "assertionOperands" as const,
  expectedFailureSignal: "expected:\n    kind: 'runNotRegistered'",
  expectedActualSignal: "actual:\n    kind: 'receipt'",
};

/** A `node --test` TAP report holding `points`, with its closing summary. */
function tap(points: string, counts: { pass: number; fail: number; cancelled?: number }): string {
  const cancelled = counts.cancelled ?? 0;
  return `TAP version 13\n${points}\n1..1\n# tests ${counts.pass + counts.fail + cancelled}\n# suites 0\n# pass ${counts.pass}\n# fail ${counts.fail}\n# cancelled ${cancelled}\n# skipped 0\n`;
}

/** One top-level test point with its YAML diagnostic block. */
function point(ok: boolean, name: string, diagnostic: readonly string[]): string {
  return [
    `# Subtest: ${name}`,
    `${ok ? "ok" : "not ok"} 1 - ${name}`,
    "  ---",
    "  duration_ms: 12.5",
    "  type: 'test'",
    ...diagnostic,
    "  ...",
  ].join("\n");
}

function failureDiagnostic(failureType: string, error: string, extra: string[] = []): string[] {
  return [
    `  failureType: '${failureType}'`,
    "  error: |-",
    `    ${error}`,
    "  code: 'ERR_ASSERTION'",
    ...extra,
  ];
}

const signalOnStderr = `node:internal/test_runner\n${witness.expectedFailureSignal}\n`;

const casePassed: CommandResult = {
  status: 0,
  stdout: tap(point(true, witness.testName, []), { pass: 1, fail: 0 }),
  stderr: "",
};
const caseFailedWithSignal: CommandResult = {
  status: 1,
  stdout: tap(
    point(
      false,
      witness.testName,
      failureDiagnostic("testCodeFailure", "Expected values to be strictly deep-equal:", [
        "  expected:",
        "    kind: 'runNotRegistered'",
        "  actual:",
        "    kind: 'receipt'",
      ]),
    ),
    { pass: 0, fail: 1 },
  ),
  stderr: "",
};
/** Reviewer B1 (a): the named case throws for another reason; the signal is only on stderr. */
const unrelatedErrorWithSignalOnStderr: CommandResult = {
  status: 1,
  stdout: tap(
    point(
      false,
      witness.testName,
      failureDiagnostic("testCodeFailure", "fixture setup failed to bind"),
    ),
    {
      pass: 0,
      fail: 1,
    },
  ),
  stderr: signalOnStderr,
};
/** Reviewer B1 (b): the named case is cancelled; the signal is only on stderr. */
const cancelledWithSignalOnStderr: CommandResult = {
  status: 1,
  stdout: tap(
    point(
      false,
      witness.testName,
      failureDiagnostic("cancelledByParent", "test did not finish before its parent"),
    ),
    { pass: 0, fail: 0, cancelled: 1 },
  ),
  stderr: signalOnStderr,
};
/** Reviewer B1 (c): a different case fails; the signal is only on stderr. */
const otherCaseFailedWithSignalOnStderr: CommandResult = {
  status: 1,
  stdout: tap(
    point(false, "Workerd refuses a third holder", failureDiagnostic("testCodeFailure", "boom")),
    { pass: 0, fail: 1 },
  ),
  stderr: signalOnStderr,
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

test("a case run is read from the named case's own TAP test point", () => {
  const verdict = (result: CommandResult) => classifyTapCase(result, witness.testName).verdict;
  assert.deepEqual(parseTapSummary(casePassed.stdout), { pass: 1, fail: 0, cancelled: 0 });
  assert.equal(parseTapSummary("no summary"), undefined);
  assert.equal(verdict(casePassed), "passed");
  const failed = classifyTapCase(caseFailedWithSignal, witness.testName);
  assert.equal(failed.verdict, "failed");
  assert.ok(
    failed.verdict === "failed" &&
      failed.assertion?.expectedText.includes(witness.expectedFailureSignal) === true &&
      failed.assertion.actualText.includes(witness.expectedActualSignal),
  );
  assert.equal(
    verdict({ status: 0, stdout: tap("", { pass: 0, fail: 0 }), stderr: "" }),
    "zero_match",
  );
  const twoCases = `${point(true, witness.testName, [])}\n${point(true, "another case", [])}`;
  assert.equal(
    verdict({ status: 0, stdout: tap(twoCases, { pass: 2, fail: 0 }), stderr: "" }),
    "multiple_matches",
  );
  const skipped = `${point(true, witness.testName, [])}\nok 2 - another case # SKIP test name does not match pattern`;
  assert.equal(
    verdict({ status: 0, stdout: tap(skipped, { pass: 1, fail: 0 }), stderr: "" }),
    "passed",
  );
  assert.equal(verdict({ status: 1, stdout: "crashed", stderr: "" }), "runner_error");
  // A summary on stderr alone is not the run's TAP report.
  assert.equal(verdict({ status: 0, stdout: "", stderr: casePassed.stdout }), "runner_error");
  assert.equal(verdict(unrelatedErrorWithSignalOnStderr), "failed");
  assert.equal(verdict(cancelledWithSignalOnStderr), "runner_error");
  assert.equal(verdict(otherCaseFailedWithSignalOnStderr), "runner_error");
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

/** The status of one removal whose rebuilt bundle answers `removedRun`, after a clean baseline. */
function removalStatus(context: TestContext, removedRun: CommandResult): string[] {
  const { workspace: scratch } = workspace(context, (source) =>
    source.includes("organization == 1") ? casePassed : removedRun,
  );
  const run = witnessWorkerdSites(scratch, [site()]);
  assert.equal(workerdExitCode(run), 1);
  return run.outcomes.map((outcome) => outcome.status);
}

// Reviewer B1: none of the next three is the named case's own expected assertion failure,
// although the expected signal is printed on stderr.
test("a named case that throws for another reason is not proven by a signal on stderr", (context) => {
  assert.deepEqual(removalStatus(context, unrelatedErrorWithSignalOnStderr), ["wrong_signal"]);
});

test("a cancelled named case is not proven by a signal on stderr", (context) => {
  assert.deepEqual(removalStatus(context, cancelledWithSignalOnStderr), ["runner_error"]);
});

test("a different failing case is not proven by a signal on stderr", (context) => {
  assert.deepEqual(removalStatus(context, otherCaseFailedWithSignalOnStderr), ["runner_error"]);
});

/**
 * One removal witnessed by `witness`: a clean baseline that passes, then the rebuilt bundle's
 * run `removedRun`, real Node TAP. Returns the site's status and the run's exit code.
 */
function realTapRemoval(
  context: TestContext,
  witness: WorkerdNodeWitness,
  removedRun: CommandResult,
): { statuses: string[]; exitCode: number } {
  const passed: CommandResult = {
    status: 0,
    stdout: tap(point(true, witness.testName, []), { pass: 1, fail: 0 }),
    stderr: "",
  };
  const { workspace: scratch } = workspace(context, (source) =>
    source.includes("organization == 1") ? passed : removedRun,
  );
  const run = witnessWorkerdSites(scratch, [site({ witness })]);
  return {
    statuses: run.outcomes.map((outcome) => outcome.status),
    exitCode: workerdExitCode(run),
  };
}

const guardManifest = loadGuardManifest(join(import.meta.dirname, "approval-guard-witnesses.json"));

/** The node witness the manifest gives one Workerd site. */
function manifestWitness(groupId: string, siteName: string): WorkerdNodeWitness {
  const found = selectWorkerdSites(guardManifest, { kind: "ids", ids: [groupId] }).find(
    (selected) => selected.site === siteName,
  );
  if (found === undefined || isNextestWorkerdWitness(found.witness))
    throw new Error(`${groupId} ${siteName} has no node Workerd witness`);
  return found.witness;
}

const g83 = manifestWitness("G83", "retire only an active run");
const g05 = manifestWitness("G05", "retired run refusal");
const g43Deadline = manifestWitness("G43", "decide deadline");

// Reviewer Round 2, B1: real Node 26 TAP. Only the intended assertion's own message proves a
// message witness; the same signal in an operand, Node's appended diff, a setup error or a
// stack frame does not.
test("real TAP: the intended assertion's message proves its witness", (context) => {
  assert.deepEqual(
    [g83.testName, g83.expectedFailureSignal, g83.expectedFailureIn],
    [nodeTapWitnessName, nodeTapWitnessSignal, "assertionMessage"],
  );
  assert.deepEqual(realTapRemoval(context, g83, genuineAssertionRed), {
    statuses: ["proven"],
    exitCode: 0,
  });
});

test("real TAP: a signal only in an unrelated assertion's operand and diff proves nothing", (context) => {
  assert.deepEqual(realTapRemoval(context, g83, signalOnlyInOperandRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

test("real TAP: a setup TypeError quoting the signal is not an assertion and proves nothing", (context) => {
  assert.deepEqual(realTapRemoval(context, g83, setupTypeErrorRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

test("real TAP: a signal only in a stack frame of an unrelated assert.fail proves nothing", (context) => {
  assert.deepEqual(realTapRemoval(context, g83, signalOnlyInStackRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

test("real TAP: a message-less comparison proves only a witness that names its operands", (context) => {
  assert.deepEqual(realTapRemoval(context, g43Deadline, messagelessDeepEqualRed), {
    statuses: ["proven"],
    exitCode: 0,
  });
  const asMessage = {
    ...g43Deadline,
    expectedFailureIn: "assertionMessage",
  } satisfies WorkerdNodeWitness;
  assert.deepEqual(realTapRemoval(context, asMessage, messagelessDeepEqualRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
  // An operand witness reads each value in its own field, never the diff or the stack.
  const operands = {
    ...g83,
    expectedFailureIn: "assertionOperands",
    expectedFailureSignal: "expected: 'fixture response: ready'",
    expectedActualSignal: "actual: 'fixture response: a retired run",
  } satisfies WorkerdNodeWitness;
  assert.deepEqual(realTapRemoval(context, operands, signalOnlyInOperandRed), {
    statuses: ["proven"],
    exitCode: 0,
  });
  assert.deepEqual(realTapRemoval(context, operands, signalOnlyInStackRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

// Reviewer Round 3, B1: G05's own manifest witness. The refusal it expects is not enough; the
// actual result must be the retired run's stop standing with a cancelled ending.
test("real TAP: G05 is proven by the retired run's stop standing", (context) => {
  assert.equal(g05.expectedFailureIn, "assertionOperands");
  assert.deepEqual(realTapRemoval(context, g05, g05StopStandsRed), {
    statuses: ["proven"],
    exitCode: 0,
  });
});

test("real TAP: G05 refused for another reason is not its counterexample", (context) => {
  assert.deepEqual(realTapRemoval(context, g05, g05WrongRefusalRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

test("real TAP: G05 with no stop result is not its counterexample", (context) => {
  assert.deepEqual(realTapRemoval(context, g05, g05NullRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
  // Each value is matched only in its own field: G05's two signals swapped prove nothing.
  if (g05.expectedFailureIn !== "assertionOperands") throw new Error("G05 names its operands");
  const swapped = {
    ...g05,
    expectedFailureSignal: g05.expectedActualSignal,
    expectedActualSignal: g05.expectedFailureSignal,
  };
  assert.deepEqual(realTapRemoval(context, swapped, g05StopStandsRed), {
    statuses: ["wrong_signal"],
    exitCode: 1,
  });
});

test("real TAP: a failed assertion's message is read through the reporter's quoting", () => {
  const assertionOf = (result: CommandResult, testName: string) => {
    const run = classifyTapCase(result, testName);
    return run.verdict === "failed" ? run.assertion : "not failed";
  };
  assert.deepEqual(assertionOf(doubleQuotedMessageRed, "apostrophe"), {
    message: "a foreign holder's request",
    expectedText: "",
    actualText: "",
  });
  assert.deepEqual(assertionOf(genuineAssertionRed, nodeTapWitnessName), {
    message: nodeTapWitnessSignal,
    expectedText: "  expected: false",
    actualText: "  actual: true",
  });
  assert.equal(assertionOf(setupTypeErrorRed, nodeTapWitnessName), undefined);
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
