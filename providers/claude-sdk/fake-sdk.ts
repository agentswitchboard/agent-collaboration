import { emptyRestore } from "./fake-empty-restore.ts";
import { TurnInterrupt, failedTurn } from "./fake-foreground.ts";
import { z } from "zod";
import type {
  Options as SdkOptions,
  SDKControlInitializeResponse,
  SDKSessionStateChangedMessage,
  SDKSystemMessage,
  ModelInfo,
  PermissionMode,
  Query,
} from "../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
type Json = Record<string, unknown>;
export function resolveSettings({ cwd }: { cwd: string }): object {
  if (cwd === "/settings-threw") throw Error("could not read settings");
  const projectBypass = cwd === "/project-unsafe";
  return {
    machinePolicy: { didNotLoad: cwd === "/policy-failed" ? ["file"] : false },
    projectBypass,
    effective: {
      permissions:
        cwd === "/no-default"
          ? {}
          : { defaultMode: cwd === "/unsafe" || projectBypass ? "bypassPermissions" : "default" },
    },
  };
}
export function filterEscalatingDefaultMode(r: {
  effective: object;
  projectBypass: boolean;
}): object {
  return r.projectBypass ? { permissions: {} } : r.effective;
}
const child = "01900000-0000-7000-8000-000000000099";
export function forkSession(): object {
  return { sessionId: child };
}
export function deleteSession(): void {}
export function renameSession(): void {}
export function getSessionMessages(id: string, options?: { dir?: string }): object[] {
  if (options?.dir === "/missing-history")
    throw Error("No conversation found with session ID: " + id);
  return [
    { type: "assistant", uuid: child, message: { content: [{ type: "text", text: "history" }] } },
  ];
}
const models: ModelInfo[] = [
  {
    value: "haiku",
    resolvedModel: "claude-haiku-5-5",
    displayName: "Haiku",
    description: "test",
    supportedEffortLevels: ["low", "high"],
    supportsFastMode: true,
  },
  {
    value: "sonnet",
    resolvedModel: "claude-sonnet-5-6",
    displayName: "Sonnet",
    description: "test",
    supportedEffortLevels: ["low", "high"],
    supportsFastMode: true,
  },
];
type Options = Pick<
  SdkOptions,
  | "settings"
  | "plugins"
  | "cwd"
  | "env"
  | "allowDangerouslySkipPermissions"
  | "sessionId"
  | "resume"
  | "additionalDirectories"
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
  | "settings"
>;
type View = Pick<
  SDKControlInitializeResponse,
  "commands" | "models" | "account" | "mcp_servers_applied" | "plugins_applied" | "fast_mode_state"
>;
type Current = { mode: PermissionMode; model: string; effort: SdkOptions["effort"] };
function* stateEvents(
  o: Options,
  ...states: SDKSessionStateChangedMessage["state"][]
): Generator<Json> {
  if (
    process.env.CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS !== "1" ||
    o.env?.CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS !== "1"
  )
    return;
  for (const state of states) yield { type: "system", subtype: "session_state_changed", state };
}

