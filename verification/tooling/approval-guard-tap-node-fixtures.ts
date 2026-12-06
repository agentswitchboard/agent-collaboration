import type { CommandResult } from "./process-command.ts";

/**
 * Real `node --test --test-reporter=tap` reports, captured from Node 26.11.1 running one
 * `node:test` case each. Only the temporary directory in `location` and `stack` is shortened
 * to `/fixture`; every other byte, including the summary, is what Node wrote to stdout. Each
 * run exited 1.
 *
 * The case is named for G83's Workerd witness, and the wrong-red cases carry G83's expected
 * signal where a witness must not read it (the Round 2 review's counterexamples).
 */

export const nodeTapWitnessName =
  "Workerd never retires a run again when its read reports it active";
export const nodeTapWitnessSignal = "a retired run was retired again";

function failedRun(stdout: string): CommandResult {
  return { status: 1, stdout, stderr: "" };
}

/** Node prints an empty line inside a `|-` block as the block's four-space indent. */
const blockBlank = "    ";

const summary = `1..1
# tests 1
# suites 0
# pass 0
# fail 1
# cancelled 0
# skipped 0
# todo 0
`;

/** `assert.equal(true, false, signal)`: the intended assertion, failing with its message. */
export const genuineAssertionRed = failedRun(`TAP version 13
# Subtest: Workerd never retires a run again when its read reports it active
not ok 1 - Workerd never retires a run again when its read reports it active
  ---
  duration_ms: 1.323208
  type: 'test'
  location: '/fixture/a-genuine.test.ts:6:1'
  failureType: 'testCodeFailure'
  error: |-
    a retired run was retired again
${blockBlank}
    true !== false
${blockBlank}
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  expected: false
  actual: true
  operator: 'strictEqual'
  stack: |-
    TestContext.<anonymous> (file:///fixture/a-genuine.test.ts:7:10)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 174.549042
`);

/**
 * An unrelated `assert.equal(response, "fixture response: ready", "unrelated fixture
 * response")`: the signal is only in the actual operand and Node's appended diff.
 */
export const signalOnlyInOperandRed = failedRun(`TAP version 13
# Subtest: Workerd never retires a run again when its read reports it active
not ok 1 - Workerd never retires a run again when its read reports it active
  ---
  duration_ms: 0.640959
  type: 'test'
  location: '/fixture/b-operand.test.ts:6:1'
  failureType: 'testCodeFailure'
  error: |-
    unrelated fixture response
    + actual - expected
${blockBlank}
    + 'fixture response: a retired run was retired again'
    - 'fixture response: ready'
                         ^
${blockBlank}
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  expected: 'fixture response: ready'
  actual: 'fixture response: a retired run was retired again'
  operator: 'strictEqual'
  stack: |-
    TestContext.<anonymous> (file:///fixture/b-operand.test.ts:7:10)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 68.228375
`);

/**
 * `throw new TypeError(signal)` in setup: `testCodeFailure` with `ERR_TEST_FAILURE`, its
 * message exactly the signal, so only the assertion code tells it apart.
 */
export const setupTypeErrorRed = failedRun(`TAP version 13
# Subtest: Workerd never retires a run again when its read reports it active
not ok 1 - Workerd never retires a run again when its read reports it active
  ---
  duration_ms: 0.24775
  type: 'test'
  location: '/fixture/c-setup.test.ts:5:1'
  failureType: 'testCodeFailure'
  error: 'a retired run was retired again'
  code: 'ERR_TEST_FAILURE'
  name: 'TypeError'
  stack: |-
    TestContext.<anonymous> (file:///fixture/c-setup.test.ts:6:9)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 58.840333
`);

/**
 * An unrelated `assert.fail("unrelated fixture assertion")` inside a function named with the
 * signal: `ERR_ASSERTION`, with the signal only in a stack frame.
 */
export const signalOnlyInStackRed = failedRun(`TAP version 13
# Subtest: Workerd never retires a run again when its read reports it active
not ok 1 - Workerd never retires a run again when its read reports it active
  ---
  duration_ms: 0.455542
  type: 'test'
  location: '/fixture/d-stack.test.ts:12:1'
  failureType: 'testCodeFailure'
  error: 'unrelated fixture assertion'
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  operator: 'fail'
  stack: |-
    a retired run was retired again (file:///fixture/d-stack.test.ts:8:12)
    TestContext.<anonymous> (file:///fixture/d-stack.test.ts:13:18)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 67.911
`);

/**
 * A message-less `deepStrictEqual` in G43 "decide deadline"'s case, named by its operands:
 * expected `tooLate`, actual a `savedDecision`.
 */
