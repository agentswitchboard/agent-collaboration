import type { CommandResult } from "./process-command.ts";

/**
 * How one Workerd node witness run is read from its `node --test` TAP report.
 *
 * A witness names one top-level case. The run must report exactly that case and nothing
 * else. A removal is caught only when that case fails in its own test code
 * (`failureType: 'testCodeFailure'`), so a cancellation, a hook or file-level error, or a
 * different case failing is never read as the witness's failure. The expected counterexample
 * is matched only inside that case's YAML failure diagnostic. The reporter writes TAP to
 * stdout; stderr is never read as test output.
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

/** How one run of one named case ended. */
export type TapCaseRun =
  | { readonly verdict: "passed"; readonly excerpt: string }
  | { readonly verdict: "failed"; readonly diagnostic: string; readonly excerpt: string }
  | {
      readonly verdict: "zero_match" | "multiple_matches" | "runner_error";
      readonly excerpt: string;
    };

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
 * either passed cleanly or failed in its own test code with a complete diagnostic.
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
  const diagnostic = point.diagnostic.join("\n");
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
  const failureType = /^\s*failureType: '([^']*)'$/m.exec(diagnostic)?.[1];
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
  return { verdict: "failed", diagnostic, excerpt };
}
