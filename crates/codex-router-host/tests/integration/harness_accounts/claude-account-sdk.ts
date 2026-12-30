// Account tests use the ordinary SDK fixture and observe the configuration each process received.
import { appendFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { query as sdkQuery } from "../../../../../providers/claude-sdk/fake-sdk.ts";
import {
  fileAppears,
  startReleaseBarrier,
} from "../../../../../verification/fixtures/release-barrier.ts";

export * from "../../../../../providers/claude-sdk/fake-sdk.ts";

type Scenario = { fail?: boolean; resetsAt?: number; holdLoad?: string; holdReport?: string };
let scenario: Scenario;
let profile: string | undefined;

export function configure(receipt: string, config: Scenario): void {
  scenario = config;
  const environment = Object.entries(process.env)
    .filter(
      ([key]) =>
        ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CONFIG_DIR"].includes(key) ||
        /^(NEXTEST|CARGO)/.test(key),
    )
    .map(([name, value]) => {
      if (name.startsWith("ANTHROPIC_"))
        return [
          name,
          value === "proxy-canary" || value === "http://127.0.0.1:9/anthropic"
            ? value
            : "unexpected",
        ];
      return [name, name === "CLAUDE_CONFIG_DIR" ? value : "present"];
    });
  writeFileSync(receipt, JSON.stringify(environment), { mode: 0o600 });
  if (config.fail) throw Error("SDK fixture initialization failed");
  const dir = process.env.CLAUDE_CONFIG_DIR;
  if (dir && resolve(dir).startsWith(join(dirname(receipt), "accounts", "claude") + "/")) {
    profile = dir;
    appendFileSync(join(dir, "imports"), process.pid + "\n");
  }
}

async function hold(path: string, line: string): Promise<void> {
  startReleaseBarrier(path);
  appendFileSync(path, line + "\n");
  await fileAppears(path + ".release");
}

function promptText(input: unknown): string {
  if (!input || typeof input !== "object" || !("message" in input))
    throw Error("invalid SDK prompt");
  const message = input.message;
  if (!message || typeof message !== "object" || !("content" in message))
    throw Error("invalid SDK message");
  if (typeof message.content === "string") return message.content;
  if (!Array.isArray(message.content)) throw Error("expected content blocks");
  return message.content
    .map((block: unknown) =>
      block && typeof block === "object" && "text" in block ? block.text : "",
    )
    .join("");
}

async function* observeInputs(
  prompt: AsyncIterable<unknown>,
  sessionId: string,
  dir: string,
): AsyncGenerator<unknown> {
  for await (const input of prompt) {
    const text = promptText(input);
    appendFileSync(join(dir, "prompts"), JSON.stringify({ sessionId, text }) + "\n");
    appendFileSync(join(dir, "turns"), sessionId + "\n");
    if (scenario.holdReport) await hold(scenario.holdReport, sessionId);
    yield input;
  }
}

async function* reportLimits(stream: AsyncIterable<unknown>): AsyncGenerator<unknown> {
  for await (const event of stream) {
    if (
      scenario.resetsAt &&
      event &&
      typeof event === "object" &&
      "type" in event &&
      event.type === "result"
    ) {
      yield {
        type: "rate_limit_event",
        rate_limit_info: {
          status: "rejected",
          rateLimitType: "five_hour",
          resetsAt: scenario.resetsAt,
        },
      };
    }
    yield event;
  }
}

function isQuery(
  stream: object,
): stream is AsyncIterable<unknown> & { initializationResult(): unknown } {
  return (
    Symbol.asyncIterator in stream &&
    typeof stream[Symbol.asyncIterator] === "function" &&
    "initializationResult" in stream &&
    typeof stream.initializationResult === "function"
  );
}

type Request = Parameters<typeof sdkQuery>[0] & {
  options: { sessionId?: string; resume?: string };
};
export function query({ prompt, options }: Request): object {
  const sessionId = options.sessionId ?? options.resume;
  if (typeof prompt === "string") return sdkQuery({ prompt, options });
  if (!profile || !sessionId) throw Error("account session must be isolated");
  appendFileSync(join(profile, "starts"), process.pid + "\n");
  const stream = sdkQuery({ prompt: observeInputs(prompt, sessionId, profile), options });
  if (!isQuery(stream)) throw Error("SDK fixture query did not supply its reader");
  return Object.assign(reportLimits(stream), stream, {
    async initializationResult(): Promise<unknown> {
      if (options.resume && scenario.holdLoad) await hold(scenario.holdLoad, "load");
      return stream.initializationResult();
    },
  });
}
