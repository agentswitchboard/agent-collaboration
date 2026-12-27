import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { z } from "zod";
import type { Target } from "../observations/features/target.ts";
import { readJson, sha512 } from "./release-schemas.ts";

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
export interface BinaryInspector {
  readonly hash: (file: string) => string;
  readonly runningHost: (target: Target, run: RunCommand) => string;
}
const manifest = z.object({ mcp: z.object({ session: z.object({ url: z.url() }) }) });
export function runningHost(target: Target, run: RunCommand): string {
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
  if (!path || !inode || String(statSync(path, { bigint: true }).ino) !== inode)
    throw new Error("Cannot match running Host executable to its live inode");
  return path;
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
interface Candidate {
  readonly routerDir: string;
  readonly routerBinary: string;
  readonly target: Target;
  readonly run: RunCommand;
  readonly inspector: BinaryInspector;
}
export function verifyCandidate(input: Candidate): {
  expectedRouterBinarySha512: string;
  cliBinarySha512: string;
  runningHostBinarySha512: string;
} {
  const { routerDir, routerBinary, target, run, inspector } = input;
  const useGc = process.env.PATH?.split(delimiter).some((dir) => existsSync(join(dir, "cargo-gc")));
  const release = resolve(routerDir, "target/release/codex-router") === routerBinary;
  const build = run(routerDir, "cargo", [
    ...(useGc ? ["gc"] : []),
    "build",
    "-p",
    "codex-router-cli",
    "-p",
    "agent-collaboration",
    ...(release ? ["--release"] : []),
    "--locked",
    "--message-format=json-render-diagnostics",
  ]);
  const executables = builtExecutables(checked("cargo build", build));
  const router = executables.get("codex-router");
  const cli = executables.get("agent-collaboration");
  if (!router || !cli || realpathSync(routerBinary) !== realpathSync(router))
    throw new Error("--router-binary must be produced by this build");
  checked(
    "debug signing",
    run(routerDir, "scripts/cargo_debug_signing_runner.sh", ["--sign-only", router, cli]),
  );
  const expectedRouterBinarySha512 = inspector.hash(router);
  const cliBinarySha512 = inspector.hash(cli);
  if (inspector.hash(target.cli) !== cliBinarySha512)
    throw new Error("target.cli differs from candidate");
  const runningHostBinarySha512 = inspector.hash(inspector.runningHost(target, run));
  if (runningHostBinarySha512 !== expectedRouterBinarySha512)
    throw new Error("Running Host differs from candidate");
  return { expectedRouterBinarySha512, cliBinarySha512, runningHostBinarySha512 };
}
