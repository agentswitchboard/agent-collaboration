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
export function getSessionMessages(): object[] {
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

// An interrupt must wake the reader even when the SDK is waiting for another input.
class TurnInterrupt {
  private controller = new AbortController();

  get signal(): AbortSignal {
    return this.controller.signal;
  }

  interrupt(): void {
    this.controller.abort();
  }

  async *read(stream: AsyncIterable<unknown>): AsyncGenerator<z.infer<typeof input> | null> {
    const inputs = stream[Symbol.asyncIterator]();
    let next = inputs.next();
    for (;;) {
      const interrupted = Promise.withResolvers<null>();
      const abort = (): void => interrupted.resolve(null);
      const signal = this.signal;
      signal.addEventListener("abort", abort, { once: true });
      const frame = signal.aborted ? null : await Promise.race([next, interrupted.promise]);
      signal.removeEventListener("abort", abort);
      if (frame === null) {
        this.controller = new AbortController();
        yield null;
      } else {
        if (frame.done) return;
        yield input.parse(frame.value);
        next = inputs.next();
      }
    }
  }
}

function* failedTurn(uuid: string, interrupted: boolean): Generator<Json> {
  if (!interrupted)
    yield {
      type: "assistant",
      uuid,
      parent_tool_use_id: null,
      message: {
        id: uuid,
        model: "<synthetic>",
        content: [{ type: "text", text: "Sign in required" }],
      },
    };
  yield {
    type: "result",
    subtype: "error_during_execution",
    is_error: true,
    stop_reason: null,
    terminal_reason: interrupted ? "aborted_streaming" : "api_error",
    ...(interrupted ? {} : { api_error_status: 401, modelUsage: { "<synthetic>": {} } }),
    errors: [interrupted ? "Interrupted" : "Invalid API key"],
    user_message_uuid: uuid,
    user_message_uuids: [uuid],
  };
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

export function query({
  prompt,
  options: o,
}: {
  prompt: AsyncIterable<unknown> | string;
  options: Options;
}): object {
  if (typeof prompt === "string") return sideQuestion(prompt, o);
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
  if (o.cwd === "/missing-session") throw Error("No conversation found for this session");
  if (o.cwd === "/auth-failure")
    throw Error(
      "401 Unauthorized API key: TOP_SECRET ANTHROPIC_API_KEY=MOCK_A https://user:MOCK_B@example.invalid",
    );
  if (o.cwd === "/sdk-failure") throw Error("  SDK failure\n details\0 " + "x".repeat(700));
  let model = o.cwd === "/ignore-model" ? "sonnet" : (o.model ?? "haiku"),
    fast = false,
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
        if (o.cwd === "/reject-model") throw Error("model refused");
        if (o.cwd !== "/ignore-model") model = m;
      },
      setPermissionMode(m: PermissionMode): object {
        if (o.cwd === "/before-plan" && !baseModelRead) throw Error("missing base model readback");
        if (m === "bypassPermissions" && o.allowDangerouslySkipPermissions !== true)
          throw Error(
            "Cannot set permission mode to bypassPermissions because the session was not launched with --dangerously-skip-permissions",
          );
        mode =
          o.cwd === "/unsafe-confirmation" ||
          (o.cwd === "/unsafe-live-confirmation" && m === "plan")
            ? "bypassPermissions"
            : m;
        if (o.cwd === "/auto-unavailable" && m === "auto") mode = "acceptEdits";
        return { mode };
      },
      applyFlagSettings(p: Parameters<Query["applyFlagSettings"]>[0]): void {
        if ("effortLevel" in p) effort = p.effortLevel ?? undefined;
        if ("fastMode" in p) fast = p.fastMode === true;
      },
      rewindFiles: (): object => ({ canRewind: true }),
      interrupt: (): object => {
        signal.interrupt();
        return { still_queued: [] };
      },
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
  };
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
  for await (const raw of signal.read(stream)) {
    if (raw === null) {
      if (held) {
        yield* failedTurn(held, true);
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
    const { uuid, message, priority } = raw;
    const text =
      typeof message.content === "string"
        ? message.content
        : message.content.find((b) => b.type === "text")?.text;
    if (held) {
      if (priority !== "next" && priority !== "now")
        throw Error("active steer requires next priority");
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
        held = undefined;
      }
    }
    if (!held) {
      yield* openingEvents(current(), text, o);
      yield* stateEvents(o, "running");
    }
    if (text === "auth failure") {
      yield* failedTurn(uuid, false);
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
    if (!delayedIdle) yield* stateEvents(o, "idle");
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
