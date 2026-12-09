import { constants } from "node:os";
import { spawnSync } from "node:child_process";

/**
 * The raw process spawner under `process-command.ts`'s gated `runProcess`.
 *
 * Only `process-command.ts` and the TLS provider graph gate (which runs read-only `cargo tree`
 * and `cargo metadata` with it) may import this module; `check-tls-provider-drift.ts` fails
 * on any other importer, so no tooling compiles Rust without the gate.
 */

export interface CommandOptions {
  readonly cwd?: string;
  readonly env?: NodeJS.ProcessEnv;
  readonly inherit?: boolean;
}

export interface CommandResult {
  readonly status: number;
  readonly stdout: string;
  readonly stderr: string;
}

export type CommandRunner = (command: readonly string[], options: CommandOptions) => CommandResult;

export const runUngatedProcess: CommandRunner = (command, options): CommandResult => {
  const [executable, ...arguments_] = command;
  if (executable === undefined) throw new Error("command must name an executable");
  const result = spawnSync(executable, arguments_, {
    ...options,
    encoding: "utf8",
    stdio: options.inherit ? "inherit" : ["inherit", "pipe", "pipe"],
    maxBuffer: Number.MAX_SAFE_INTEGER,
  });
  if (result.error !== undefined) throw result.error;
  return {
    status: result.status ?? (result.signal === null ? 1 : -constants.signals[result.signal]),
    stdout: (result.stdout ?? "").replace(/\r\n|\r/g, "\n"),
    stderr: (result.stderr ?? "").replace(/\r\n|\r/g, "\n"),
  };
};
