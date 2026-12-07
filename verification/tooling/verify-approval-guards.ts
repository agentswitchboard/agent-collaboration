import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import {
  isFaultModelRemoval,
  isSealedSite,
  loadGuardManifest,
  missingGuardIds,
  selectGuards,
  selectWorkerdSites,
  type GuardGroup,
  type GuardManifest,
  type GuardRemoval,
  type WorkerdSite,
} from "./approval-guard-manifest.ts";
import {
  buildWorkerdReceipt,
  describeWorkerdOutcome,
  linkVerificationModules,
  listWorkerdSites,
  witnessWorkerdSites,
  workerdExitCode,
  type WorkerdRun,
} from "./approval-guard-workerd-witness.ts";
import { acquireRunLocks, isProcessAlive } from "./approval-guard-run-lock.ts";
import {
  buildLockName,
  prepareScratch,
  scratchTargetDirectory,
  verifyScratchUnchanged,
  type ScratchCheckout,
} from "./approval-guard-scratch.ts";
import { describeSealCheck } from "./approval-guard-seal-checks.ts";
import {
  discoverRemoval,
  settledStatuses,
  witnessGroup,
  witnessStatusSeverity,
  type Baseline,
  type DiscoveryOutcome,
  type GroupOutcome,
  type RemovalOutcome,
  type WitnessStatus,
  type WitnessWorkspace,
} from "./approval-guard-witness.ts";
import { runProcess, type CommandRunner } from "./process-command.ts";

const usage = `Usage: node verification/tooling/verify-approval-guards.ts
  (--list | --all | --guard G01,G02) [--discover [--discover-filter <nextest expression>]]
  [--host native|workerd]
  [--receipt <path>] [--scratch-root <path>] [--target-dir <path>] [--manifest <path>]

--host workerd removes each selected site that names a Workerd witness (shared groups G01-G96
and the Workerd host groups W01...), rebuilds both test-support Worker bundles in the scratch
checkout and runs that site's one witness under real workerd: a node --test case, or one Rust
integration test through its workerd bridge. Each witness case must first pass on the
unmodified bundles. A selected group without a Workerd witness is refused.

Removes each approval guard site in turn in a scratch worktree and proves its named test,
run alone, fails with the expected counterexample in that test's own failure output. A
fault-model witness proves the same under its declared fault and is recorded as
fault_model_proven. A sealed site is not removed: its anchor and every sealedBy check are
checked and it is recorded as sealed_by_invariant, never as proven. Exits 0 only when every
selected site is proven, fault_model_proven or sealed_by_invariant.
A run holds an exclusive lock on its scratch root (and on a --target-dir outside it), only
refreshes a scratch worktree it created, and refuses a build directory shared with the live
checkout's target.
--discover instead runs each removal against its whole test target and lists the tests
that fail, to choose a witness; it proves nothing, skips sealed sites and always exits 0.`;

export interface GuardRunOptions {
  /** `discover` runs each removal against its whole test target to find candidate witnesses. */
  readonly mode: "list" | "run" | "discover";
  readonly selection: { readonly kind: "all" } | { readonly kind: "ids"; readonly ids: string[] };
  readonly receiptPath: string | undefined;
  readonly scratchRoot: string | undefined;
  readonly targetDirectory: string | undefined;
  readonly manifestPath: string | undefined;
  /** A nextest expression narrowing `--discover` runs. */
  readonly discoverFilter: string | undefined;
  /** Which host's witnesses prove the removals; `native` is the nextest run. */
  readonly host: "native" | "workerd";
}

export interface GuardReceipt {
  readonly receiptKind: "approval-guard-witnesses";
  readonly sourceCommit: string;
  readonly overlayPaths: readonly string[];
  readonly manifest: string;
  readonly selection: "all" | readonly string[];
  readonly groupCounts: Readonly<Record<WitnessStatus, number>>;
  readonly removalCounts: Readonly<Record<WitnessStatus, number>>;
  readonly guards: readonly GroupOutcome[];
}

function takeValue(arguments_: readonly string[], index: number, flag: string): string {
  const value = arguments_[index + 1];
  if (value === undefined || value.startsWith("--")) throw new Error(`${flag} needs a value`);
  return value;
}

