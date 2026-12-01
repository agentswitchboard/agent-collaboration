import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { CommandResult, CommandRunner } from "./process-command.ts";
import {
  isSealedSite,
  type GuardGroup,
  type GuardRemoval,
  type SealedSite,
} from "./approval-guard-manifest.ts";

/**
 * What one guard removal showed.
 *
 * - `proven`: the source compiled, the named test ran and failed with the expected signal.
 * - `sealed_by_invariant`: a sealed site whose anchor still occurs exactly once; it was not
 *   removed, and it is never counted as proven.
 * - `failed_to_catch`: the guard was removed and the named test still passed.
 * - `wrong_signal`: the named test failed, but not with the expected counterexample.
 * - `compile_error`: the mutation (or the unmodified baseline) did not build.
 * - `zero_match`: the selector matched no test.
 * - `anchor_error`: the anchor did not occur exactly once, or its file is missing.
 * - `baseline_failed`: the named test does not pass on unmodified source.
 * - `runner_error`: nextest ended in a way none of the above explains.
 */
export type WitnessStatus =
  | "proven"
  | "sealed_by_invariant"
  | "failed_to_catch"
  | "wrong_signal"
  | "compile_error"
  | "zero_match"
  | "anchor_error"
  | "baseline_failed"
  | "runner_error";

/** Most severe first; a group reports the most severe status among its removals. */
export const witnessStatusSeverity: readonly WitnessStatus[] = [
  "anchor_error",
  "compile_error",
  "zero_match",
  "baseline_failed",
  "runner_error",
  "wrong_signal",
  "failed_to_catch",
  "sealed_by_invariant",
  "proven",
];

/** The statuses a passing run may contain; every other status fails the run. */
export const settledStatuses: ReadonlySet<WitnessStatus> = new Set([
  "proven",
  "sealed_by_invariant",
]);

interface SiteOutcome {
  readonly site: string;
  readonly file: string;
  readonly status: WitnessStatus;
  readonly durationMs: number;
  readonly excerpt: string;
}

/** A site removed and run against its named test. */
export interface WitnessedOutcome extends SiteOutcome {
  readonly kind: "witness";
  readonly package: string;
  readonly testSelector: string;
}

/** A sealed site, checked only for its anchor. */
export interface SealedOutcome extends SiteOutcome {
  readonly kind: "sealed";
  readonly sealedBy: readonly string[];
}

export type RemovalOutcome = WitnessedOutcome | SealedOutcome;

export interface GroupOutcome {
  readonly id: string;
  readonly title: string;
  readonly status: WitnessStatus;
  readonly removals: readonly RemovalOutcome[];
}

export interface WitnessWorkspace {
  /** Root of the scratch checkout the removals are applied to; never the live checkout. */
  readonly root: string;
  readonly runner: CommandRunner;
  readonly env: NodeJS.ProcessEnv;
  /** Monotonic milliseconds, used only to report how long each removal took. */
  readonly elapsedMilliseconds: () => number;
}

interface NextestCounts {
  readonly run: number;
  readonly passed: number;
}

type AnchorResult =
  | { readonly kind: "applied"; readonly mutated: string }
  | { readonly kind: "anchor_error"; readonly occurrences: number };

export function countOccurrences(text: string, find: string): number {
  let count = 0;
  for (let index = text.indexOf(find); index !== -1; index = text.indexOf(find, index + 1)) count++;
  return count;
}

export function applyRemoval(source: string, removal: GuardRemoval): AnchorResult {
  const occurrences = countOccurrences(source, removal.find);
  if (occurrences !== 1) return { kind: "anchor_error", occurrences };
  const index = source.indexOf(removal.find);
  return {
    kind: "applied",
    mutated: source.slice(0, index) + removal.replace + source.slice(index + removal.find.length),
  };
}

export function nextestCommand(removal: GuardRemoval): string[] {
  const target = removal.testTarget === "lib" ? ["--lib"] : ["--test", removal.testTarget];
  return [
    "cargo",
    "nextest",
    "run",
    "-p",
    removal.package,
    ...target,
    "--no-fail-fast",
    "--no-tests=fail",
    "-E",
    `test(=${removal.testSelector})`,
  ];
}

const summaryPattern = /Summary \[[^\]]*\]\s+(\d+) tests? run: (\d+) passed/;

function nextestCounts(output: string): NextestCounts | undefined {
  const match = summaryPattern.exec(output);
  if (match === null) return undefined;
  return { run: Number(match[1]), passed: Number(match[2]) };
}

function isCompileFailure(result: CommandResult, output: string): boolean {
  return result.status === 101 || /error: could not compile/.test(output);
}

function isZeroMatch(result: CommandResult, output: string, counts: NextestCounts | undefined) {
  return result.status === 4 || /no tests to run/.test(output) || counts?.run === 0;
}

