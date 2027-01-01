/**
 * `assertTlsProviderGraph`: the gate every build site runs immediately before it compiles
 * (pq-cryptography/DEL-03 V10). It projects the build's own arguments onto `cargo tree`
 * (`tls-graph-projection.ts`) and holds the role's invariants (`tls-graph-invariants.ts`):
 * - native roles are checked for both `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu`
 *   when the build names no target;
 * - `--per-package` also checks every selected workspace member alone (F9);
 * - `runGatedBuild` and `runGatedBuildAsync` require approval of the exact invocation, so a
 *   rejected or mismatched gate never reaches the build runner (F8).
 *
 * CLI:
 *   assert-tls-provider-graph.ts <native-tls|native-no-ring|worker-none> [--per-package] -- <command…>
 *   assert-tls-provider-graph.ts artifacts <cargo-json-lines> <root-package>…
 *   assert-tls-provider-graph.ts source-rule
 *
 * Node built-ins only, so a release checkout can run it before `pnpm install`.
 */
import { readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { isDeepStrictEqual } from "node:util";
import {
  runUngatedProcess,
  runUngatedProcessAsync,
  type AsyncCommandRunner,
  type CommandResult,
  type CommandOptions,
  type CommandRunner,
} from "./ungated-process.ts";
import { workspacePackageNames, checkProductionBuildArtifacts } from "./tls-build-artifacts.ts";
import { graphViolations, parseCargoTree } from "./tls-graph-invariants.ts";
import {
  cargoTreeArguments,
  isGraphRole,
  perPackageSelections,
  projectBuildCommand,
  selectionRoots,
  type GraphRole,
  type GraphSelection,
  type WorkspaceMember,
} from "./tls-graph-projection.ts";
import { checkInstallDefaultSourceRule } from "./tls-provider-source-rule.ts";

export const nativeTargets: readonly string[] = [
  "aarch64-apple-darwin",
  "x86_64-unknown-linux-gnu",
];

/** A build exactly as it is about to run. */
export interface BuildInvocation {
  readonly command: readonly string[];
  readonly cwd?: string;
  readonly env?: NodeJS.ProcessEnv;
}

export interface GraphGateOptions {
  readonly perPackage?: boolean;
  readonly runner?: CommandRunner;
}

export interface AsyncGraphGateOptions {
  readonly perPackage?: boolean;
  readonly runner?: AsyncCommandRunner;
  readonly concurrency?: number;
}

/** Both build runners refuse to run anything other than this approval. */
export interface GraphApproval {
  readonly invocation: BuildInvocation;
  readonly role: GraphRole;
  readonly checked: readonly string[];
}

export type GraphGate = (
  invocation: BuildInvocation,
  role: GraphRole,
  options?: GraphGateOptions,
) => GraphApproval;

export type AsyncGraphGate = (
  invocation: BuildInvocation,
  role: GraphRole,
  options?: AsyncGraphGateOptions,
) => Promise<GraphApproval>;

export class TlsProviderGraphError extends Error {
  readonly violations: readonly string[];
  constructor(command: readonly string[], violations: readonly string[]) {
    super(`TLS provider graph gate rejected ${command.join(" ")}:\n  ${violations.join("\n  ")}`);
    this.violations = violations;
  }
}

function describe(selection: GraphSelection, target: string | undefined): string {
  return `cargo tree ${cargoTreeArguments(selection, target).join(" ")}`;
}

const metadataCommand = [
  "cargo",
  "metadata",
  "--locked",
  "--no-deps",
  "--format-version",
  "1",
] as const;

function graphCommandOptions({ cwd, env }: BuildInvocation): CommandOptions {
  return {
    ...(cwd === undefined ? {} : { cwd }),
    ...(env === undefined ? {} : { env }),
  };
}

function workspaceMembers(runner: CommandRunner, invocation: BuildInvocation): WorkspaceMember[] {
  return parseWorkspaceMembers(runner(metadataCommand, graphCommandOptions(invocation)));
}

async function workspaceMembersAsync(
  runner: AsyncCommandRunner,
  options: CommandOptions,
): Promise<WorkspaceMember[]> {
  return parseWorkspaceMembers(await runner(metadataCommand, options));
}

function parseWorkspaceMembers(result: CommandResult): WorkspaceMember[] {
  if (result.status !== 0)
    throw new Error(`cargo metadata exited ${result.status}: ${result.stderr}`);
  const metadata = JSON.parse(result.stdout) as {
    workspace_members: string[];
    packages: {
      id: string;
      name: string;
      manifest_path: string;
      features: Record<string, unknown>;
    }[];
  };
  const members = new Set(metadata.workspace_members);
  return metadata.packages
    .filter((pkg) => members.has(pkg.id))
    .map((pkg) => ({
      name: pkg.name,
      manifestPath: pkg.manifest_path,
      features: Object.keys(pkg.features),
    }));
}

/**
 * Throws `TlsProviderGraphError` unless the graph `invocation` compiles holds `role`, for
 * every selection it is checked as. Returns the approval `runGatedBuild` requires.
 */
export const assertTlsProviderGraph: GraphGate = (invocation, role, options = {}) => {
  const runner = options.runner ?? runUngatedProcess;
  const union = projectBuildCommand(invocation.command);
  if (role === "worker-none" && union.target === undefined)
    throw new TlsProviderGraphError(invocation.command, [
      "a worker-none gate needs a selection that names its wasm target",
    ]);
  const selections = [union];
  if (options.perPackage === true)
    selections.push(...perPackageSelections(union, workspaceMembers(runner, invocation)));
  const violations: string[] = [];
  const checked: string[] = [];
  for (const selection of selections) {
    const targets =
      selection.target !== undefined || role === "worker-none" ? [undefined] : nativeTargets;
    for (const target of targets) {
      const arguments_ = cargoTreeArguments(selection, target);
      const label = describe(selection, target);
      const result = runner(["cargo", "tree", ...arguments_], {
        ...(invocation.cwd === undefined ? {} : { cwd: invocation.cwd }),
        ...(invocation.env === undefined ? {} : { env: invocation.env }),
      });
      checked.push(label);
      if (result.status !== 0) {
        violations.push(`${label} exited ${result.status}: ${result.stderr.trim()}`);
        continue;
      }
      for (const violation of graphViolations(
        parseCargoTree(result.stdout),
        role,
        selectionRoots(selection),
      ))
        violations.push(`${label}: ${violation}`);
    }
  }
  if (violations.length > 0) throw new TlsProviderGraphError(invocation.command, violations);
  return { invocation, role, checked };
};

/**
 * Runs `build` only after `gate` approved exactly this invocation (argv, working directory and
 * environment). A gate that throws, or approves any other invocation, ends here with the build
 * runner never called.
 */
export function runGatedBuild<Result>(
  invocation: BuildInvocation,
  role: GraphRole,
  build: (invocation: BuildInvocation) => Result,
  gate: GraphGate = assertTlsProviderGraph,
  options: GraphGateOptions = {},
): Result {
  const approval = gate(invocation, role, options);
  if (approval.role !== role || !isDeepStrictEqual(approval.invocation, invocation))
    throw new Error(
      `TLS provider graph approval does not match the build it would run: ${invocation.command.join(" ")}`,
    );
  return build(invocation);
}

function validateConcurrency(concurrency: number): void {
  if (!Number.isInteger(concurrency) || concurrency < 1)
    throw new Error("concurrency must be a positive integer");
}

/** Workers claim entries before awaiting the callback. Only the input index determines output order. */
export async function mapWithConcurrency<Input, Output>(
  inputs: readonly Input[],
  concurrency: number,
  run: (input: Input) => Promise<Output>,
): Promise<Output[]> {
  validateConcurrency(concurrency);
  const pending = inputs.entries();
  const results: Output[] = [];
  let failed = false;
  async function worker(): Promise<void> {
    while (!failed) {
      const next = pending.next();
      if (next.done) return;
      const [index, input] = next.value;
      try {
        results[index] = await run(input);
      } catch (error) {
        failed = true;
        throw error;
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(concurrency, inputs.length) }, worker));
  return results;
}

export const assertTlsProviderGraphAsync: AsyncGraphGate = async (
  invocation,
  role,
  options = {},
) => {
  const {
    runner = runUngatedProcessAsync,
    concurrency = Math.min(Math.max(1, availableParallelism()), 8),
  } = options;
  validateConcurrency(concurrency);
  const { command } = invocation;
  const commandOptions = graphCommandOptions(invocation);
  const union = projectBuildCommand(command);
  if (role === "worker-none" && union.target === undefined)
    throw new TlsProviderGraphError(command, [
      "a worker-none gate needs a selection that names its wasm target",
    ]);
  const selections = [union];
  if (options.perPackage === true)
    selections.push(
      ...perPackageSelections(union, await workspaceMembersAsync(runner, commandOptions)),
    );
  const tasks = selections.flatMap((selection) => {
    const targets =
      selection.target !== undefined || role === "worker-none" ? [undefined] : nativeTargets;
    return targets.map((target) => ({ selection, target }));
  });
  const runTask = async ({ selection, target }: (typeof tasks)[number]) => {
    const label = describe(selection, target);
    const result = await runner(
      ["cargo", "tree", ...cargoTreeArguments(selection, target)],
      commandOptions,
    );
    const violations =
      result.status !== 0
        ? [`${label} exited ${result.status}: ${result.stderr.trim()}`]
        : graphViolations(parseCargoTree(result.stdout), role, selectionRoots(selection)).map(
            (violation) => `${label}: ${violation}`,
          );
    return { label, violations };
  };
  // Metadata already warmed rustup for per-package checks. Otherwise let the first
  // tree finish installing missing toolchain components before another tree starts.
  const first = tasks[0];
  const outcomes =
    options.perPackage !== true && tasks.length > 1 && first !== undefined
      ? [await runTask(first), ...(await mapWithConcurrency(tasks.slice(1), concurrency, runTask))]
      : await mapWithConcurrency(tasks, concurrency, runTask);
  const violations = outcomes.flatMap((outcome) => outcome.violations);
  if (violations.length > 0) throw new TlsProviderGraphError(command, violations);
  return { invocation, role, checked: outcomes.map((outcome) => outcome.label) };
};

export async function runGatedBuildAsync<Result>(
  invocation: BuildInvocation,
  role: GraphRole,
  build: (invocation: BuildInvocation) => Promise<Result> | Result,
  gate: AsyncGraphGate = assertTlsProviderGraphAsync,
  options: AsyncGraphGateOptions = {},
): Promise<Result> {
  const snapshot: BuildInvocation = {
    command: [...invocation.command],
    ...(invocation.cwd === undefined ? {} : { cwd: invocation.cwd }),
    ...(invocation.env === undefined ? {} : { env: { ...invocation.env } }),
  };
  const approval = await gate(snapshot, role, options);
  if (approval.role !== role || !isDeepStrictEqual(approval.invocation, snapshot))
    throw new Error(
      `TLS provider graph approval does not match the build it would run: ${snapshot.command.join(" ")}`,
    );
  return await build(snapshot);
}

function usage(): number {
  console.error(
    "usage: assert-tls-provider-graph.ts <native-tls|native-no-ring|worker-none> [--per-package] -- <command…>\n" +
      "       assert-tls-provider-graph.ts artifacts <cargo-json-lines> <root-package>…\n" +
      "       assert-tls-provider-graph.ts source-rule",
  );
  return 2;
}

export async function main(
  arguments_: readonly string[] = process.argv.slice(2),
  runner: CommandRunner = runUngatedProcess,
  asyncRunner: AsyncCommandRunner = runner === runUngatedProcess
    ? runUngatedProcessAsync
    : async (command, options) => runner(command, options),
): Promise<number> {
  const [first, ...rest] = arguments_;
  try {
    if (first === "artifacts") {
      const [file, ...roots] = rest;
      if (file === undefined || roots.length === 0) return usage();
      const names = workspacePackageNames(runner);
      const summary = checkProductionBuildArtifacts(readFileSync(file, "utf8"), names, roots);
      console.log(summary);
      return 0;
    }
    if (first === "source-rule") {
      if (rest.length !== 0) return usage();
      console.log(checkInstallDefaultSourceRule(process.cwd(), runner));
      return 0;
    }
    if (first === undefined || !isGraphRole(first)) return usage();
    const separator = rest.indexOf("--");
    const flags = separator === -1 ? rest : rest.slice(0, separator);
    const command = separator === -1 ? [] : rest.slice(separator + 1);
    if (command.length === 0 || flags.some((flag) => flag !== "--per-package")) return usage();
    const approval = await assertTlsProviderGraphAsync({ command }, first, {
      perPackage: flags.includes("--per-package"),
      runner: asyncRunner,
    });
    console.log(
      `TLS provider graph ${first} holds for ${command.join(" ")} (${approval.checked.length} selections)`,
    );
    return 0;
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    return 1;
  }
}

if (import.meta.main) process.exitCode = await main();