export function parseArguments(arguments_: readonly string[]): GuardRunOptions {
  let mode: GuardRunOptions["mode"] | undefined;
  let discover = false;
  let selection: GuardRunOptions["selection"] = { kind: "all" };
  const values = new Map<string, string>();
  for (let index = 0; index < arguments_.length; index++) {
    const flag = arguments_[index];
    if (flag === "--discover") {
      discover = true;
    } else if (flag === "--list" || flag === "--all") {
      if (mode !== undefined) throw new Error("choose one of --list, --all or --guard");
      mode = flag === "--list" ? "list" : "run";
    } else if (flag === "--guard") {
      if (mode !== undefined) throw new Error("choose one of --list, --all or --guard");
      mode = "run";
      const ids = takeValue(arguments_, index++, flag).split(",").filter(Boolean);
      if (ids.length === 0) throw new Error("--guard needs at least one id");
      selection = { kind: "ids", ids };
    } else if (
      flag === "--receipt" ||
      flag === "--scratch-root" ||
      flag === "--target-dir" ||
      flag === "--manifest" ||
      flag === "--discover-filter" ||
      flag === "--host"
    ) {
      values.set(flag, takeValue(arguments_, index++, flag));
    } else {
      throw new Error(`unknown argument ${flag}`);
    }
  }
  if (mode === undefined) throw new Error("choose one of --list, --all or --guard");
  if (discover && mode === "list") throw new Error("--discover needs --all or --guard");
  if (!discover && values.has("--discover-filter"))
    throw new Error("--discover-filter needs --discover");
  const host = values.get("--host") ?? "native";
  if (host !== "native" && host !== "workerd") throw new Error("--host is native or workerd");
  if (discover && host === "workerd") throw new Error("--discover runs only on the native host");
  return {
    host,
    mode: discover ? "discover" : mode,
    selection,
    receiptPath: values.get("--receipt"),
    scratchRoot: values.get("--scratch-root"),
    targetDirectory: values.get("--target-dir"),
    manifestPath: values.get("--manifest"),
    discoverFilter: values.get("--discover-filter"),
  };
}

function emptyCounts(): Record<WitnessStatus, number> {
  return Object.fromEntries(witnessStatusSeverity.map((status) => [status, 0])) as Record<
    WitnessStatus,
    number
  >;
}

export function buildReceipt(
  details: Pick<GuardReceipt, "sourceCommit" | "overlayPaths" | "manifest" | "selection">,
  guards: readonly GroupOutcome[],
): GuardReceipt {
  const groupCounts = emptyCounts();
  const removalCounts = emptyCounts();
  for (const guard of guards) {
    groupCounts[guard.status]++;
    for (const removal of guard.removals) removalCounts[removal.status]++;
  }
  return {
    receiptKind: "approval-guard-witnesses",
    ...details,
    groupCounts,
    removalCounts,
    guards,
  };
}

function describeSite(site: GuardGroup["removals"][number]): string {
  if (isSealedSite(site))
    return `  ${site.site}: ${site.file} sealed by ${site.sealedBy.map(describeSealCheck).join(", ")}`;
  const faultModel = isFaultModelRemoval(site) ? " (fault model)" : "";
  return `  ${site.site}: ${site.file} -> ${site.package}::${site.testSelector}${faultModel}`;
}

export function listGuards(manifest: GuardManifest): string {
  const lines = manifest.guards.flatMap((guard) => [
    `${guard.id} ${guard.title}`,
    ...guard.removals.map(describeSite),
  ]);
  const missing = missingGuardIds(manifest);
  lines.push(
    `${manifest.guards.length} groups, ${manifest.guards.reduce((sum, guard) => sum + guard.removals.length, 0)} removals` +
      (missing.length > 0 ? `; missing ${missing.join(",")}` : ""),
  );
  return `${lines.join("\n")}\n`;
}

function describe(guard: GuardGroup, outcome: RemovalOutcome): string {
  const seconds = (outcome.durationMs / 1000).toFixed(1);
  return `${guard.id} ${outcome.site}: ${outcome.status} (${seconds}s)`;
}

function describeDiscovery(id: string, outcome: DiscoveryOutcome): string {
  const failures = outcome.failures.map(
    (failure) => `  ${failure.test}\n${failure.panic.replace(/^/gm, "      ")}`,
  );
  return [`${id} ${outcome.site}: ${outcome.status}`, ...failures].join("\n");
}

/**
 * The scratch build always names its build directory, which `scratchTargetDirectory` has
 * already checked is not shared with the live checkout; an inherited one is never used.
 */
