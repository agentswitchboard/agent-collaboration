import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  classifyBaseline,
  classifyRemovalRun,
  nextestCommand,
  nextestTestIdentity,
  parseNextestRun,
} from "./approval-guard-nextest.ts";
import type { CommandResult } from "./process-command.ts";

/**
 * The reporter output of a real cargo-nextest 0.9.150 run: two fleet-engine unit tests, the
 * row-count guard removed so one fails, run with `--status-level pass --final-status-level
 * none --failure-output immediate --success-output immediate --color never`.
 */
const capturedSample = readFileSync(
  new URL("./approval-guard-nextest-sample.txt", import.meta.url),
  "utf8",
);

const failingIdentity = {
  binaryId: "fleet-engine",
  testName:
    "machine_event_engine::checked_attempts::tests::row_count::an_attempt_write_reporting_another_row_count_is_corrupt",
};
const passingIdentity = {
  binaryId: "fleet-engine",
  testName:
    "machine_event_engine::checked_attempts::tests::the_transactional_attempt_reads_and_writes_fit_the_central_schema",
};
const signal = "an attempt write that reported another row count was accepted";

/** The sample cut to its failing test alone, as the runner's exact filter reports it. */
function soleFailingRun(): string {
  const lines = capturedSample.split("\n");
  const passing = lines.findIndex((line) => line.includes("PASS ["));
  const failing = lines.findIndex((line) => line.includes("FAIL ["));
  return [...lines.slice(0, passing), ...lines.slice(failing)]
    .join("\n")
    .replace("Starting 2 tests", "Starting 1 test")
    .replace("(2/2)", "(1/1)")
    .replace(
      "2 tests run: 1 passed, 1 failed, 20 skipped",
      "1 test run: 0 passed, 1 failed, 21 skipped",
    );
}

test("the captured nextest report parses into each test's identity, result and own output", () => {
  // Act
  const run = parseNextestRun({ status: 100, stdout: "", stderr: capturedSample });

  // Assert
  assert.deepEqual(run.summary, { run: 2, passed: 1 });
  assert.deepEqual(
    run.tests.map((entry) => [entry.result, entry.passed, entry.identity]),
    [
      ["PASS", true, passingIdentity],
      ["FAIL", false, failingIdentity],
    ],
  );
  const [passing, failing] = run.tests;
  assert.ok(passing!.capturedOutput.some((line) => line.includes("test result: ok.")));
  assert.ok(!passing!.capturedOutput.some((line) => line.includes(signal)));
  assert.ok(failing!.capturedOutput.some((line) => line.includes(signal)));
  assert.ok(!failing!.capturedOutput.some((line) => line.includes("Summary [")));
  assert.ok(!failing!.capturedOutput.some((line) => line.includes("stderr ───")));
});

test("the runner selects exactly one test by binary id and full name and reports each failure once", () => {
  // Act
  const integration = nextestCommand({
    package: "fleet-approvals",
    testTarget: "integration",
    testSelector: "scope::x",
  });
  const unit = nextestTestIdentity({
    package: "fleet-engine",
    testTarget: "lib",
    testSelector: failingIdentity.testName,
  });

  // Assert
  assert.deepEqual(integration.slice(-3), [
    "--no-tests=fail",
    "-E",
    "binary_id(=fleet-approvals::integration) & test(=scope::x)",
  ]);
  const flags: readonly (readonly [string, string])[] = [
    ["--failure-output", "immediate"],
    ["--success-output", "never"],
    ["--final-status-level", "none"],
    ["--status-level", "pass"],
    ["--retries", "0"],
    ["--color", "never"],
  ];
  for (const [flag, value] of flags)
    assert.equal(integration[integration.indexOf(flag) + 1], value, flag);
  assert.ok(integration.includes("--no-fail-fast"));
  assert.deepEqual(unit, failingIdentity);
});

test("a sole failing test carrying the signal in its own failure output is caught", () => {
  // Arrange
  const result: CommandResult = { status: 100, stdout: "", stderr: soleFailingRun() };

  // Act
  const verdict = classifyRemovalRun(result, failingIdentity, signal);

  // Assert
  assert.equal(verdict.status, "caught");
  assert.match(verdict.excerpt, /^FAIL fleet-engine machine_event_engine::/);
  assert.match(verdict.excerpt, /another row count was accepted: Ok\(true\)/);
});

