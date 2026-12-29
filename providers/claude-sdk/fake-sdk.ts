import { z } from "zod";
import type {
  Options as SdkOptions,
  SDKControlInitializeResponse,
  SDKSessionStateChangedMessage,
  SDKSystemMessage,
  ModelInfo,
  PermissionMode,
  Query,
} from "../../verification/node_modules/.pnpm/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
type Json = Record<string, unknown>;
export function resolveSettings({ cwd }: { cwd: string }): object {
  if (cwd === "/settings-threw") throw Error("could not read settings");
  return {
    machinePolicy: { didNotLoad: cwd === "/policy-failed" ? ["file"] : false },
    effective: {
      permissions: { defaultMode: cwd === "/unsafe" ? "bypassPermissions" : "default" },
    },
  };
}
export function filterEscalatingDefaultMode(r: { effective: object }): object {
  return r.effective;
}
const child = "01900000-0000-7000-8000-000000000099";
export function forkSession(): object {
  return { sessionId: child };
}
export function deleteSession(): void {}
export function renameSession(): void {}
export function getSessionMessages(): object[] {
  return [
    { type: "assistant", uuid: child, message: { content: [{ type: "text", text: "history" }] } },
  ];
}
const models: ModelInfo[] = [
  {
    value: "haiku",
    displayName: "Haiku",
    description: "test",
    supportedEffortLevels: ["low", "high"],
    supportsFastMode: true,
  },
  {
    value: "sonnet",
    displayName: "Sonnet",
    description: "test",
    supportedEffortLevels: ["low", "high"],
    supportsFastMode: true,
  },
];
type Options = Pick<
  SdkOptions,
  | "cwd"
  | "model"
  | "permissionMode"
  | "pluginDelivery"
  | "mcpServersDelivery"
  | "maxTurns"
  | "permissionPrompts"
  | "persistSession"
  | "mcpServers"
  | "canUseTool"
  | "effort"
>;
type View = Pick<
  SDKControlInitializeResponse,
  "commands" | "models" | "account" | "mcp_servers_applied" | "plugins_applied" | "fast_mode_state"
>;
type Current = { mode: PermissionMode; model: string; effort: SdkOptions["effort"] };
function* orphanedTurn(): Generator<
  Pick<SDKSessionStateChangedMessage, "type" | "subtype" | "state">