/** The status of an unmodified run; `undefined` means the named test passed. */
export function classifyBaseline(result: CommandResult): WitnessStatus | undefined {
  const output = `${result.stdout}\n${result.stderr}`;
  const counts = nextestCounts(output);
  if (isCompileFailure(result, output)) return "compile_error";
  if (isZeroMatch(result, output, counts)) return "zero_match";
  if (result.status === 0 && counts !== undefined && counts.run === counts.passed) return undefined;
  return "baseline_failed";
}

/** The status of a run with one guard removed. */
export function classifyRemoval(result: CommandResult, expectedSignal: string): WitnessStatus {
  const output = `${result.stdout}\n${result.stderr}`;
  const counts = nextestCounts(output);
  if (isCompileFailure(result, output)) return "compile_error";
  if (isZeroMatch(result, output, counts)) return "zero_match";
  if (counts === undefined) return "runner_error";
  if (result.status === 0 && counts.run === counts.passed) return "failed_to_catch";
  if (result.status !== 100 || counts.passed >= counts.run) return "runner_error";
  return output.includes(expectedSignal) ? "proven" : "wrong_signal";
}

const excerptLineLimit = 300;

function clip(line: string): string {
  return line.length > excerptLineLimit ? `${line.slice(0, excerptLineLimit)}…` : line;
}

/** A short excerpt: the lines around the expected signal, or the run's last lines. */
export function outputExcerpt(result: CommandResult, signal: string): string {
  const lines = `${result.stdout}\n${result.stderr}`.split("\n").filter((line) => line !== "");
  const at = lines.findIndex((line) => line.includes(signal));
  const chosen = at === -1 ? lines.slice(-12) : lines.slice(Math.max(0, at - 2), at + 3);
  return chosen.map(clip).join("\n");
}

function baselineKey(removal: GuardRemoval): string {
  return `${removal.package}\0${removal.testTarget}\0${removal.testSelector}`;
}

export interface Baseline {
  readonly status: WitnessStatus | undefined;
  readonly excerpt: string;
}

function restore(path: string, original: string, removal: GuardRemoval): void {
  writeFileSync(path, original);
  if (readFileSync(path, "utf8") !== original)
    throw new Error(`could not restore ${removal.file} after removing ${removal.site}`);
}

/** Writes the mutation, runs, then restores and re-reads the file whether the run returns or throws. */
function runMutated(
  path: string,
  original: string,
  mutated: string,
  removal: GuardRemoval,
  run: () => CommandResult,
): CommandResult {
  let result: CommandResult;
  try {
    writeFileSync(path, mutated);
    result = run();
  } catch (error) {
    restore(path, original, removal);
    throw error;
  }
  restore(path, original, removal);
  return result;
}

/**
 * Removes one guard site in the scratch checkout, runs its named test and restores the file.
 *
 * The baseline (unmodified source) for each named test runs once and is cached in `baselines`.
 * The file is restored and re-read to prove the restore, even when nextest throws.
 */
export function witnessRemoval(
  workspace: WitnessWorkspace,
  removal: GuardRemoval,
  baselines: Map<string, Baseline>,
): RemovalOutcome {
  const started = workspace.elapsedMilliseconds();
  const outcome = (status: WitnessStatus, excerpt: string): RemovalOutcome => ({
    kind: "witness",
    site: removal.site,
    file: removal.file,
    package: removal.package,
    testSelector: removal.testSelector,
    status,
    durationMs: Math.round(workspace.elapsedMilliseconds() - started),
    excerpt,
  });
  const path = join(workspace.root, removal.file);
  let original: string;
  try {
    original = readFileSync(path, "utf8");
  } catch {
    return outcome("anchor_error", `${removal.file} is missing`);
  }
  const applied = applyRemoval(original, removal);
  if (applied.kind === "anchor_error")
    return outcome(
      "anchor_error",
      `anchor occurs ${applied.occurrences} times in ${removal.file}; expected exactly once`,
    );
  const command = nextestCommand(removal);
  const options = { cwd: workspace.root, env: workspace.env };
  const key = baselineKey(removal);
  let baseline = baselines.get(key);
  if (baseline === undefined) {
    const result = workspace.runner(command, options);
    baseline = { status: classifyBaseline(result), excerpt: outputExcerpt(result, "") };
    baselines.set(key, baseline);
  }
  if (baseline.status !== undefined) return outcome(baseline.status, baseline.excerpt);
  const result = runMutated(path, original, applied.mutated, removal, () =>
    workspace.runner(command, options),
  );
  return outcome(
    classifyRemoval(result, removal.expectedFailureSignal),
    outputExcerpt(result, removal.expectedFailureSignal),
  );
}

