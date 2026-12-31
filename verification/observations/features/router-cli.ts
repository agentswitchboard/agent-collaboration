import { execFile } from "node:child_process";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import type { Target } from "./target.ts";

const callerSchema = z.looseObject({
  serviceId: z.string().min(1),
  dmAddress: z.looseObject({ machineId: z.string(), sessionId: z.string() }),
});
const whoamiSchema = z.looseObject({
  serviceVersion: z.string(),
  result: z.looseObject({ record: callerSchema }),
});

export interface SessionAddress {
  readonly machineId: string;
  readonly sessionId: string;
}

export interface Caller {
  readonly address: SessionAddress;
  readonly serviceId: string;
  readonly routerVersion: string;
}

/** The last JSON line is the answer; earlier lines only announce operation ids. */
export function lastJsonLine(output: string): unknown {
  const line = output
    .split("\n")
    .map((text) => text.trim())
    .filter((text) => text.startsWith("{"))
    .at(-1);
  if (line === undefined) return undefined;
  return JSON.parse(line);
}

/** A command that did not do its work: what the Router said, and its whole answer. */
export class RouterRefusal extends Error {
  readonly answer: unknown;

  constructor(message: string, answer: unknown) {
    super(message);
    this.answer = answer;
  }
}

/** The words that explain a refusal, the innermost last, wherever the answer keeps them. */
export function reasonsIn(value: unknown, found: string[] = []): string[] {
  if (typeof value !== "object" || value === null) return found;
  for (const [name, child] of Object.entries(value)) {
    if (typeof child === "string" && /^(?:message|reason)$/u.test(name)) found.push(child);
    else reasonsIn(child, found);
  }
  return found;
}

export function refusalFrom(stdout: string, stderr: string): RouterRefusal {
  const answer = lastJsonLine(stdout);
  const reasons = reasonsIn(answer);
  const lastLine = stdout.split("\n").findLast((line) => line.trim() !== "") ?? "";
  const text = reasons.length > 0 ? reasons.join("; ") : `${stderr} ${lastLine}`.trim();
  return new RouterRefusal(text === "" ? "the command failed without a word" : text, answer);
}

function callerEnvironment(callerSessionId: string | undefined): NodeJS.ProcessEnv {
  if (callerSessionId === undefined) return process.env;
  const env: NodeJS.ProcessEnv = { ...process.env, SWITCHBOARD_SESSION_ID: callerSessionId };
  for (const name of [
    "ANTIGRAVITY_CONVERSATION_ID",
    "ANTIGRAVITY_ROOT_CONVERSATION_ID",
    "ANTIGRAVITY_TRAJECTORY_ID",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_THREAD_ID",
    "CURSOR_CONVERSATION_ID",
  ]) {
    delete env[name];
  }
  return env;
}

export class RouterCli {
  readonly target: Target;

  constructor(target: Target) {
    this.target = target;
  }

  /** Runs a command and returns its answer, or throws with what the Router said. */
  call(args: readonly string[], timeoutSeconds = 60): Promise<unknown> {
    return this.text([...args, "--json"], timeoutSeconds).then(lastJsonLine);
  }

  text(args: readonly string[], timeoutSeconds = 60): Promise<string> {
    const service =
      this.target.serviceDirectory === undefined
        ? []
        : ["--service-directory", this.target.serviceDirectory];
    return new Promise((resolve, reject) => {
      const child = execFile(
        this.target.cli,
        [...args, ...service],
        {
          timeout: timeoutSeconds * 1000,
          maxBuffer: 64 * 1024 * 1024,
          env: callerEnvironment(this.target.callerSessionId),
        },
        (error, stdout, stderr) => {
          if (error === null) resolve(stdout);
          else if (error.killed === true) {
            reject(new Error(`no answer within ${timeoutSeconds} s`));
          } else reject(refusalFrom(stdout, stderr));
        },
      );
      child.stdin?.end();
    });
  }

  async caller(): Promise<Caller> {
    const answer = whoamiSchema.parse(await this.call(["whoami"]));
    const { serviceId, dmAddress } = answer.result.record;
    const { machineId, sessionId } = dmAddress;
    return { address: { machineId, sessionId }, serviceId, routerVersion: answer.serviceVersion };
  }
}

/** Asks again every few seconds until `read` finds something; fails with `what` at the end. */
export async function waitFor<T>(
  what: string,
  seconds: number,
  read: () => Promise<T | undefined>,
): Promise<T> {
  const end = runtimeClock.monotonicNow() + seconds * 1000;
  for (;;) {
    const found = await read();
    if (found !== undefined) return found;
    if (runtimeClock.monotonicNow() >= end) throw new Error(`${what} within ${seconds} s`);
    await runtimeClock.delay(5_000);
  }
}