test("the signal outside the failed test's own output is wrong_signal", () => {
  // Arrange: the sole test fails with a connection reset; the signal appears in a compiler
  // warning on stdout, in the passing neighbour's text and after the summary.
  const failure = soleFailingRun().replace(`${signal}: Ok(true)`, "connection reset by peer");
  const result: CommandResult = {
    status: 100,
    stdout: `warning: unused variable\n  = note: ${signal}\n`,
    stderr: `   Compiling fleet-engine\n note: ${signal}\n${failure}\n${signal}\n`,
  };

  // Act
  const verdict = classifyRemovalRun(result, failingIdentity, signal);

  // Assert
  assert.equal(verdict.status, "wrong_signal");
  assert.match(verdict.excerpt, /connection reset by peer/);
});

test("a timeout or signal exit carrying the signal is a runner_error, never caught", () => {
  // Arrange: the sole test ends abnormally, while its captured output still holds the signal.
  const abnormal = (result: string) =>
    soleFailingRun().replace("        FAIL [", `        ${result} [`);
  const outcomes = ["TIMEOUT", "SIGABRT", "SIGSEGV", "SIGKILL", "LEAK-FAIL"];

  // Act
  const verdicts = outcomes.map((result) => ({
    result,
    verdict: classifyRemovalRun(
      { status: 100, stdout: "", stderr: abnormal(result) },
      failingIdentity,
      signal,
    ),
  }));

  // Assert
  for (const { result, verdict } of verdicts) {
    assert.equal(verdict.status, "runner_error", result);
    assert.match(verdict.excerpt, new RegExp(`ended ${result}, not an ordinary FAIL`));
    assert.match(verdict.excerpt, /another row count was accepted/);
  }
});

test("a run reporting two tests is multiple_matches at baseline and after removal", () => {
  // Arrange
  const twoPassing = capturedSample
    .replace("FAIL [", "PASS [")
    .replace("1 passed, 1 failed", "2 passed");
  const twoFailing = capturedSample
    .replace("PASS [", "FAIL [")
    .replace("1 passed, 1 failed", "0 passed, 2 failed");

  // Act
  const baseline = classifyBaseline({ status: 0, stdout: "", stderr: twoPassing }, failingIdentity);
  const removal = classifyRemovalRun(
    { status: 100, stdout: "", stderr: twoFailing },
    failingIdentity,
    signal,
  );
  const mixed = classifyRemovalRun(
    { status: 100, stdout: "", stderr: capturedSample },
    failingIdentity,
    signal,
  );

  // Assert
  assert.equal(baseline.status, "multiple_matches");
  assert.equal(removal.status, "multiple_matches");
  assert.equal(mixed.status, "multiple_matches");
  assert.match(baseline.excerpt, /2 tests ran; the witness names one/);
});

test("a baseline passes only when exactly the named test ran and passed", () => {
  // Arrange
  const sole = soleFailingRun();
  const passing = sole
    .replace("FAIL [", "PASS [")
    .replace("0 passed, 1 failed", "1 passed")
    .replace(/ {2}stdout ───[\s\S]*?(?=─{12})/, "");
  const otherTest = { ...failingIdentity, testName: "machine_event_engine::other" };

  // Act
  const verdicts = [
    classifyBaseline({ status: 0, stdout: "", stderr: passing }, failingIdentity),
    classifyBaseline({ status: 100, stdout: "", stderr: sole }, failingIdentity),
    classifyBaseline({ status: 0, stdout: "", stderr: passing }, otherTest),
    classifyBaseline({ status: 4, stdout: "", stderr: "error: no tests to run\n" }, otherTest),
    classifyBaseline({ status: 0, stdout: "", stderr: "finished\n" }, otherTest),
  ];

  // Assert
  assert.deepEqual(
    verdicts.map((verdict) => verdict.status),
    ["passed", "baseline_failed", "runner_error", "zero_match", "runner_error"],
  );
  assert.match(verdicts[2]!.excerpt, /not fleet-engine machine_event_engine::other/);
});
