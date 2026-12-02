import type { CommandResult } from "./process-command.ts";

/**
 * How one guard witness's nextest run is built and read.
 *
 * A witness names one test: its package, its test target and its exact name. The run must
 * report exactly that one test, and the expected counterexample must appear in the output
 * nextest captured for that test's failure, never elsewhere in the run.
 */

/** The test a removal names, in the form nextest reports it: `<binary id> <test name>`. */
export interface NextestTestIdentity {
  /** `<package>` for unit tests, `<package>::<integration target>` otherwise. */
  readonly binaryId: string;
  readonly testName: string;
}

export interface NextestSelection {
  readonly package: string;
  /** `lib` selects the package's unit tests; any other value names an integration target. */
  readonly testTarget: string;
  readonly testSelector: string;
}

export function nextestTestIdentity(selection: NextestSelection): NextestTestIdentity {
  return {
    binaryId:
      selection.testTarget === "lib"
        ? selection.package
        : `${selection.package}::${selection.testTarget}`,
    testName: selection.testSelector,
  };
}

export function describeTestIdentity(identity: NextestTestIdentity): string {
  return `${identity.binaryId} ${identity.testName}`;
}

/**
 * Runs the selection's whole test target. Each finished test gets one result line, a failed
 * test's captured output follows its result line once, and nothing is repeated at the end.
 */
export function nextestTargetCommand(selection: NextestSelection): string[] {
  const target = selection.testTarget === "lib" ? ["--lib"] : ["--test", selection.testTarget];
  return [
    "cargo",
    "nextest",
    "run",
    "-p",
    selection.package,
    ...target,
    "--no-fail-fast",
    "--retries",
    "0",
    "--color",
    "never",
    "--status-level",
    "pass",
    "--final-status-level",
    "none",
    "--success-output",
    "never",
    "--failure-output",
    "immediate",
  ];
}

/** Runs exactly the named test: its binary id and its full name, and fails on no match. */
export function nextestCommand(selection: NextestSelection): string[] {
  const identity = nextestTestIdentity(selection);
  return [
    ...nextestTargetCommand(selection),
    "--no-tests=fail",
    "-E",
    `binary_id(=${identity.binaryId}) & test(=${identity.testName})`,
  ];
}

/** One test nextest finished, with the output it captured when the test failed. */
export interface NextestTestResult {
  readonly identity: NextestTestIdentity;
  /** The result word nextest printed: `PASS`, `FAIL`, `SIGABRT`, `TIMEOUT` and so on. */
  readonly result: string;
  readonly passed: boolean;
  /** The lines of the test's captured `stdout`/`stderr` sections, headers excluded. */
  readonly capturedOutput: readonly string[];
}

export interface NextestRun {
  readonly summary: { readonly run: number; readonly passed: number } | undefined;
  readonly tests: readonly NextestTestResult[];
}

// `        FAIL [   0.089s] (2/2) fleet-engine machine_event_engine::checked_attempts::tests::x`
const resultLinePattern =
  /^\s*([A-Z][A-Z0-9-]*(?: [A-Z0-9-]+)*)\s+\[[^\]]*\]\s+(?:\(\s*\d+\/\d+\)\s+)?(\S+)\s+(\S+)\s*$/;
// `     Summary [   0.091s] 2 tests run: 1 passed, 1 failed, 20 skipped`
const summaryPattern = /^\s*Summary \[[^\]]*\]\s+(\d+) tests? run: (\d+) passed/;
// `  stdout ───` and `  stderr ───` open the sections of a test's captured output.
const capturedSectionPattern = /^\s*(?:stdout|stderr) ─+\s*$/;
// A rule of box-drawing characters closes the last test's output before the summary.
const separatorPattern = /^\s*─{4,}\s*$/;

const passingResults: ReadonlySet<string> = new Set(["PASS", "LEAK"]);
/** Progress lines that report no finished test. */
const progressResults: ReadonlySet<string> = new Set(["SLOW", "SKIP", "START"]);

/** The stream nextest reported in: the one carrying its summary line. */
function reporterStream(result: CommandResult): string {
  const streams = [result.stderr, result.stdout];
  return (
    streams.find((stream) => stream.split("\n").some((line) => summaryPattern.test(line))) ??
    `${result.stdout}\n${result.stderr}`
  );
}

function capturedSections(block: readonly string[]): string[] {
  const captured: string[] = [];
  let inSection = false;
  for (const line of block) {
    if (capturedSectionPattern.test(line)) inSection = true;
    else if (inSection) captured.push(line);
  }
  return captured;
}

/** Reads every finished test, its captured output and the run summary from nextest's report. */
export function parseNextestRun(result: CommandResult): NextestRun {
  const lines = reporterStream(result).split("\n");
  const tests: NextestTestResult[] = [];
  let summary: NextestRun["summary"];
  let open: { identity: NextestTestIdentity; result: string; block: string[] } | undefined;
  const close = () => {
    if (open === undefined) return;
    tests.push({
      identity: open.identity,
      result: open.result,
      passed: passingResults.has(open.result),
      capturedOutput: capturedSections(open.block),
    });
    open = undefined;
  };
  for (const line of lines) {
    const summaryMatch = summaryPattern.exec(line);
    const resultMatch = resultLinePattern.exec(line);
    if (summaryMatch !== null) {
      close();
      summary = { run: Number(summaryMatch[1]), passed: Number(summaryMatch[2]) };
    } else if (separatorPattern.test(line)) {
      close();
    } else if (resultMatch !== null && !progressResults.has(resultMatch[1]!)) {
      close();
      open = {
        identity: { binaryId: resultMatch[2]!, testName: resultMatch[3]! },
        result: resultMatch[1]!,
        block: [],
      };
    } else {
      open?.block.push(line);
    }
  }
  close();
  return { summary, tests };
}

