import { execFile } from "node:child_process";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import type { CallerHarness, Target } from "./target.ts";

const callerSchema = z.looseObject({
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

const callerHarnessEnvVars = {
  claude: "CLAUDE_CODE_SESSION_ID",
  codex: "CODEX_THREAD_ID",
  cursor: "CURSOR_CONVERSATION_ID",
  antigravity: "ANTIGRAVITY_CONVERSATION_ID",
} as const satisfies Record<CallerHarness, string>;

const ambientSessionEnvVars: readonly string[] = [
  "SWITCHBOARD_SESSION_ID",
  ...Object.values(callerHarnessEnvVars),
];

export function callerEnvironment(
  callerSessionId: string | undefined,
  callerHarness?: CallerHarness,
  baseEnv: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv {
  if (callerSessionId === undefined) return baseEnv;
  const env: NodeJS.ProcessEnv = { ...baseEnv };
  for (const name of ambientSessionEnvVars) {
    delete env[name];
  }
  if (callerHarness !== undefined) {
    env[callerHarnessEnvVars[callerHarness]] = callerSessionId;
  } else {
    env["SWITCHBOARD_SESSION_ID"] = callerSessionId;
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
          env: callerEnvironment(this.target.callerSessionId, this.target.callerHarness),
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
    const { machineId, sessionId } = answer.result.record.dmAddress;
    return { address: { machineId, sessionId }, routerVersion: answer.serviceVersion };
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
