import { gatedRunner } from "./tls-build-gate.ts";
import {
  runUngatedProcess,
  type CommandOptions,
  type CommandResult,
  type CommandRunner,
} from "./ungated-process.ts";

export type { CommandOptions, CommandResult, CommandRunner } from "./ungated-process.ts";

/**
 * Runs a process. A `cargo` or `worker-build` command that compiles first passes the TLS
 * provider graph gate with this exact argv, working directory and environment
 * (pq-cryptography/DEL-03 F8); an unrecognised `cargo` verb is refused.
 */
export const runProcess: CommandRunner = gatedRunner(runUngatedProcess);

export function runCommands(
  commands: readonly (readonly string[])[],
  options: CommandOptions,
  runner: CommandRunner,
): number {
  for (const command of commands) {
    const result = runner(command, options);
    if (result.status !== 0) return result.status;
  }
  return 0;
}

export function runChecked(
  command: readonly string[],
  options: CommandOptions = {},
  runner: CommandRunner = runProcess,
): string {
  console.log(`$ ${command.join(" ")}`);
  const result: CommandResult = runner(command, options);
  if (result.status !== 0)
    throw new Error(`${command.join(" ")} exited ${result.status}: ${result.stderr.trim()}`);
  return result.stdout.trim();
}