export const messagelessDeepEqualRed = failedRun(`TAP version 13
# Subtest: Workerd touches approval after its deadline and before its projected alarm mark
not ok 1 - Workerd touches approval after its deadline and before its projected alarm mark
  ---
  duration_ms: 0.975875
  type: 'test'
  location: '/fixture/e-no-message.test.ts:4:1'
  failureType: 'testCodeFailure'
  error: |-
    Expected values to be strictly deep-equal:
    + actual - expected
${blockBlank}
      {
    +   answer: {
    +     kind: 'approval'
    +   },
    +   kind: 'savedDecision'
    -   kind: 'tooLate'
      }
${blockBlank}
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  expected:
    kind: 'tooLate'
  actual:
    answer:
      kind: 'approval'
    kind: 'savedDecision'
  operator: 'deepStrictEqual'
  stack: |-
    TestContext.<anonymous> (file:///fixture/e-no-message.test.ts:5:10)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 69.779541
`);

/**
 * `assert.fail("a foreign holder's request")`: a one-line message holding an apostrophe,
 * which Node's reporter quotes with double quotes. This point is the first of a three-case
 * capture; its summary is given here for one case.
 */
export const doubleQuotedMessageRed = failedRun(`TAP version 13
# Subtest: apostrophe
not ok 1 - apostrophe
  ---
  duration_ms: 0.484167
  type: 'test'
  location: '/fixture/f-quoting.test.ts:4:1'
  failureType: 'testCodeFailure'
  error: "a foreign holder's request"
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  operator: 'fail'
  stack: |-
    TestContext.<anonymous> (file:///fixture/f-quoting.test.ts:5:10)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms 72.479083
`);

/**
 * G05's comparison (`workerd-approval-run-replacement.ts`): a stop by the retired run must
 * be refused `authorityRefused`/`runRetired`. The three actual results the Round 3 review
 * put through it: the removal's own counterexample, a refusal for another reason, and no
 * stop result at all.
 */
function g05Red(fixture: string, durationMs: string, actual: string, diff: string): string {
  return `TAP version 13
# Subtest: Workerd approval endings and a run replacement roll back after every guarded write
not ok 1 - Workerd approval endings and a run replacement roll back after every guarded write
  ---
  duration_ms: ${durationMs}
  type: 'test'
  location: '/fixture/${fixture}.test.ts:4:1'
  failureType: 'testCodeFailure'
  error: |-
    Expected values to be strictly deep-equal:
    + actual - expected
${blockBlank}
${diff}
${blockBlank}
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  expected:
    kind: 'authorityRefused'
    refusal:
      kind: 'runRetired'
${actual}
  operator: 'deepStrictEqual'
  stack: |-`;
}

function g05Stack(fixture: string, line: number, durationMs: string): string {
  return `
    TestContext.<anonymous> (file:///fixture/${fixture}.test.ts:${line}:10)
    Test.runInAsyncScope (node:async_hooks:226:14)
    Test.run (node:internal/test_runner/test:1402:25)
    Test.start (node:internal/test_runner/test:1262:17)
    startSubtestAfterBootstrap (node:internal/test_runner/harness:387:17)
  ...
${summary}# duration_ms ${durationMs}
`;
}

/** The removal's counterexample: the retired run's stop stands, cancelling the request. */
export const g05StopStandsRed = failedRun(
  g05Red(
    "g05-stands",
    "0.954042",
    `  actual:
    ending:
      kind: 'cancelled'
      reason:
        kind: 'requesterGone'
    kind: 'stands'`,
    `      {
    +   ending: {
    +     kind: 'cancelled',
    +     reason: {
    +       kind: 'requesterGone'
    +     }
    -   kind: 'authorityRefused',
    -   refusal: {
    -     kind: 'runRetired'
        },
    +   kind: 'stands'
      }`,
  ) + g05Stack("g05-stands", 9, "64.177125"),
);

/** Still refused, for another reason: `runNotRegistered`. */
export const g05WrongRefusalRed = failedRun(
  g05Red(
    "g05-wrong-refusal",
    "0.912916",
    `  actual:
    kind: 'authorityRefused'
    refusal:
      kind: 'runNotRegistered'`,
    `      {
        kind: 'authorityRefused',
        refusal: {
    +     kind: 'runNotRegistered'
    -     kind: 'runRetired'
        }
      }`,
  ) + g05Stack("g05-wrong-refusal", 6, "66.218959"),
);

/** No stop result at all: `null`. */
export const g05NullRed = failedRun(
  g05Red(
    "g05-null",
    "0.755416",
    "  actual: ~",
    `    + null
    - {
    -   kind: 'authorityRefused',
    -   refusal: {
    -     kind: 'runRetired'
    -   }
    - }`,
  ) + g05Stack("g05-null", 5, "66.059042"),
);