function sideQuestion(prompt: string, o: Options): object {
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

function validateLaunch(o: Options): void {
  if (
    o.pluginDelivery !== "initialize" ||
    o.mcpServersDelivery !== "initialize" ||
    o.cwd === "/settings-threw" ||
    o.cwd === "/policy-failed" ||
    o.cwd === "/project-unsafe" ||
    (o.cwd === "/auto-unavailable" && o.permissionMode !== "auto") ||
    (o.cwd === "/unsafe" && o.permissionMode !== "plan" && o.permissionMode !== "default")
  )
    throw Error("bad launch");
}

export function query({
  prompt,
  options: o,
}: {
  prompt: AsyncIterable<unknown> | string;
  options: Options;
}): object {
  if (typeof prompt === "string") return sideQuestion(prompt, o);
  validateLaunch(o);
  const failedResume = emptyRestore(o);
  if (failedResume) return failedResume;
  if (o.cwd === "/cache-lifetime") {
    const idleCompaction = typeof o.settings === "object" ? o.settings.idleCompaction : undefined;
    throw Error(
      `cache lifetime ${o.env?.CLAUDE_CODE_PROMPT_CACHE_TTL}, idle compaction ${idleCompaction}`,
    );
  }
  if (o.cwd === "/missing-session") throw Error("No conversation found for this session");
  if (o.cwd === "/auth-failure" || (o.resume && o.cwd === "/resume-auth"))
    throw Error(
      "401 Unauthorized API key: TOP_SECRET ANTHROPIC_API_KEY=MOCK_A https://user:MOCK_B@example.invalid",
    );
  if (o.cwd === "/sdk-failure" || (o.resume && o.cwd === "/resume-sdk"))
    throw Error("  SDK failure\n details\0 " + "x".repeat(700));
  let model = o.cwd === "/ignore-model" ? "sonnet" : (o.model ?? "haiku"),
    fast = o.cwd === "/empty-settings",
    mode: PermissionMode = o.cwd === "/before-plan" ? "default" : (o.permissionMode ?? "default"),
    effort = o.effort;
  let baseModelRead = false;
  const signal = new TurnInterrupt();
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
      getContextUsage: (): object => {
        if (mode === "plan") return { model: "claude-sonnet-5-6" };
        if (o.cwd === "/before-plan") {
          baseModelRead = model === "haiku";
          return { model: "claude-haiku-5-5" };
        }
        return { model };
      },
      setModel(m: string): void {
        if (o.cwd === "/empty-rejected-model") throw Error("model refused");
        if (o.cwd === "/reject-model") throw Error("model refused");
        if (m === "unsupported") throw Error("Unsupported model");
        if (m === "lost") throw Error("Model setter failed: connection refused");
        if (o.cwd !== "/ignore-model") model = m;
      },
      setPermissionMode(m: PermissionMode): object {
        if (o.cwd === "/before-plan" && !baseModelRead) throw Error("missing base model readback");
        if (m === "bypassPermissions" && o.cwd === "/bypass-disabled")
          throw Error(
            "Cannot set permission mode to bypassPermissions because it is disabled by settings",
          );
        if (m === "bypassPermissions" && o.allowDangerouslySkipPermissions !== true)
          throw Error(
            "Cannot set permission mode to bypassPermissions because the session was not launched with --dangerously-skip-permissions",
          );
        mode =
          o.cwd === "/unsafe-confirmation" ||
          (o.cwd === "/unsafe-live-confirmation" && m === "plan")
            ? "bypassPermissions"
            : m;
        if (o.cwd === "/empty-mode") mode = "plan";
        if (o.cwd === "/auto-unavailable" && m === "auto") mode = "acceptEdits";
        return { mode };
      },
      applyFlagSettings(p: Parameters<Query["applyFlagSettings"]>[0]): void {
        if (o.cwd === "/bypass-disabled" && p.fastMode) throw Error("Fast mode is not supported");
        if (o.cwd === "/bypass-disabled" && p.effortLevel === "max")
          throw Error("Invalid effort level");
        if (o.cwd === "/empty-effort" && "effortLevel" in p) throw Error("Invalid effort level");
        if ("effortLevel" in p) effort = p.effortLevel ?? undefined;
        if ("fastMode" in p) fast = p.fastMode === true;
      },
      rewindFiles: (): object => ({ canRewind: true }),
      interrupt: (): object => signal.receipt(),
      cancelAsyncMessage:
        o.cwd === "/missing-cancel" ? undefined : (uuid: string) => signal.cancelAsyncMessage(uuid),
      close(): void {
        signal.interrupt();
      },
    },
  );
}
function* openingEvents(current: Current, text: string | undefined, o: Options): Generator<Json> {
  const init = initEvent(current, text);
  if (text === "reset transcript") {
    yield { ...init, session_id: o.sessionId ?? o.resume };
    yield {
      type: "conversation_reset",
      trigger: "clear",
      new_conversation_id: "not-the-transcript",
    };
    yield { type: "system", subtype: "task_progress" };
    yield { ...init, session_id: "" };
    yield { ...init, session_id: child };
    yield { ...init, session_id: child };
  } else if (text === "restart transcript") {
    yield { type: "conversation_reset", trigger: 1 };
    yield { ...init, session_id: child };
    yield { ...init, session_id: o.sessionId ?? o.resume };
  } else yield init;
}

