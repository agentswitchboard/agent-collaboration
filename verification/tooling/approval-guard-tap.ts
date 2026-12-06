import type { CommandResult } from "./process-command.ts";

/**
 * How one Workerd node witness run is read from its `node --test` TAP report.
 *
 * A witness names one top-level case. The run must report exactly that case and nothing
 * else. A removal is caught only when that case fails in its own test code
 * (`failureType: 'testCodeFailure'`), so a cancellation, a hook or file-level error, or a
 * different case failing is never read as the witness's failure. Of that failure only an
 * assertion (`code: 'ERR_ASSERTION'`) can carry the expected counterexample, and only in its
 * own message or its expected and actual operands; a thrown setup error and the stack never
 * do. The reporter writes TAP to stdout; stderr is never read as test output.
 */

/** The counts a `node --test` TAP report ends with. */
export interface TapSummary {
  readonly pass: number;
  readonly fail: number;
  readonly cancelled: number;
}

export function parseTapSummary(output: string): TapSummary | undefined {
  const count = (name: string): number | undefined => {
    const match = new RegExp(`^# ${name} (\\d+)$`, "m").exec(output);
    return match?.[1] === undefined ? undefined : Number(match[1]);
  };
  const pass = count("pass");
  const fail = count("fail");
  const cancelled = count("cancelled");
  if (pass === undefined || fail === undefined || cancelled === undefined) return undefined;
  return { pass, fail, cancelled };
}

/** One top-level TAP test point and its YAML diagnostic lines. */
export interface TapTestPoint {
  readonly ok: boolean;
  readonly name: string;
  /** `SKIP` or `TODO` when the point carries that directive. */
  readonly directive: string | undefined;
  readonly diagnostic: readonly string[];
  /** Whether the diagnostic block, when present, was closed by its `...` line. */
  readonly complete: boolean;
}

