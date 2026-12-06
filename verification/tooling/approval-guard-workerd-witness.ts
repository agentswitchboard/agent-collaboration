import {
  existsSync,
  lstatSync,
  readFileSync,
  readlinkSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import {
  isNextestWorkerdWitness,
  type WorkerdSite,
  type WorkerdWitness,
} from "./approval-guard-manifest.ts";
import {
  classifyBaseline,
  classifyRemovalRun,
  nextestCommand,
  nextestTestIdentity,
} from "./approval-guard-nextest.ts";
import { countOccurrences } from "./approval-guard-seal-checks.ts";
import type { WitnessStatus, WitnessWorkspace } from "./approval-guard-witness.ts";
import type { CommandResult } from "./process-command.ts";

/**
 * Guard removals witnessed on the Workerd host.
 *
 * Every removal is applied to the scratch checkout's source, both `test-support` Worker
 * bundles are rebuilt there with `worker-build`, and the site's one witness case runs them
 * under real workerd (Miniflare): a `node --test` case, or one Rust integration test through
 * its workerd bridge. Each witness case first passes on bundles built from the unmodified
 * source; after the last removal the clean bundles are built again, so the scratch checkout
 * never keeps a mutated bundle.
 */

/** The `test-support` Worker bundle the Workerd approval witnesses load. */
export const workerdBuildCommand: readonly string[] = [
  "worker-build",
  "crates/collaboration-central-cloudflare",
  "--dev",
  "--no-opt",
  "--out-dir",
  "build-test-support",
  "--",
  "--locked",
  "--features",
  "test-support",
];

/** The private sign-in link bundle the Rust witnesses' sign-in topology also loads. */
export const workerdLinkBuildCommand: readonly string[] = [
  "worker-build",
  "crates/collaboration-central-cloudflare",
  "--dev",
  "--no-opt",
  "--out-dir",
  "build-link-test-support",
  "--",
  "--locked",
  "--features",
  "link,test-support",
];

/** How a witness's one case is named in receipts and listings. */
export function witnessCase(witness: WorkerdWitness): {
  readonly testFile: string;
  readonly testName: string;
} {
  return isNextestWorkerdWitness(witness)
    ? { testFile: `${witness.package}::${witness.testTarget}`, testName: witness.testSelector }
    : { testFile: witness.testFile, testName: witness.testName };
}

/**
 * One witness case, alone: a node case with the TAP reporter whose summary the runner reads,
 * or exactly one Rust test with the features it needs.
 */
export function workerdTestCommand(witness: WorkerdWitness): string[] {
  if (isNextestWorkerdWitness(witness))
    return [...nextestCommand(witness), "--features", witness.features.join(",")];
  return [
    "node",
    "--test",
    "--test-concurrency=1",
    "--test-reporter=tap",
    `--test-name-pattern=^${escapeRegExp(witness.testName)}$`,
    witness.testFile,
  ];
}

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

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

/** Up to 30 lines from the first failed case, for the receipt. */
export function failureExcerpt(output: string): string {
  const lines = output.split("\n");
  const start = lines.findIndex((line) => /^\s*not ok /.test(line));
  return lines
    .slice(
      start === -1 ? Math.max(0, lines.length - 30) : start,
      (start === -1 ? lines.length : start) + 30,
    )
    .join("\n");
}

type CaseVerdict = "passed" | "failed" | "zero_match" | "multiple_matches" | "runner_error";

/** How one run of one named case ended. */
export function classifyCase(result: CommandResult): CaseVerdict {
  const summary = parseTapSummary(`${result.stdout}\n${result.stderr}`);
  if (summary === undefined) return "runner_error";
  const ran = summary.pass + summary.fail + summary.cancelled;
  if (ran === 0) return "zero_match";
  if (ran > 1) return "multiple_matches";
  if (summary.pass === 1 && result.status === 0) return "passed";
  if (summary.fail + summary.cancelled === 1 && result.status !== 0) return "failed";
  return "runner_error";
}

/** How the witness's run on the unmodified bundles ended. */
function baselineVerdict(witness: WorkerdWitness, result: CommandResult): CaseVerdict {
  if (!isNextestWorkerdWitness(witness)) return classifyCase(result);
  const { status } = classifyBaseline(result, nextestTestIdentity(witness));
  switch (status) {
    case "passed":
      return "passed";
    case "baseline_failed":
      return "failed";
    case "compile_error":
      return "runner_error";
    case "zero_match":
    case "multiple_matches":
    case "runner_error":
      return status;
  }
}

/** What one Workerd removal showed; statuses mean what they mean for a native witness. */
export interface WorkerdOutcome {
  readonly kind: "workerd_witness";
  readonly groupId: string;
  readonly site: string;
  readonly file: string;
  readonly testFile: string;
  readonly testName: string;
  readonly status: WitnessStatus;
  readonly buildMs: number;
  readonly testMs: number;
  readonly excerpt: string;
}

/** The receipt a `--host workerd` run writes. */
export interface WorkerdReceipt {
  readonly receiptKind: "approval-guard-workerd-witnesses";
  readonly host: "workerd";
  readonly sourceCommit: string;
  readonly overlayPaths: readonly string[];
  readonly manifest: string;
  readonly selection: "all" | readonly string[];
  readonly cleanBuildMs: number;
  readonly restoreBuildMs: number;
  readonly baselines: readonly WorkerdBaseline[];
  readonly removalCounts: Readonly<Partial<Record<WitnessStatus, number>>>;
  readonly sites: readonly WorkerdOutcome[];
}

export function buildWorkerdReceipt(
  details: Pick<WorkerdReceipt, "sourceCommit" | "overlayPaths" | "manifest" | "selection">,
  run: WorkerdRun,
): WorkerdReceipt {
  const removalCounts: Partial<Record<WitnessStatus, number>> = {};
  for (const outcome of run.outcomes)
    removalCounts[outcome.status] = (removalCounts[outcome.status] ?? 0) + 1;
  return {
    receiptKind: "approval-guard-workerd-witnesses",
    host: "workerd",
    ...details,
    cleanBuildMs: run.cleanBuildMs,
    restoreBuildMs: run.restoreBuildMs,
    baselines: run.baselines,
    removalCounts,
    sites: run.outcomes,
  };
}

/** 0 only when at least one site ran and every site is proven on Workerd. */
export function workerdExitCode(run: WorkerdRun): number {
  return run.outcomes.length > 0 && run.outcomes.every((outcome) => outcome.status === "proven")
    ? 0
    : 1;
}

export function listWorkerdSites(sites: readonly WorkerdSite[]): string {
  const lines = sites.map((site) => {
    const { testFile, testName } = witnessCase(site.witness);
    return `${site.groupId} ${site.site}: ${site.file} -> ${testFile} "${testName}"`;
  });
  lines.push(`${sites.length} Workerd-witnessed sites`);
  return `${lines.join("\n")}\n`;
}

export function describeWorkerdOutcome(outcome: WorkerdOutcome): string {
  const seconds = (ms: number) => (ms / 1000).toFixed(1);
  return `${outcome.groupId} ${outcome.site}: ${outcome.status} (build ${seconds(outcome.buildMs)}s, test ${seconds(outcome.testMs)}s)`;
}

/** The unmodified bundle's run of one witness case. */
export interface WorkerdBaseline {
  readonly testFile: string;
  readonly testName: string;
  readonly verdict: CaseVerdict;
  readonly testMs: number;
}

export interface WorkerdRun {
  readonly cleanBuildMs: number;
  readonly baselines: readonly WorkerdBaseline[];
  readonly outcomes: readonly WorkerdOutcome[];
  readonly restoreBuildMs: number;
}

function baselineKey(witness: WorkerdWitness): string {
  const { testFile, testName } = witnessCase(witness);
  return `${testFile}\0${testName}`;
}

function timed<T>(workspace: WitnessWorkspace, run: () => T): { value: T; ms: number } {
  const started = workspace.elapsedMilliseconds();
  const value = run();
  return { value, ms: Math.round(workspace.elapsedMilliseconds() - started) };
}

/**
 * Makes the live checkout's `verification/node_modules` resolvable from the scratch checkout,
 * through a link beside it in the scratch root: outside the worktree, so Git never sees it.
 */
export function linkVerificationModules(repositoryRoot: string, scratchRoot: string): void {
  const target = resolve(repositoryRoot, "verification/node_modules");
  const link = join(scratchRoot, "node_modules");
  if (!existsSync(target))
    throw new Error(`${target} is missing; run pnpm --dir verification install --frozen-lockfile`);
  let existing: string | undefined;
  try {
    existing = lstatSync(link).isSymbolicLink() ? readlinkSync(link) : "not a link";
  } catch {
    existing = undefined;
  }
  if (existing === undefined) symlinkSync(target, link, "dir");
  else if (existing !== target) throw new Error(`${link} exists and is not a link to ${target}`);
}

/** Builds the central bundle, then the link bundle; the first failure ends the build. */
function build(workspace: WitnessWorkspace): { result: CommandResult; ms: number } {
  const { value, ms } = timed(workspace, () => {
    const options = { cwd: workspace.root, env: workspace.env };
    const central = workspace.runner(workerdBuildCommand, options);
    return central.status === 0 ? workspace.runner(workerdLinkBuildCommand, options) : central;
  });
  return { result: value, ms };
}

function runCase(workspace: WitnessWorkspace, witness: WorkerdWitness) {
  return timed(workspace, () =>
    workspace.runner(workerdTestCommand(witness), { cwd: workspace.root, env: workspace.env }),
  );
}

/** Writes the unmodified source back and re-reads it to prove the restore. */
function restoreSource(path: string, original: string, site: WorkerdSite): void {
  writeFileSync(path, original);
  if (readFileSync(path, "utf8") !== original)
    throw new Error(`could not restore ${site.file} after removing ${site.site}`);
}

function witnessSite(
  workspace: WitnessWorkspace,
  site: WorkerdSite,
  baseline: WorkerdBaseline,
): WorkerdOutcome {
  const outcome = (status: WitnessStatus, buildMs: number, testMs: number, excerpt: string) => ({
    kind: "workerd_witness" as const,
    groupId: site.groupId,
    site: site.site,
    file: site.file,
    ...witnessCase(site.witness),
    status,
    buildMs,
    testMs,
    excerpt,
  });
  if (baseline.verdict !== "passed")
    return outcome(
      baseline.verdict === "failed" ? "baseline_failed" : baseline.verdict,
      0,
      0,
      "the witness case does not pass on the unmodified bundle",
    );
  const path = join(workspace.root, site.file);
  let original: string;
  try {
    original = readFileSync(path, "utf8");
  } catch {
    return outcome("anchor_error", 0, 0, `${site.file} is missing`);
  }
  const occurrences = countOccurrences(original, site.find);
  if (occurrences !== 1)
    return outcome("anchor_error", 0, 0, `anchor occurs ${occurrences} times in ${site.file}`);
  const index = original.indexOf(site.find);
  const mutated =
    original.slice(0, index) + site.replace + original.slice(index + site.find.length);
  let built: { result: CommandResult; ms: number };
  let ran: { value: CommandResult; ms: number } | undefined;
  try {
    writeFileSync(path, mutated);
    built = build(workspace);
    if (built.result.status === 0) ran = runCase(workspace, site.witness);
  } catch (error) {
    restoreSource(path, original, site);
    throw error;
  }
  restoreSource(path, original, site);
  if (ran === undefined)
    return outcome("compile_error", built.ms, 0, failureExcerpt(built.result.stderr));
  if (isNextestWorkerdWitness(site.witness)) {
    const verdict = classifyRemovalRun(
      ran.value,
      nextestTestIdentity(site.witness),
      site.witness.expectedFailureSignal,
    );
    return outcome(
      verdict.status === "caught" ? "proven" : verdict.status,
      built.ms,
      ran.ms,
      verdict.excerpt,
    );
  }
  const output = `${ran.value.stdout}\n${ran.value.stderr}`;
  const verdict = classifyCase(ran.value);
  const excerpt = failureExcerpt(output);
  switch (verdict) {
    case "passed":
      return outcome("failed_to_catch", built.ms, ran.ms, excerpt);
    case "failed":
      return outcome(
        output.includes(site.witness.expectedFailureSignal) ? "proven" : "wrong_signal",
        built.ms,
        ran.ms,
        excerpt,
      );
    case "zero_match":
    case "multiple_matches":
    case "runner_error":
      return outcome(verdict, built.ms, ran.ms, excerpt);
  }
}

/**
 * Builds the clean bundle, runs every distinct witness case on it once, witnesses each site,
 * then builds the clean bundle again. A clean build that fails fails every site.
 */
export function witnessWorkerdSites(
  workspace: WitnessWorkspace,
  sites: readonly WorkerdSite[],
  onOutcome: (outcome: WorkerdOutcome) => void = () => {},
): WorkerdRun {
  const clean = build(workspace);
  if (clean.result.status !== 0)
    throw new Error(
      `the unmodified Worker bundle did not build:\n${failureExcerpt(clean.result.stderr)}`,
    );
  const baselines = new Map<string, WorkerdBaseline>();
  for (const site of sites) {
    const key = baselineKey(site.witness);
    if (baselines.has(key)) continue;
    const ran = runCase(workspace, site.witness);
    baselines.set(key, {
      ...witnessCase(site.witness),
      verdict: baselineVerdict(site.witness, ran.value),
      testMs: ran.ms,
    });
  }
  const outcomes: WorkerdOutcome[] = [];
  let restored: { result: CommandResult; ms: number };
  try {
    for (const site of sites) {
      const baseline = baselines.get(baselineKey(site.witness));
      if (baseline === undefined) throw new Error(`no baseline for ${site.site}`);
      const outcome = witnessSite(workspace, site, baseline);
      onOutcome(outcome);
      outcomes.push(outcome);
    }
  } finally {
    restored = build(workspace);
  }
  if (restored.result.status !== 0)
    throw new Error("the unmodified Worker bundle did not rebuild after the removals");
  return {
    cleanBuildMs: clean.ms,
    baselines: [...baselines.values()],
    outcomes,
    restoreBuildMs: restored.ms,
  };
}