function* successfulTurn({
  uuid,
  held,
  result,
  text,
  mode,
}: {
  uuid: string;
  held?: string;
  result: string;
  text?: string;
  mode: PermissionMode;
}): Generator<Json> {
  if (text === "/compact")
    yield {
      type: "system",
      subtype: "compact_boundary",
      compact_metadata: { trigger: "manual" },
    };
  const answerModel = mode === "plan" ? "claude-sonnet-5-6" : "sonnet";
  yield {
    type: "assistant",
    uuid,
    user_message_uuid: uuid,
    message: {
      id: uuid,
      model: answerModel,
      content: [
        { type: "thinking", thinking: "reason" },
        { type: "text", text: result },
        { type: "tool_use", name: "Bash", id: uuid, input: { command: "echo hi" } },
      ],
    },
  };
  yield {
    type: "user",
    message: {
      content: [{ type: "tool_result", tool_use_id: uuid, is_error: false, content: "hi" }],
    },
    tool_use_result: { stdout: "hi" },
  };
  yield {
    type: "result",
    subtype: "success",
    stop_reason: "end_turn",
    result,
    is_error: false,
    total_cost_usd: 0.02,
    modelUsage: { [answerModel]: {} },
    structured_output: { ok: true },
    usage: { input_tokens: 1, output_tokens: 2 },
    user_message_uuids: held ? [held, uuid] : [uuid],
    ...(text === "bg-queued" ? { queued_turn_count: 1 } : {}),
  };
}

function orphanWork(type: string, uuid: string): Json {
  if (type === "init") return { type: "system", subtype: "init", model: "haiku" };
  if (type === "user")
    return { type, uuid, parent_tool_use_id: null, message: { role: "user", content: "echo" } };
  if (type === "assistant")
    return {
      type,
      user_message_uuid: uuid,
      parent_tool_use_id: null,
      message: { model: "haiku", content: [{ type: "text", text: "part" }] },
    };
  if (type === "tool_progress")
    return { type, parent_tool_use_id: null, tool_name: "Bash", tool_use_id: uuid };
  return {
    type,
    user_message_uuid: uuid,
    parent_tool_use_id: null,
    event: { delta: { type: "text_delta", text: "part" } },
  };
}

function* authFailure(uuid: string, model: string, afterTool: boolean): Generator<Json> {
  if (afterTool) {
    yield {
      type: "assistant",
      parent_tool_use_id: null,
      user_message_uuid: uuid,
      message: {
        id: uuid,
        model,
        content: [{ type: "tool_use", name: "Bash", id: uuid, input: { command: "echo hi" } }],
      },
    };
    yield foregroundResult(uuid, false);
  }
  yield* failedTurn(uuid, false);
}

function* finishForegroundTool(held: string, priority: string): Generator<Json> {
  yield foregroundResult(held, priority === "now");
  if (priority === "now") {
    yield {
      type: "result",
      subtype: "success",
      stop_reason: "tool_use",
      result: "",
      is_error: false,
      user_message_uuids: [held],
    };
  }
}

function* backgroundEvents(o: Options): Generator<Json> {
  yield { type: "stream_event", parent_tool_use_id: "agent" };
  yield { type: "assistant", user_message_uuid: child, message: { model: "sonnet" } };
  yield {
    type: "assistant",
    agent_id: "child",
    parent_tool_use_id: null,
    message: { model: "sonnet" },
  };
  yield { type: "system", subtype: "task_notification" };
  yield* stateEvents(o, "idle");
}