export function cargoEnvironment(
  baseEnvironment: NodeJS.ProcessEnv,
  targetDirectory: string,
): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...baseEnvironment, CARGO_TARGET_DIR: targetDirectory };
  delete env.CC;
  delete env.CXX;
  return env;
}

/** The run's one wall clock; it only stamps the run lock. */
export type RunClock = () => Date;

const systemClock: RunClock = () => new Date();

function writeJson(path: string, value: unknown): void {
  mkdirSync(dirname(resolve(path)), { recursive: true });
  writeFileSync(resolve(path), `${JSON.stringify(value, null, 2)}\n`);
}

function discoverGuards(
  workspace: WitnessWorkspace,
  guards: readonly GuardGroup[],
  filter: string | undefined,
): { id: string; outcome: DiscoveryOutcome }[] {
  const witnessed = guards.flatMap((guard) =>
    guard.removals
      .filter((site): site is GuardRemoval => !isSealedSite(site))
      .map((removal) => ({ id: guard.id, removal })),
  );
  return witnessed.map(({ id, removal }) => {
    const outcome = discoverRemoval(workspace, removal, filter);
    console.log(describeDiscovery(id, outcome));
    return { id, outcome };
  });
}

function witnessGuards(workspace: WitnessWorkspace, guards: readonly GuardGroup[]): GroupOutcome[] {
  const baselines = new Map<string, Baseline>();
  return guards.map((guard) =>
    witnessGroup(workspace, guard, baselines, (group, outcome) =>
      console.log(describe(group, outcome)),
    ),
  );
}

/** Runs the selected guards in the scratch checkout, then proves the checkout unchanged. */
function runInScratch(
  options: GuardRunOptions,
  repositoryRoot: string,
  manifestPath: string,
  guards: readonly GuardGroup[],
  scratch: { readonly checkout: ScratchCheckout; readonly workspace: WitnessWorkspace },
): number {
  const { checkout, workspace } = scratch;
  if (options.mode === "discover") {
    let discoveries: { id: string; outcome: DiscoveryOutcome }[];
    try {
      discoveries = discoverGuards(workspace, guards, options.discoverFilter);
    } finally {
      verifyScratchUnchanged(workspace.runner, checkout);
    }
    if (options.receiptPath !== undefined) writeJson(options.receiptPath, discoveries);
    return 0;
  }
  let outcomes: GroupOutcome[];
  try {
    outcomes = witnessGuards(workspace, guards);
  } finally {
    verifyScratchUnchanged(workspace.runner, checkout);
  }
  const receipt = buildReceipt(
    {
      sourceCommit: checkout.sourceCommit,
      overlayPaths: checkout.overlayPaths,
      manifest: isAbsolute(manifestPath) ? relative(repositoryRoot, manifestPath) : manifestPath,
      selection: options.selection.kind === "all" ? "all" : options.selection.ids,
    },
    outcomes,
  );
  if (options.receiptPath !== undefined) writeJson(options.receiptPath, receipt);
  console.log(`groups: ${JSON.stringify(receipt.groupCounts)}`);
  console.log(`removals: ${JSON.stringify(receipt.removalCounts)}`);
  return runExitCode(outcomes);
}

/**
 * The lock files a run holds, in one canonical order: its scratch root's `run.lock` and the
 * build lock inside its build directory.
 *
 * Both directories are created and resolved through symlinks first, so two runs naming the
 * same scratch root or the same build directory by different paths take the same lock file,
 * whether the build directory was defaulted or passed with `--target-dir`.
 */
export function runLockPaths(scratchRoot: string, targetDirectory: string): string[] {
  mkdirSync(scratchRoot, { recursive: true });
  mkdirSync(targetDirectory, { recursive: true });
  return [
    join(realpathSync(scratchRoot), "run.lock"),
    join(realpathSync(targetDirectory), buildLockName),
  ].sort();
}

export function runGuards(
  options: GuardRunOptions,
  repositoryRoot: string,
  runner: CommandRunner = runProcess,
  clock: RunClock = systemClock,
): number {
  const manifestPath =
    options.manifestPath ??
    join(repositoryRoot, "verification/tooling/approval-guard-witnesses.json");
  const manifest = loadGuardManifest(manifestPath);
  if (options.host === "workerd") {
    const sites = selectWorkerdSites(manifest, options.selection);
    if (options.mode === "list") {
      process.stdout.write(listWorkerdSites(sites));
      return 0;
    }
    return withScratch(options, repositoryRoot, runner, clock, (scratchRoot, scratch) => {
      linkVerificationModules(repositoryRoot, scratchRoot);
      return runWorkerdInScratch(options, repositoryRoot, manifestPath, sites, scratch);
    });
  }
  if (options.mode === "list") {
    process.stdout.write(listGuards(manifest));
    return 0;
  }
  const guards = selectGuards(manifest, options.selection);
  return withScratch(options, repositoryRoot, runner, clock, (_scratchRoot, scratch) =>
    runInScratch(options, repositoryRoot, manifestPath, guards, scratch),
  );
}

