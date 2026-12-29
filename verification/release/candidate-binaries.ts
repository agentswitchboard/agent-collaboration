import { spawnSync } from "node:child_process";
import { readFileSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "smol-toml";
import { z } from "zod";
import type { Target } from "../observations/features/target.ts";
import {
  assertTlsProviderGraph,
  runGatedBuild,
  type GraphGate,
} from "../tooling/assert-tls-provider-graph.ts";
import {
  buildReceiptSchema,
  commitSchema,
  versionSchema,
  readJson,
  sha512,
  type BuildReceipt,
} from "./release-schemas.ts";

export interface CommandResult {
  readonly status: number;
  readonly stdout: string;
  readonly stderr: string;
}
export type RunCommand = (cwd: string, command: string, args: readonly string[]) => CommandResult;
export const runCommand: RunCommand = (cwd, command, args) => {
  const result = spawnSync(command, args, { cwd, encoding: "utf8", maxBuffer: 128 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status === null) throw new Error(command + " interrupted: " + result.signal);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
};
export function checked(command: string, result: CommandResult): string {
  if (result.status !== 0)
    throw new Error(command + " exited " + result.status + ": " + result.stderr);
  return result.stdout;
}
interface LiveExecutable {
  readonly path: string;
  readonly inode: string;
}
function fileInode(path: string): string {
  return String(statSync(path, { bigint: true }).ino);
}
export interface BinaryInspector {
  readonly hash: (file: string) => string;
  readonly runningHost: (target: Target, run: RunCommand) => LiveExecutable;
}
const manifest = z.object({ mcp: z.object({ session: z.object({ url: z.url() }) }) });
export function runningHost(target: Target, run: RunCommand): LiveExecutable {
  const service =
    target.serviceDirectory ?? join(homedir(), ".codex-router", "agent-communication");
  const endpoint = new URL(readJson(join(service, "service.json"), manifest).mcp.session.url);
  if (!["localhost", "127.0.0.1", "[::1]"].includes(endpoint.hostname) || !endpoint.port)
    throw new Error("Expected local MCP port");
  const lookup = run(service, "lsof", ["-nP", "-iTCP:" + endpoint.port, "-sTCP:LISTEN", "-Fp"]);
  // No matching sockets gives exit 1 with no output. Preserve other lsof errors.
  const noMatch = lookup.status === 1 && !lookup.stdout && !lookup.stderr;
  const listeners = noMatch ? "" : checked("lsof", lookup);
  // macOS also emits descriptor records. Several sockets can belong to one Host.
  const pids = new Set<string>();
  for (const line of listeners.split("\n")) {
    const match = /^p(\d+)$/u.exec(line);
    if (match?.[1]) pids.add(match[1]);
  }
  const [pid] = pids;
  if (!pid || pids.size !== 1) throw new Error("Cannot identify one listening Host");
  // A rebuild can replace the pathname while the old inode is still serving.
  const text = checked("lsof", run(service, "lsof", ["-p", pid, "-a", "-d", "txt", "-Ffin"]));
  const first = text.split(/^ftxt$/mu)[1];
  const path = first?.match(/^n(\/.+)$/mu)?.[1];
  const inode = first?.match(/^i(\d+)$/mu)?.[1];
  if (!path || !inode || fileInode(path) !== inode)
    throw new Error("Cannot match running Host executable to its live inode");
  return { path, inode };
}
export const localInspector: BinaryInspector = {
  hash: (file) => sha512(readFileSync(file)),
  runningHost,
};

const artifact = z.object({
  reason: z.literal("compiler-artifact"),
  target: z.object({ name: z.string(), kind: z.array(z.string()) }),
  executable: z.string(),
});
function builtExecutables(output: string): Map<string, string> {
  const executables = new Map<string, string>();
  for (const message of output.split("\n")) {
    if (!message.startsWith("{")) continue;
    const parsed = artifact.safeParse(JSON.parse(message));
    if (parsed.success && parsed.data.target.kind.includes("bin"))
      executables.set(parsed.data.target.name, parsed.data.executable);
  }
  return executables;
}
const cargoManifest = z.object({
  workspace: z.object({ package: z.object({ version: versionSchema }) }),
});
export function changedPaths(status: string): string[] {
  return status
    .split("\n")
    .filter(Boolean)
    .map((line) => line.slice(3));
}

function checkoutStatus(directory: string, run: RunCommand) {
  const status = checked(
    "git status",
    run(directory, "git", ["status", "--porcelain", "--untracked-files=all"]),
  );
  return {
    dirty: status !== "",
    status,
    commit: commitSchema.parse(checked("git", run(directory, "git", ["rev-parse", "HEAD"])).trim()),
  };
}

export function checkout(directory: string, run: RunCommand): { commit: string; dirty: boolean } {
  const { dirty, commit } = checkoutStatus(directory, run);
  return { dirty, commit };
}

export function workspaceVersion(routerDir: string): string {
  return cargoManifest.parse(parse(readFileSync(join(routerDir, "Cargo.toml"), "utf8"))).workspace
    .package.version;
}

interface CandidateContext {
  readonly routerDir: string;
  readonly run: RunCommand;
  readonly inspector: BinaryInspector;
  readonly allowDirty: boolean;
}
interface PrepareInput extends CandidateContext {
  readonly routerBinary: string;
  readonly now: () => number;
  readonly gate?: GraphGate;
}

export function prepareCandidateBuild(input: PrepareInput): BuildReceipt {
  const { routerDir, routerBinary, run, inspector, allowDirty, now } = input;
  const before = checkout(routerDir, run);
  if (before.dirty && !allowDirty) throw new Error("Dirty Router checkout");
  const routerVersion = workspaceVersion(routerDir);
  const release = resolve(routerDir, "target/release/codex-router") === routerBinary;
  const build = runGatedBuild(
    {
      cwd: routerDir,
      command: [
        "cargo",
        "build",
        "-p",
        "codex-router-cli",
        "-p",
        "agent-collaboration",
        ...(release ? ["--release"] : []),
        "--locked",
        "--message-format=json-render-diagnostics",
      ],
    },
    "native-tls",
    ({ command }) => {
      const [executable, ...args] = command;
      if (executable === undefined) throw new Error("Missing build executable");
      return run(routerDir, executable, args);
    },
    input.gate ?? assertTlsProviderGraph,
  );
  const executables = builtExecutables(checked("cargo build", build));
  const router = executables.get("codex-router");
  const cli = executables.get("agent-collaboration");
  if (!router || !cli || realpathSync(routerBinary) !== realpathSync(router))
    throw new Error("--router-binary must be produced by this build");
  checked(
    "debug signing",
    run(routerDir, "scripts/cargo_debug_signing_runner.sh", ["--sign-only", router, cli]),
  );
  const routerBinaryPath = realpathSync(router);
  const cliBinaryPath = realpathSync(cli);
  const after = checkoutStatus(routerDir, run);
  if (before.commit !== after.commit) throw new Error("Router commit changed during build");
  if (after.dirty && !allowDirty)
    throw new Error(
      `Dirty Router checkout after build (changed: ${changedPaths(after.status).join(", ")})`,
    );
  return buildReceiptSchema.parse({
    schemaVersion: 1,
    routerCommit: before.commit,
    routerVersion,
    routerDirty: before.dirty || after.dirty,
    routerBinaryPath,
    routerBinaryInode: fileInode(routerBinaryPath),
    expectedRouterBinarySha512: inspector.hash(routerBinaryPath),
    cliBinaryPath,
    cliBinaryInode: fileInode(cliBinaryPath),
    cliBinarySha512: inspector.hash(cliBinaryPath),
    recordedAt: new Date(now()).toISOString(),
  });
}

interface VerifyInput extends CandidateContext {
  readonly routerCommit: string;
  readonly routerVersion: string;
  readonly buildReceipt: BuildReceipt;
  readonly target: Target;
}

// Rebuilding or signing here would replace the file backing the running Host.
export function verifyPreparedCandidate(input: VerifyInput): {
  expectedRouterBinarySha512: string;
  cliBinarySha512: string;
  runningHostBinarySha512: string;
} {
  const { buildReceipt, target, inspector, run } = input;
  if (buildReceipt.routerCommit !== input.routerCommit)
    throw new Error("Build receipt Router commit differs");
  if (buildReceipt.routerVersion !== input.routerVersion)
    throw new Error("Build receipt Router version differs");
  if (buildReceipt.routerDirty && !input.allowDirty) throw new Error("Dirty Router build receipt");
  const { routerBinaryPath, routerBinaryInode, expectedRouterBinarySha512, cliBinarySha512 } =
    buildReceipt;
  if (fileInode(routerBinaryPath) !== routerBinaryInode)
    throw new Error("Prepared Router inode changed");
  if (inspector.hash(routerBinaryPath) !== expectedRouterBinarySha512)
    throw new Error("Prepared Router digest changed");
  if (inspector.hash(target.cli) !== cliBinarySha512)
    throw new Error("target.cli differs from candidate");
  const live = inspector.runningHost(target, run);
  if (live.inode !== routerBinaryInode)
    throw new Error("Running Host inode differs from candidate");
  const runningHostBinarySha512 = inspector.hash(live.path);
  if (runningHostBinarySha512 !== expectedRouterBinarySha512)
    throw new Error("Running Host differs from candidate");
  return { expectedRouterBinarySha512, cliBinarySha512, runningHostBinarySha512 };
}