async function* run(
  stream: AsyncIterable<unknown>,
  o: Options,
  signal: TurnInterrupt,
  current: () => Current,
): AsyncGenerator<Json> {
  let held: string | undefined;
  if (o.cwd === "/early")
    yield { type: "system", subtype: "init", permissionMode: "bypassPermissions" };
  if (o.cwd === "/reset-at-open") yield { ...initEvent(current(), undefined), session_id: child };
  let delayedIdle = false;
  let backgroundAgent = false;
  for await (const raw of signal.read(stream)) {
    if (raw === null) {
      if (held) {
        yield* failedTurn(held, true, o.cwd === "/queued-steer");
        for (const [id, text] of signal.queued) {
          signal.queued.delete(id);
          yield* successfulTurn({ uuid: id, result: text, mode: current().mode });
        }
        held = undefined;
        yield* stateEvents(o, "idle");
      }
      continue;
    }
    if (delayedIdle) {
      yield* stateEvents(o, "idle");
      delayedIdle = false;
    }
    if (o.cwd === "/stream-error") throw Error("stream dropped\nAuthorization: Bearer CANARY");
    if (!o.canUseTool) throw Error("missing tool callback");
    const { uuid, message, priority } = input.parse(raw);
    const text =
      typeof message.content === "string"
        ? message.content
        : message.content.find((b) => b.type === "text")?.text;
    if (held) {
      if (priority !== "next" && priority !== "now")
        throw Error("active steer requires next priority");
      if (o.cwd === "/queued-steer" || o.cwd === "/missing-cancel") {
        signal.queued.set(uuid, text ?? "");
        yield { type: "system", subtype: "task_progress" };
        continue;
      }
      yield* finishForegroundTool(held, priority);
      if (priority === "now") held = undefined;
    }
    if (backgroundAgent && text?.startsWith("bg-orphan ")) {
      yield orphanWork(text.slice("bg-orphan ".length), uuid);
      yield* stateEvents(o, "idle");
      backgroundAgent = false;
      continue;
    }
    if (text === "bg-distractor") yield* backgroundEvents(o);
    if (!held) {
      yield* openingEvents(current(), text, o);
      if (!backgroundAgent) yield* stateEvents(o, "running");
    }
    if (text === "auth failure" || text === "auth after tool") {
      yield* authFailure(uuid, current().model, text === "auth after tool");
      yield* stateEvents(o, "idle");
      continue;
    }
    if (text === "orphan") {
      yield* stateEvents(o, "requires_action", "idle");
      continue;
    }
    yield { type: "stream_event", event: { delta: { type: "text_delta", text: "part" } } };
    if (text === "hold") {
      held = uuid;
      if (o.cwd === "/local-steer") await signal.waitForInterrupt();
      if (o.cwd === "/background")
        yield { type: "result", subtype: "success", origin: { kind: "task-notification" } };
      continue;
    }
    if (text === "unsafe-status") {
      yield { type: "system", subtype: "status", permissionMode: "bypassPermissions" };
      continue;
    }
    let result = text?.trim() === "echo attachments" ? JSON.stringify(message.content) : "done";
    if (text === "echo directories") result = JSON.stringify(o.additionalDirectories);
    if (text && ["router", "external", "ask", "question"].includes(text)) {
      result = await askHost({ text, uuid, signal, canUseTool: o.canUseTool });
    }
    yield* successfulTurn({ uuid, held, result, text, mode: current().mode });
    held = undefined;
    delayedIdle = text === "delay idle";
    backgroundAgent = text === "bg-agent" || text === "bg-queued";
    if (!delayedIdle && !backgroundAgent) yield* stateEvents(o, "idle");
  }
}

async function askHost({
  text,
  uuid,
  signal,
  canUseTool,
}: {
  text: string;
  uuid: string;
  signal: TurnInterrupt;
  canUseTool: NonNullable<Options["canUseTool"]>;
}): Promise<string> {
  const mcp = text === "router" || text === "external";
  const question = text === "question";
  const name = mcp ? "mcp__router__inspect" : question ? "AskUserQuestion" : "Bash";
  return JSON.stringify(
    await canUseTool(name, mcp ? {} : askInput(question), {
      requestId: uuid,
      signal: signal.signal,
      toolUseID: uuid,
      mcpServer: mcp
        ? { name: "router", source: text === "router" ? "dynamic" : "project" }
        : undefined,
    }),
  );
}
const image = z.object({
  type: z.literal("image"),
  source: z.object({
    type: z.literal("base64"),
    media_type: z.enum(["image/png", "image/webp", "image/jpeg", "image/gif"]),
    data: z.string().min(1),
  }),
});
const document = z.object({
  type: z.literal("document"),
  source: z.object({
    type: z.literal("base64"),
    media_type: z.literal("application/pdf"),
    data: z.string().min(1),
  }),
});
const input = z.object({
  uuid: z.string(),
  message: z.object({
    content: z.union([
      z.string(),
      z.array(
        z.discriminatedUnion("type", [
          z.object({ type: z.literal("text"), text: z.string() }),
          image,
          document,
        ]),
      ),
    ]),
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

function foregroundResult(id: string, cancelled: boolean): Json {
  return {
    type: "user",
    message: {
      content: [
        {
          type: "tool_result",
          tool_use_id: id,
          is_error: cancelled,
          content: cancelled ? "foreground tool cancelled" : "phase-one",
        },
      ],
    },
  };
}