/** Prepares the locked scratch checkout and its build directory, then runs `body` in it. */
function withScratch(
  options: GuardRunOptions,
  repositoryRoot: string,
  runner: CommandRunner,
  clock: RunClock,
  body: (
    scratchRoot: string,
    scratch: { readonly checkout: ScratchCheckout; readonly workspace: WitnessWorkspace },
  ) => number,
): number {
  const scratchRoot = resolve(options.scratchRoot ?? join(repositoryRoot, "target/guard-witness"));
  const targetDirectory = scratchTargetDirectory(
    repositoryRoot,
    scratchRoot,
    options.targetDirectory,
  );
  mkdirSync(scratchRoot, { recursive: true });
  const release = acquireRunLocks(runLockPaths(scratchRoot, targetDirectory), {
    pid: process.pid,
    now: clock,
    isProcessAlive,
  });
  try {
    const checkout = prepareScratch(runner, repositoryRoot, scratchRoot);
    const workspace: WitnessWorkspace = {
      root: checkout.root,
      runner,
      env: cargoEnvironment(process.env, targetDirectory),
      elapsedMilliseconds: () => performance.now(),
    };
    return body(scratchRoot, { checkout, workspace });
  } finally {
    release();
  }
}

/** Runs the selected Workerd sites in the scratch checkout, then proves the checkout unchanged. */
function runWorkerdInScratch(
  options: GuardRunOptions,
  repositoryRoot: string,
  manifestPath: string,
  sites: readonly WorkerdSite[],
  scratch: { readonly checkout: ScratchCheckout; readonly workspace: WitnessWorkspace },
): number {
  const { checkout, workspace } = scratch;
  let run: WorkerdRun;
  try {
    run = witnessWorkerdSites(workspace, sites, (outcome) =>
      console.log(describeWorkerdOutcome(outcome)),
    );
  } finally {
    verifyScratchUnchanged(workspace.runner, checkout);
  }
  const receipt = buildWorkerdReceipt(
    {
      sourceCommit: checkout.sourceCommit,
      overlayPaths: checkout.overlayPaths,
      manifest: isAbsolute(manifestPath) ? relative(repositoryRoot, manifestPath) : manifestPath,
      selection: options.selection.kind === "all" ? "all" : options.selection.ids,
    },
    run,
  );
  if (options.receiptPath !== undefined) writeJson(options.receiptPath, receipt);
  console.log(`clean build ${(run.cleanBuildMs / 1000).toFixed(1)}s`);
  console.log(`baselines: ${JSON.stringify(run.baselines.map((b) => [b.testName, b.verdict]))}`);
  console.log(`removals: ${JSON.stringify(receipt.removalCounts)}`);
  return workerdExitCode(run);
}

/** 0 only when every group and every site is proven, fault_model_proven or sealed_by_invariant. */
export function runExitCode(outcomes: readonly GroupOutcome[]): number {
  return outcomes.every(
    (group) =>
      settledStatuses.has(group.status) &&
      group.removals.every((removal) => settledStatuses.has(removal.status)),
  )
    ? 0
    : 1;
}

/** The checkout this script belongs to, whatever directory it is started from. */
function repositoryRootOf(runner: CommandRunner): string {
  const toolingDirectory = dirname(fileURLToPath(import.meta.url));
  const result = runner(["git", "rev-parse", "--show-toplevel"], { cwd: toolingDirectory });
  if (result.status !== 0) throw new Error("cannot discover Git repository");
  return result.stdout.trim();
}

export function main(arguments_: readonly string[] = process.argv.slice(2)): number {
  let options: GuardRunOptions;
  try {
    options = parseArguments(arguments_);
  } catch (error) {
    console.error(`${error instanceof Error ? error.message : String(error)}\n${usage}`);
    return 2;
  }
  try {
    return runGuards(options, repositoryRootOf(runProcess));
  } catch (error) {
    console.error(
      `guard witness run failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return 2;
  }
}

if (import.meta.main) process.exitCode = main();