// `not ok 1 - name` or `ok 2 - name # SKIP reason`, unindented: a top-level point.
const testPointPattern = /^(not ok|ok) \d+ - (.*?)(?: # (SKIP|TODO)\b.*)?$/;
const diagnosticStart = "  ---";
const diagnosticEnd = "  ...";

/** TAP escapes `#` and `\` in test names. */
function unescapeName(name: string): string {
  return name.replace(/\\([\\#])/g, "$1");
}

/** Every top-level test point in report order, each with its own diagnostic block. */
export function parseTapTestPoints(output: string): TapTestPoint[] {
  const lines = output.split("\n");
  const points: TapTestPoint[] = [];
  for (let index = 0; index < lines.length; index++) {
    const match = testPointPattern.exec(lines[index] ?? "");
    if (match === null) continue;
    const diagnostic: string[] = [];
    let complete = true;
    if (lines[index + 1] === diagnosticStart) {
      let at = index + 2;
      while (at < lines.length && lines[at] !== diagnosticEnd) diagnostic.push(lines[at++] ?? "");
      complete = at < lines.length;
      index = at;
    }
    points.push({
      ok: match[1] === "ok",
      name: unescapeName(match[2] ?? ""),
      directive: match[3],
      diagnostic,
      complete,
    });
  }
  return points;
}

/**
 * The parts of a failed `node:assert` assertion a witness may name. Node's TAP reporter
 * prints the AssertionError's `error` (its message), `code`, `expected`, `actual`,
 * `operator` and `stack` as top-level YAML fields of the case's diagnostic.
 */
export interface TapAssertionFailure {
  /**
   * The assertion's own message: the first line of `error`. A custom message comes first;
   * Node appends its comparison (`true !== false`, or a `+ actual - expected` diff) only on
   * the lines after it, so those never reach this line.
   */
  readonly message: string;
  /** The `expected:` field's YAML lines exactly as printed, joined by newlines. */
  readonly expectedText: string;
  /** The `actual:` field's YAML lines exactly as printed, joined by newlines. */
  readonly actualText: string;
}

/** How one run of one named case ended. */
export type TapCaseRun =
  | { readonly verdict: "passed"; readonly excerpt: string }
  | {
      readonly verdict: "failed";
      /** Present only when the case failed on an assertion (`ERR_ASSERTION`). */
      readonly assertion: TapAssertionFailure | undefined;
      readonly excerpt: string;
    }
  | {
      readonly verdict: "zero_match" | "multiple_matches" | "runner_error";
      readonly excerpt: string;
    };

/** How a witness recognises its own failed assertion (a manifest node witness's fields). */
export type ExpectedAssertionFailure =
  | {
      readonly expectedFailureIn: "assertionMessage";
      readonly expectedFailureSignal: string;
    }
  | {
      readonly expectedFailureIn: "assertionOperands";
      readonly expectedFailureSignal: string;
      readonly expectedActualSignal: string;
    };

/**
 * Whether the failed assertion is the witness's: its message begins with the signal, or for
 * an assertion named by its values, its `expected:` field holds the expected signal and its
 * `actual:` field, separately, holds the actual signal.
 */
export function assertionShowsCounterexample(
  assertion: TapAssertionFailure,
  expected: ExpectedAssertionFailure,
): boolean {
  switch (expected.expectedFailureIn) {
    case "assertionMessage":
      return assertion.message.startsWith(expected.expectedFailureSignal);
    case "assertionOperands":
      return (
        assertion.expectedText.includes(expected.expectedFailureSignal) &&
        assertion.actualText.includes(expected.expectedActualSignal)
      );
  }
}

// A top-level diagnostic field: `  key: value` or `  key:` opening an indented block.
const diagnosticFieldPattern = /^ {2}([A-Za-z_]+):(?: (.*))?$/;

/** Each top-level YAML field of a diagnostic, with its own line and its indented lines. */
function diagnosticFields(diagnostic: readonly string[]): Map<string, string[]> {
  const fields = new Map<string, string[]>();
  let current: string[] | undefined;
  for (const line of diagnostic) {
    const field = diagnosticFieldPattern.exec(line);
    if (field?.[1] !== undefined) {
      current = [line];
      fields.set(field[1], current);
    } else current?.push(line);
  }
  return fields;
}

/** The escapes `util.inspect` writes in a quoted string. */
function unescapeInspected(text: string): string {
  return text.replace(/\\(x[0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|.)/g, (_, escape: string) => {
    if (escape.length > 1) return String.fromCharCode(Number.parseInt(escape.slice(1), 16));
    return { n: "\n", t: "\t", r: "\r", b: "\b", f: "\f", v: "\v", "0": "\0" }[escape] ?? escape;
  });
}

/**
 * A field's string value. Node prints a multi-line string as a `|-` block indented two more
 * spaces, and a one-line string as `util.inspect` quotes it (`'…'`, `"…"` or `` `…` ``).
 */
function stringFieldValue(lines: readonly string[] | undefined): string | undefined {
  const [first, ...rest] = lines ?? [];
  const value = first === undefined ? undefined : diagnosticFieldPattern.exec(first)?.[2];
  if (value === undefined) return undefined;
  if (value === "|-") return rest.map((line) => line.replace(/^ {4}/, "")).join("\n");
  const quoted = /^(['"`])(.*)\1$/.exec(value);
  return quoted?.[2] === undefined ? value : unescapeInspected(quoted[2]);
}

/** The assertion that failed the case, or `undefined` when the failure was not an assertion. */
function assertionFailure(diagnostic: readonly string[]): TapAssertionFailure | undefined {
  const fields = diagnosticFields(diagnostic);
  if (stringFieldValue(fields.get("code")) !== "ERR_ASSERTION") return undefined;
  const error = stringFieldValue(fields.get("error"));
  if (error === undefined) return undefined;
  return {
    message: error.split("\n")[0] ?? "",
    expectedText: (fields.get("expected") ?? []).join("\n"),
    actualText: (fields.get("actual") ?? []).join("\n"),
  };
}

/** The only failure type a witness can prove with: the case failed in its own test code. */
const caseCodeFailure = "testCodeFailure";
const excerptLineLimit = 30;

function tail(text: string): string {
  return text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .slice(-12)
    .join("\n");
}

/**
 * Reads the run of the case named `testName`: exactly that one top-level case ran, and it
 * either passed cleanly or failed in its own test code with a complete diagnostic. A failure
 * carries its assertion only when an assertion failed it.
 */
export function classifyTapCase(result: CommandResult, testName: string): TapCaseRun {
  const summary = parseTapSummary(result.stdout);
  if (summary === undefined)
    return {
      verdict: "runner_error",
      excerpt: `no TAP summary on stdout\n${tail(`${result.stdout}\n${result.stderr}`)}`,
    };
  const ran = parseTapTestPoints(result.stdout).filter((point) => point.directive === undefined);
  const [point, ...others] = ran;
  if (point === undefined) return { verdict: "zero_match", excerpt: tail(result.stdout) };
  if (others.length > 0)
    return {
      verdict: "multiple_matches",
      excerpt: `${ran.length} cases ran; the witness names one:\n${ran.map((each) => each.name).join("\n")}`,
    };
  if (point.name !== testName)
    return { verdict: "runner_error", excerpt: `ran "${point.name}", not "${testName}"` };
  const excerpt = [
    `${point.ok ? "ok" : "not ok"} - ${point.name}`,
    ...point.diagnostic.slice(0, excerptLineLimit),
  ].join("\n");
  if (point.ok)
    return result.status === 0 &&
      summary.pass === 1 &&
      summary.fail === 0 &&
      summary.cancelled === 0
      ? { verdict: "passed", excerpt }
      : { verdict: "runner_error", excerpt: `exit ${result.status}, ${JSON.stringify(summary)}` };
  const failureType = stringFieldValue(diagnosticFields(point.diagnostic).get("failureType"));
  if (
    failureType !== caseCodeFailure ||
    !point.complete ||
    result.status === 0 ||
    summary.pass !== 0 ||
    summary.fail !== 1 ||
    summary.cancelled !== 0
  )
    return {
      verdict: "runner_error",
      excerpt: `the case ended ${failureType ?? "without a failure type"}, not ${caseCodeFailure}\n${excerpt}`,
    };
  return { verdict: "failed", assertion: assertionFailure(point.diagnostic), excerpt };
}