/**
 * Checks a sealed site's anchor in the scratch checkout without removing it or running a test.
 *
 * The site is `sealed_by_invariant` only while `find` occurs exactly once in `file`; a moved
 * or duplicated anchor is an `anchor_error`, as it is for a witnessed site.
 */
export function checkSealedSite(workspace: WitnessWorkspace, site: SealedSite): RemovalOutcome {
  const started = workspace.elapsedMilliseconds();
  const outcome = (status: WitnessStatus, excerpt: string): RemovalOutcome => ({
    kind: "sealed",
    site: site.site,
    file: site.file,
    sealedBy: site.sealedBy,
    status,
    durationMs: Math.round(workspace.elapsedMilliseconds() - started),
    excerpt,
  });
  let source: string;
  try {
    source = readFileSync(join(workspace.root, site.file), "utf8");
  } catch {
    return outcome("anchor_error", `${site.file} is missing`);
  }
  const occurrences = countOccurrences(source, site.find);
  if (occurrences !== 1)
    return outcome(
      "anchor_error",
      `anchor occurs ${occurrences} times in ${site.file}; expected exactly once`,
    );
  return outcome("sealed_by_invariant", site.rationale);
}

/** Which tests in the removal's whole test target fail once the guard site is removed. */
export interface DiscoveryOutcome {
  readonly site: string;
  readonly file: string;
  readonly status: "anchor_error" | "compile_error" | "uncaught" | "caught";
  readonly failures: readonly { readonly test: string; readonly panic: string }[];
}

const failingTestPattern =
  /^\s*(?:FAIL|SIGABRT|SIGSEGV|SIGKILL|TIMEOUT)\s+\[[^\]]*\]\s+(?:\(\s*\d+\/\d+\)\s+)?\S+\s+(\S+)\s*$/;

/** Failing test names in run order, each with the lines after its panic message. */
export function failingTests(output: string): { test: string; panic: string }[] {
  const lines = output.split("\n");
  const names = new Set<string>();
  for (const line of lines) {
    const name = failingTestPattern.exec(line)?.[1];
    if (name !== undefined) names.add(name);
  }
  return [...names].map((test) => {
    // Newer toolchains print a thread id between the name and "panicked at".
    const at = lines.findIndex(
      (line) => line.includes(`thread '${test}'`) && line.includes("panicked at"),
    );
    const panic =
      at === -1
        ? ""
        : lines
            .slice(at + 1, at + 5)
            .map(clip)
            .join("\n");
    return { test, panic };
  });
}

/**
 * Runs the removal's test target with the guard removed, to find candidate witnesses.
 *
 * `filter` narrows the run to a nextest expression; without it the whole target runs.
 */
export function discoverRemoval(
  workspace: WitnessWorkspace,
  removal: GuardRemoval,
  filter?: string,
): DiscoveryOutcome {
  const path = join(workspace.root, removal.file);
  const original = readFileSync(path, "utf8");
  const applied = applyRemoval(original, removal);
  const outcome = (status: DiscoveryOutcome["status"], failures: DiscoveryOutcome["failures"]) => ({
    site: removal.site,
    file: removal.file,
    status,
    failures,
  });
  if (applied.kind === "anchor_error") return outcome("anchor_error", []);
  const command = [
    ...nextestCommand(removal).filter(
      (argument) =>
        argument !== "-E" && !argument.startsWith("test(=") && argument !== "--no-tests=fail",
    ),
    ...(filter === undefined ? [] : ["-E", filter]),
  ];
  const result = runMutated(path, original, applied.mutated, removal, () =>
    workspace.runner(command, { cwd: workspace.root, env: workspace.env }),
  );
  const output = `${result.stdout}\n${result.stderr}`;
  if (isCompileFailure(result, output)) return outcome("compile_error", []);
  const failures = failingTests(output);
  return outcome(failures.length === 0 ? "uncaught" : "caught", failures);
}

export function groupStatus(removals: readonly RemovalOutcome[]): WitnessStatus {
  for (const status of witnessStatusSeverity)
    if (removals.some((removal) => removal.status === status)) return status;
  return "proven";
}

export function witnessGroup(
  workspace: WitnessWorkspace,
  guard: GuardGroup,
  baselines: Map<string, Baseline>,
  onRemoval: (guard: GuardGroup, outcome: RemovalOutcome) => void = () => {},
): GroupOutcome {
  const removals = guard.removals.map((site) => {
    const outcome = isSealedSite(site)
      ? checkSealedSite(workspace, site)
      : witnessRemoval(workspace, site, baselines);
    onRemoval(guard, outcome);
    return outcome;
  });
  return { id: guard.id, title: guard.title, status: groupStatus(removals), removals };
}