> {
  for (const state of ["running", "requires_action", "idle"] as const)
    yield { type: "system", subtype: "session_state_changed", state };
}
export function query({
  prompt,
  options: o,
}: {
  prompt: AsyncIterable<unknown> | string;
  options: Options;
}): object {
  if (typeof prompt === "string") {
    if (
      o.permissionMode !== "plan" ||
      o.maxTurns !== 1 ||
      o.permissionPrompts !== "none" ||
      o.persistSession !== false ||
      Object.keys(o.mcpServers ?? {}).length
    )
      throw Error("unsafe fork");
    return Object.assign(
      (async function* (): AsyncGenerator<Json> {
        if (prompt === "fail") throw Error("failed");
        yield { type: "result", subtype: "success", result: "side answer", is_error: false };
      })(),
      { close(): void {} },
    );
  }
  if (
    o.pluginDelivery !== "initialize" ||
    o.mcpServersDelivery !== "initialize" ||
    o.cwd === "/settings-threw" ||
    o.cwd === "/policy-failed" ||
    (o.cwd === "/unsafe" && o.permissionMode !== "plan" && o.permissionMode !== "default")
  )
    throw Error("bad launch");
  let model = o.model ?? "haiku",
    fast = false,
    mode = o.permissionMode ?? "default",
    effort = o.effort;
  const signal = new AbortController();
  const init = (): View => ({
    models,
    commands: [],
    account: {},
    mcp_servers_applied: true,
    plugins_applied: true,
    fast_mode_state: fast ? "on" : "off",
  });
  return Object.assign(
    run(prompt, o, signal, () => ({ mode, model, effort })),
    {
      initializationResult: init,
      reinitialize: init,
      supportedModels: (): object[] => models,
      getContextUsage: (): object => ({ model }),
      setModel(m: string): void {
        model = m;
      },
      setPermissionMode(m: PermissionMode): object {
        mode = m;
        return { mode };
      },
      applyFlagSettings(p: Parameters<Query["applyFlagSettings"]>[0]): void {
        if ("effortLevel" in p) effort = p.effortLevel ?? undefined;
        if ("fastMode" in p) fast = p.fastMode === true;
      },
      rewindFiles: (): object => ({ canRewind: true }),
      interrupt: (): object => {
        signal.abort();
        return { still_queued: [] };
      },
      close(): void {
        signal.abort();
      },
    },
  );
}
async function* run(
  stream: AsyncIterable<unknown>,
  o: Options,
  signal: AbortController,
  current: () => Current,
): AsyncGenerator<Json> {
  let held: string | undefined;
  if (o.cwd === "/early")
    yield { type: "system", subtype: "init", permissionMode: "bypassPermissions" };
  for await (const raw of stream) {
    if (!o.canUseTool) throw Error("missing tool callback");
    const { uuid, message, priority } = input.parse(raw);
    const text = typeof message.content === "string" ? message.content : message.content[0]?.text;
    if (held && priority !== "now") throw Error("steer interrupted");
    yield initEvent(current(), text);
    if (text === "orphan") {
      yield* orphanedTurn();
      continue;
    }
    yield { type: "stream_event", event: { delta: { type: "text_delta", text: "part" } } };
    if (text === "hold") {
      held = uuid;
      continue;
    }
    if (text === "unsafe-status") {
      yield { type: "system", subtype: "status", permissionMode: "bypassPermissions" };
      continue;
    }
    let result = "done";
    if (text === "router" || text === "external") {
      result = JSON.stringify(
        await o.canUseTool(
          "mcp__router__inspect",
          {},
          {
            requestId: uuid,
            toolUseID: uuid,
            signal: signal.signal,
            mcpServer: { name: "router", source: text === "router" ? "dynamic" : "project" },
          },
        ),
      );
    }
    if (text === "ask" || text === "question") {
      const question = text === "question";
      const input = askInput(question);
      const decision = await o.canUseTool(question ? "AskUserQuestion" : "Bash", input, {
        requestId: uuid,
        signal: signal.signal,
        toolUseID: uuid,
      });
      result = JSON.stringify(decision);
    }
    if (text === "/compact")
      yield {
        type: "system",
        subtype: "compact_boundary",
        compact_metadata: { trigger: "manual" },
      };
    yield {
      type: "assistant",
      uuid,
      user_message_uuid: uuid,
      message: {
        id: uuid,
        model: "sonnet",
        content: [
          { type: "thinking", thinking: "reason" },
          { type: "text", text: result },
          { type: "tool_use", name: "Bash", id: uuid, input: { command: "echo hi" } },
        ],
      },
    };
    yield {
      type: "user",
      message: { content: [{ type: "tool_result", tool_use_id: uuid, content: "hi" }] },
      tool_use_result: { stdout: "hi" },
    };
    yield {
      type: "result",
      subtype: "success",
      result,
      is_error: false,
      total_cost_usd: 0.02,
      modelUsage: { sonnet: {} },
      structured_output: { ok: true },
      usage: { input_tokens: 1, output_tokens: 2 },
      user_message_uuids: held ? [held, uuid] : [uuid],
    };
    held = undefined;
    yield { type: "system", subtype: "session_state_changed", state: "idle" };
  }
}

const input = z.object({
  uuid: z.string(),
  message: z.object({
    content: z.union([z.string(), z.array(z.object({ text: z.string() }))]),
  }),
  priority: z.string().optional(),
});

function askInput(question: boolean): Json {
  return question
    ? {
        questions: [
          {
            header: "Color",
            question: "Color?",
            multiSelect: false,
            options: [
              { label: "Blue", description: "Sky" },
              { label: "Red", description: "Fire" },
            ],
          },
        ],
      }
    : { command: "echo hello" };
}

function initEvent({ mode, model, effort }: Current, text: string | undefined): Json {
  return {
    type: "system",
    subtype: "init",
    model,
    permissionMode: text === "unsafe-init" ? "bypassPermissions" : mode,
    tools: [],
    skills: [],
    plugins: [],
    slash_commands: [],
    mcp_servers: [],
    effort: effort ?? "high",
    fast_mode_state: "off",
  } satisfies Pick<
    SDKSystemMessage,
    | "type"
    | "subtype"
    | "model"
    | "permissionMode"
    | "tools"
    | "skills"
    | "plugins"
    | "slash_commands"
    | "mcp_servers"
    | "effort"
    | "fast_mode_state"
  >;
}
