// The executable Route A gives the debug Host in place of `agy`. The Router builds the agent's
// arguments itself and clears its environment, so nothing the ACP gate needs could reach it that
// way. The launcher file carries those paths instead. `acp` goes through the gate; every other
// command (`login --status`, `usage --json`) goes straight to the agent.
//
// It replaces its own process and prints nothing, so the agent keeps the Router's stdio, signals,
// process group and exit code. The Router reads those replies exactly as `agy` gives them.
import { appendFileSync, readFileSync } from "node:fs";
import { join } from "node:path";

export interface LauncherBinding {
  /** The real agent, or a scripted one when it is a TypeScript file. */
  readonly agent: string;
  readonly gate: string;
  /** Names this Host lifetime's capture directory; the launcher itself never changes. */
  readonly captureFile: string;
}

/** agy reads flags with Go's flag package, so one dash means the same as two. */
const FULL_ACCESS = /^--?dangerously-skip-permissions(=|$)/;

export const isScriptedAgent = (agent: string): boolean => agent.endsWith(".ts");

/** The command the launcher becomes, program first. Only `acp` is observed or refused. */
export function launchedCommand(
  binding: LauncherBinding,
  arguments_: readonly string[],
): readonly string[] {
  const agent = isScriptedAgent(binding.agent)
    ? [process.execPath, binding.agent, ...arguments_]
    : [binding.agent, ...arguments_];
  if (arguments_[0] !== "acp") return agent;
  const capture = readFileSync(binding.captureFile, "utf8");
  const refused = arguments_.some((argument) => FULL_ACCESS.test(argument));
  // The Router chose these arguments, so they are the evidence of which profile was used.
  appendFileSync(
    join(capture, "agent-launches.jsonl"),
    `${JSON.stringify({ arguments: arguments_, refused })}\n`,
    { mode: 0o600 },
  );
  if (refused) throw new Error("the Router launched Antigravity with its permission checks off");
  return [process.execPath, binding.gate, capture, "--", ...agent];
}

export function becomeAntigravity(binding: LauncherBinding, arguments_: readonly string[]): never {
  const command = launchedCommand(binding, arguments_);
  const [program] = command;
  if (program === undefined || process.execve === undefined)
    throw new Error("this Node cannot replace the launcher with the agent");
  return process.execve(program, command, process.env);
}

/** The launcher file. One interpreter flag only, because Linux passes a shebang's rest as one. */
export function launcherSource(binding: LauncherBinding): string {
  if (/\s/.test(process.execPath)) throw new Error("the Node path cannot stand in a shebang");
  return [
    `#!${process.execPath} --no-warnings`,
    `import { becomeAntigravity } from ${JSON.stringify(import.meta.url)};`,
    `becomeAntigravity(${JSON.stringify(binding)}, process.argv.slice(2));`,
    "",
  ].join("\n");
}
