// The check before a run's first prompt. The same Claude program, with the same environment and
// settings folder, names its tool servers and shows its start hooks. Its model address is dead and
// it is sent no message, so no turn can run.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { z } from "zod";
import { runtimeClock } from "../../runtime/runtime-plan.ts";
import { isProductionServer } from "./router-server-names.ts";

const DEADLINE_MS = 45_000;
const REQUEST_ID = "offered-servers";
const lineSchema = z.looseObject({ type: z.string(), subtype: z.string().optional() });
const hookSchema = z.looseObject({ hook_event: z.string() });
const answerSchema = z.looseObject({
  response: z.looseObject({
    subtype: z.literal("success"),
    request_id: z.literal(REQUEST_ID),
    response: z.looseObject({
      mcpServers: z.array(z.looseObject({ name: z.string(), urlHost: z.string().optional() })),
    }),
  }),
});

export interface ClaudeStart {
  readonly servers: readonly { readonly name: string; readonly urlHost: string | null }[];
  /** The event of each hook that ran. */
  readonly hooks: readonly string[];
}

/** Claude waits for its start hooks and leaves when its input ends, so its exit ends the check. */
export async function observeClaudeStart(input: {
  readonly claude: string;
  readonly environment: NodeJS.ProcessEnv;
  readonly workingDirectory: string;
}): Promise<ClaudeStart> {
  const child = spawn(
    input.claude,
    ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"],
    {
      cwd: input.workingDirectory,
      env: {
        ...input.environment,
        ANTHROPIC_BASE_URL: "http://127.0.0.1:1",
        ANTHROPIC_AUTH_TOKEN: "none",
      },
      stdio: ["pipe", "pipe", "ignore"],
    },
  );
  const deadline = runtimeClock.deadline(DEADLINE_MS, "Claude did not name its servers in time");
  const stop = (): void => void child.kill("SIGKILL");
  deadline.signal.addEventListener("abort", stop, { once: true });
  const exited = once(child, "exit");
  const hooks: string[] = [];
  let servers: ClaudeStart["servers"] | null = null;
  try {
    await once(child, "spawn");
    const request = {
      type: "control_request",
      request_id: REQUEST_ID,
      request: { subtype: "mcp_status" },
    };
    child.stdin.write(`${JSON.stringify(request)}\n`);
    for await (const text of createInterface({ input: child.stdout })) {
      const value: unknown = JSON.parse(text);
      const line = lineSchema.parse(value);
      if (line.subtype === "hook_started") hooks.push(hookSchema.parse(value).hook_event);
      if (line.type !== "control_response") continue;
      servers = answerSchema.parse(value).response.response.mcpServers.map(({ name, urlHost }) => ({
        name,
        urlHost: urlHost ?? null,
      }));
      child.stdin.end();
    }
    await exited;
    deadline.signal.throwIfAborted();
  } finally {
    deadline.release();
    if (child.exitCode === null && child.signalCode === null) stop();
  }
  if (servers === null) throw new Error("Claude ended without naming its tool servers");
  return { servers, hooks };
}

/**
 * Why this Claude is not isolated; empty when it is. The settings folder is new, so every server in
 * it is someone else's: the debug Router's own servers arrive only with a Session.
 */
export function claudeStartProblems(start: ClaudeStart): string[] {
  return [
    ...start.servers.map(({ name, urlHost }) =>
      isProductionServer(name, urlHost)
        ? `offered the production Router: ${name}`
        : `offered a tool server from settings: ${name}`,
    ),
    ...start.hooks.map((event) => `ran a ${event} hook`),
  ];
}