function sameIdentity(left: NextestTestIdentity, right: NextestTestIdentity): boolean {
  return left.binaryId === right.binaryId && left.testName === right.testName;
}

export function isCompileFailure(result: CommandResult): boolean {
  return (
    result.status === 101 || /error: could not compile/.test(`${result.stdout}\n${result.stderr}`)
  );
}

function isZeroMatch(result: CommandResult, run: NextestRun): boolean {
  return (
    result.status === 4 ||
    /no tests to run/.test(`${result.stdout}\n${result.stderr}`) ||
    run.summary?.run === 0
  );
}

/** What a run that should hold exactly one test shows before its outcome is read. */
export type RunShapeStatus = "compile_error" | "zero_match" | "multiple_matches" | "runner_error";

export interface RunVerdict<Status extends string> {
  readonly status: Status;
  readonly excerpt: string;
}

const excerptLineLimit = 300;

export function clip(line: string): string {
  return line.length > excerptLineLimit ? `${line.slice(0, excerptLineLimit)}…` : line;
}

function tail(text: string, count = 12): string {
  return text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .slice(-count)
    .map(clip)
    .join("\n");
}

/**
 * Checks the run reported exactly the named test and nothing else.
 *
 * Returns the one test's result, or why the run cannot be read as that test's outcome.
 */
function soleTest(
  result: CommandResult,
  identity: NextestTestIdentity,
): NextestTestResult | RunVerdict<RunShapeStatus> {
  const output = `${result.stdout}\n${result.stderr}`;
  if (isCompileFailure(result)) return { status: "compile_error", excerpt: tail(output) };
  const run = parseNextestRun(result);
  if (isZeroMatch(result, run)) return { status: "zero_match", excerpt: tail(output) };
  if ((run.summary?.run ?? 0) > 1 || run.tests.length > 1) {
    const names = run.tests.map((test) => describeTestIdentity(test.identity)).join("\n");
    return {
      status: "multiple_matches",
      excerpt: `${run.summary?.run ?? run.tests.length} tests ran; the witness names one:\n${names}`,
    };
  }
  const [test] = run.tests;
  if (run.summary === undefined || test === undefined)
    return { status: "runner_error", excerpt: `nextest reported no result\n${tail(output)}` };
  if (!sameIdentity(test.identity, identity))
    return {
      status: "runner_error",
      excerpt: `nextest ran ${describeTestIdentity(test.identity)}, not ${describeTestIdentity(identity)}`,
    };
  return test;
}

function isVerdict<Status extends string>(
  value: NextestTestResult | RunVerdict<Status>,
): value is RunVerdict<Status> {
  return "status" in value;
}

export type BaselineStatus = "passed" | RunShapeStatus | "baseline_failed";

/** The unmodified run must pass exactly the named test: one test run, one passed. */
export function classifyBaseline(
  result: CommandResult,
  identity: NextestTestIdentity,
): RunVerdict<BaselineStatus> {
  const test = soleTest(result, identity);
  if (isVerdict(test)) return test;
  const { summary } = parseNextestRun(result);
  const excerpt = `${test.result} ${describeTestIdentity(test.identity)}`;
  if (result.status === 0 && test.passed && summary?.run === 1 && summary.passed === 1)
    return { status: "passed", excerpt };
  return {
    status: "baseline_failed",
    excerpt: [excerpt, ...test.capturedOutput.slice(-12).map(clip)].join("\n"),
  };
}

export type RemovalRunStatus = "caught" | RunShapeStatus | "failed_to_catch" | "wrong_signal";

/** Lines around the signal inside the failed test's captured output, or its last lines. */
function failureExcerpt(test: NextestTestResult, signal: string): string {
  const output = test.capturedOutput.filter((line) => line.trim() !== "");
  const at = output.findIndex((line) => line.includes(signal));
  const chosen = at === -1 ? output.slice(-12) : output.slice(Math.max(0, at - 2), at + 3);
  return [`${test.result} ${describeTestIdentity(test.identity)}`, ...chosen.map(clip)].join("\n");
}

/**
 * The only result word a witness can prove with: the test ran to its own assertion failure.
 * A timeout, a signal (`SIGABRT`, `SIGSEGV`, `SIGKILL`, ...), an abort, a leak or any other
 * abnormal outcome says the test did not reach its assertion, whatever its output contains.
 */
const ordinaryFailure = "FAIL";

/**
 * The run with one guard removed must fail exactly the named test with an ordinary failure,
 * and the expected counterexample must appear in the output nextest captured for it.
 */
export function classifyRemovalRun(
  result: CommandResult,
  identity: NextestTestIdentity,
  expectedSignal: string,
): RunVerdict<RemovalRunStatus> {
  const test = soleTest(result, identity);
  if (isVerdict(test)) return test;
  const { summary } = parseNextestRun(result);
  const excerpt = failureExcerpt(test, expectedSignal);
  if (result.status === 0 && test.passed && summary?.run === 1 && summary.passed === 1)
    return { status: "failed_to_catch", excerpt };
  if (result.status !== 100 || test.passed || summary?.run !== 1 || summary.passed !== 0)
    return { status: "runner_error", excerpt: `exit ${result.status}\n${excerpt}` };
  if (test.result !== ordinaryFailure)
    return {
      status: "runner_error",
      excerpt: `the test ended ${test.result}, not an ordinary ${ordinaryFailure}\n${excerpt}`,
    };
  const caught = test.capturedOutput.some((line) => line.includes(expectedSignal));
  return { status: caught ? "caught" : "wrong_signal", excerpt };
}
