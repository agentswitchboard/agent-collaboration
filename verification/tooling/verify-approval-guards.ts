import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";
import {
  isSealedSite,
  loadGuardManifest,
  missingGuardIds,
  selectGuards,
  type GuardGroup,
  type GuardManifest,
  type GuardRemoval,
} from "./approval-guard-manifest.ts";
import { prepareScratch, verifyScratchUnchanged } from "./approval-guard-scratch.ts";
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
} from "./approval-guard-witness.ts";
import { runProcess, type CommandRunner } from "./process-command.ts";

const usage = `Usage: node verification/tooling/verify-approval-guards.ts
  (--list | --all | --guard G01,G02) [--discover [--discover-filter <nextest expression>]]
  [--receipt <path>] [--scratch-root <path>] [--target-dir <path>] [--manifest <path>]

Removes each approval guard site in turn in a scratch worktree and proves its named test
fails with the expected counterexample. A sealed site is not removed: its anchor is checked
and it is recorded as sealed_by_invariant, never as proven. Exits 0 only when every selected
site is proven or sealed_by_invariant.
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
      flag === "--discover-filter"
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
  return {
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

export function listGuards(manifest: GuardManifest): string {
  const lines = manifest.guards.flatMap((guard) => [
    `${guard.id} ${guard.title}`,
    ...guard.removals.map((site) =>
      isSealedSite(site)
        ? `  ${site.site}: ${site.file} sealed by ${site.sealedBy.join(", ")}`
        : `  ${site.site}: ${site.file} -> ${site.package}::${site.testSelector}`,
    ),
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
 * The scratch checkout builds in its own `target` unless a directory is named.
 *
 * Cargo names workspace-crate artifacts by workspace-relative paths and checks freshness by
 * source mtime, so a target shared with the live checkout would let a later live build reuse
 * an artifact compiled with a guard removed.
 */
export function cargoEnvironment(
  baseEnvironment: NodeJS.ProcessEnv,
  targetDirectory: string | undefined,
): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...baseEnvironment };
  delete env.CARGO_TARGET_DIR;
  if (targetDirectory !== undefined) env.CARGO_TARGET_DIR = targetDirectory;
  delete env.CC;
  delete env.CXX;
  return env;
}

export function runGuards(
  options: GuardRunOptions,
  repositoryRoot: string,
  runner: CommandRunner = runProcess,
): number {
  const manifestPath =
    options.manifestPath ??
    join(repositoryRoot, "verification/tooling/approval-guard-witnesses.json");
  const manifest = loadGuardManifest(manifestPath);
  if (options.mode === "list") {
    process.stdout.write(listGuards(manifest));
    return 0;
  }
  const guards = selectGuards(manifest, options.selection);
  const scratchRoot = options.scratchRoot ?? join(repositoryRoot, "target/guard-witness");
  const scratch = prepareScratch(runner, repositoryRoot, resolve(scratchRoot));
  const workspace = {
    root: scratch.root,
    runner,
    env: cargoEnvironment(
      process.env,
      options.targetDirectory === undefined ? undefined : resolve(options.targetDirectory),
    ),
    elapsedMilliseconds: () => performance.now(),
  };
  if (options.mode === "discover") {
    const discoveries: { id: string; outcome: DiscoveryOutcome }[] = [];
    const witnessed = guards.flatMap((guard) =>
      guard.removals
        .filter((site): site is GuardRemoval => !isSealedSite(site))
        .map((removal) => ({ id: guard.id, removal })),
    );
    try {
      for (const { id, removal } of witnessed) {
        const outcome = discoverRemoval(workspace, removal, options.discoverFilter);
        discoveries.push({ id, outcome });
        console.log(describeDiscovery(id, outcome));
      }
    } finally {
      verifyScratchUnchanged(runner, scratch);
    }
    if (options.receiptPath !== undefined) {
      mkdirSync(dirname(resolve(options.receiptPath)), { recursive: true });
      writeFileSync(resolve(options.receiptPath), `${JSON.stringify(discoveries, null, 2)}\n`);
    }
    return 0;
  }
  const baselines = new Map<string, Baseline>();
  const outcomes: GroupOutcome[] = [];
  try {
    for (const guard of guards)
      outcomes.push(
        witnessGroup(workspace, guard, baselines, (group, outcome) =>
          console.log(describe(group, outcome)),
        ),
      );
  } finally {
    verifyScratchUnchanged(runner, scratch);
  }
  const receipt = buildReceipt(
    {
      sourceCommit: scratch.sourceCommit,
      overlayPaths: scratch.overlayPaths,
      manifest: isAbsolute(manifestPath) ? relative(repositoryRoot, manifestPath) : manifestPath,
      selection: options.selection.kind === "all" ? "all" : options.selection.ids,
    },
    outcomes,
  );
  if (options.receiptPath !== undefined) {
    mkdirSync(dirname(resolve(options.receiptPath)), { recursive: true });
    writeFileSync(resolve(options.receiptPath), `${JSON.stringify(receipt, null, 2)}\n`);
  }
  console.log(`groups: ${JSON.stringify(receipt.groupCounts)}`);
  console.log(`removals: ${JSON.stringify(receipt.removalCounts)}`);
  return runExitCode(outcomes);
}

/** 0 only when every group and every site is proven or sealed_by_invariant. */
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
