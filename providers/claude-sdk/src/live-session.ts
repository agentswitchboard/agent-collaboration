import { z } from "zod";
import type {
  CanUseTool,
  Query,
  SDKControlInitializeResponse,
  SDKMessage,
  SDKUserMessage,
  PermissionResult,
  PermissionMode,
  SettingSource,
} from "../../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
import {
  notify,
  notifyConversationReset,
  permissionMode,
  effort,
  type Open,
  type Setting,
  type Request,
  type Sdk,
} from "./wire-schema.ts";
import {
  Refusal,
  applySdkSetting,
  classifyBridgeError,
  sanitizeErrorMessage,
} from "./bridge-errors.ts";

function usableModel(model: string | undefined): model is string {
  return Boolean(model && !/^<.*>$/.test(model));
}

type Message = Extract<Request, { method: "session/prompt" | "session/steer" }>;
type Ask = Extract<Request, { method: "session/approval_response" }>["params"];
const blocked = "unauthorized_full_access";
const sources: SettingSource[] = ["user", "project", "local"];
export const sessions = new Map<string, LiveSession>();
const waits = new Map<
  string,
  { session: LiveSession; finish: (reply: PermissionResult) => void }
>();
export function answer(p: Ask): object {
  const wait = waits.get(p.requestId);
  wait?.finish(p.decision);
  return { delivered: !!wait };
}
export class LiveSession {
  id: string;
  query: Query;
  closed = false;
  opening = true;
  unauthorized = false;
  authorised: boolean;
  mode?: PermissionMode;
  model?: string;
  level?: string | null;
  fast?: string;
  private claudeSessionId: string;
  private pendingResetTrigger?: string;
  private wake?: () => void;
  private queue: SDKUserMessage[] = [];
  private uncredited = new Map<string, "local" | "queued" | "running">();
  private asks = new Set<string>();
  private async *inputs(): AsyncGenerator<SDKUserMessage> {
    while (!this.closed) {
      const next = this.queue.shift();
      if (next) {
        if (next.uuid) this.uncredited.set(next.uuid, "queued");
        yield next;
      } else
        await new Promise<void>((resolve) => {
          this.wake = resolve;
        });
    }
  }
  private canUseTool: CanUseTool = (tool, input, options) => {
    const { requestId, signal, toolUseID, mcpServer, suggestions } = options;
    if (signal.aborted || this.closed || waits.has(requestId))
      return Promise.resolve({ behavior: "deny", message: "Request unavailable" });
    return new Promise((resolve) => {
      const abort = (): void => {
        finish({ behavior: "deny", message: "Withdrawn" });
        notify("ask_withdrawn", { sessionId: this.id, requestId });
      };
      const finish = (decision: PermissionResult): void => {
        signal.removeEventListener("abort", abort);
        waits.delete(requestId);
        this.asks.delete(requestId);
        resolve(decision);
      };
      this.asks.add(requestId);
      waits.set(requestId, { session: this, finish });
      signal.addEventListener("abort", abort, { once: true });
      notify(tool === "AskUserQuestion" ? "question_request" : "approval_request", {
        sessionId: this.id,
        requestId,
        tool,
        input,
        toolUseID,
        mcpServer,
        suggestions,
      });
    });
  };
  constructor(sdk: Sdk, p: Open, id: string, createOnSdk: boolean) {
    this.id = id;
    this.claudeSessionId = id;
    this.authorised = p.permissionMode === "bypassPermissions" && p.allowDangerouslySkipPermissions;
    this.mode = p.permissionMode;
    this.query = sdk.query({
      prompt: this.inputs(),
      options: {
        cwd: p.cwd,
        settingSources: sources,
        env: {
          // Behind the Router's address Claude keeps its prompt cache for five minutes by default.
          CLAUDE_CODE_PROMPT_CACHE_TTL: "1h",
          ...process.env,
          CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS: "1",
        },
        additionalDirectories: p.additionalDirectories,
        ...(createOnSdk ? { sessionId: id } : { resume: id }),
        permissionMode: p.permissionMode,
        // Claude requires the capability at launch even for later approved elevation.
        // Only the confirmed permission mode and this.authorised grant access.
        allowDangerouslySkipPermissions: true,
        model: p.model,
        effort: p.effort === "default" ? undefined : p.effort,
        settings: {
          deniedMcpServers: p.deniedMcpServers,
          fastMode: p.fast,
          // With the longer cache lifetime Claude may compact a resting conversation by itself.
          idleCompaction: false,
        },
        mcpServers: p.mcpServers,
        mcpServersDelivery: "initialize",
        plugins: p.plugins,
        pluginDelivery: "initialize",
        outputFormat: p.outputFormat,
        sandbox: p.sandbox,
        enableFileCheckpointing: true,
        includePartialMessages: true,
        canUseTool: this.canUseTool,
        pathToClaudeCodeExecutable:
          p.pathToClaudeCodeExecutable ?? process.env.CLAUDE_CODE_EXECUTABLE,
      },
    });
  }
  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.wake?.();
    sessions.delete(this.id);
    for (const requestId of this.asks)
      waits.get(requestId)?.finish({ behavior: "deny", message: "Session ended" });
    this.query.close();
  }
  async interrupt(): Promise<{ stillQueued: string[]; cancelled: string[] }> {
    const cancelled = new Set<string>();
    const remove = (id: string): void => {
      this.uncredited.delete(id);
      cancelled.add(id);
    };
    for (const message of this.queue.splice(0)) {
      if (message.uuid) remove(message.uuid);
    }
    const receipt = await this.query.interrupt();
    if (!receipt) throw new Refusal("no_interrupt_receipt");
    for (const id of receipt.cancelled ?? []) remove(id);
    // SDK 0.3.341 exposes this control on its runtime query but omits it from Query.
    const query: Query & { cancelAsyncMessage?: (id: string) => Promise<boolean | void> } =
      this.query;
    const stillQueued: string[] = [];
    for (const id of new Set(receipt.still_queued ?? [])) {
      if (cancelled.has(id)) continue;
      try {
        if (
          typeof query.cancelAsyncMessage === "function" &&
          (await query.cancelAsyncMessage(id)) !== false
        ) {
          remove(id);
          continue;
        }
      } catch {
        // A failed cancellation must leave this ID visible and allow the others to be tried.
      }
      stillQueued.push(id);
    }
    return { stillQueued, cancelled: [...cancelled] };
  }
  private observeMode(mode?: PermissionMode): void {
    if (mode === "bypassPermissions" && !this.authorised) {
      this.unauthorized = true;
      this.close();
      notify(blocked, { sessionId: this.id });
      throw new Refusal(blocked);
    }
    if (mode) this.mode = mode;
  }
  async applyMode(wanted: PermissionMode, approved: boolean): Promise<PermissionMode | undefined> {
    if (wanted === "bypassPermissions" && !approved) throw new Refusal(blocked);
    const confirmation = await applySdkSetting(() => this.query.setPermissionMode(wanted));
    this.authorised = wanted === "bypassPermissions" && approved && confirmation?.mode === wanted;
    this.observeMode(confirmation?.mode);
    return confirmation?.mode;
  }
  async read(): Promise<void> {
    let detail: string | undefined;
    try {
      for await (const event of this.query) {
        if (this.closed) return;
        const method = await this.observe(event);
        if (method) notify(method, { ...event, sessionId: this.id });
      }
    } catch (error) {
      if (error instanceof Refusal) return;
      detail = sanitizeErrorMessage(error);
    }
    if (!this.closed) {
      this.close();
      // During initialization the open RPC owns the error. An earlier
      // ended event would make a missing transcript look like a disconnect.
      if (!this.opening) notify("ended", { sessionId: this.id, error: detail });
    }
  }
  private markRunning(ids?: readonly string[]): void {
    for (const id of ids ?? this.uncredited.keys()) {
      if (this.uncredited.get(id) === "queued") this.uncredited.set(id, "running");
    }
  }
  private finishRunningInputs(): string[] {
    const finished: string[] = [];
    for (const [id, phase] of this.uncredited) {
      if (phase !== "running") continue;
      this.uncredited.delete(id);
      finished.push(id);
    }
    return finished;
  }
  private observeTranscript(newSessionId: string): void {
    // Only init identifies the transcript Claude actually writes after a reset.
    if (typeof newSessionId !== "string" || !newSessionId.length) return;
    const trigger = this.pendingResetTrigger ?? "session_init";
    this.pendingResetTrigger = undefined;
    if (newSessionId === this.claudeSessionId) return;
    this.claudeSessionId = newSessionId;
    notifyConversationReset({ sessionId: this.id, newSessionId, trigger });
  }
  private async observe(event: SDKMessage): Promise<string | undefined> {
    switch (event.type) {
      case "conversation_reset":
        this.pendingResetTrigger =
          typeof event.trigger === "string" ? event.trigger : "conversation_reset";
        return;
      case "system": {
        if (event.subtype === "init" || event.subtype === "status")
          this.observeMode(event.permissionMode);
        switch (event.subtype) {
          case "init":
            this.markRunning();
            this.observeTranscript(event.session_id);
            if (usableModel(event.model)) this.model = event.model;
            this.level = event.effort;
            this.fast = event.fast_mode_state;
            notify("init_observed", {
              ...event,
              sessionId: this.id,
              mcpServers: event.mcp_servers,
              slashCommands: event.slash_commands,
              fastModeState: this.fast,
            });
            return;
          case "session_state_changed": {
            if (event.state === "running" || event.state === "requires_action") {
              this.markRunning();
            }
            // An idle following a completed turn can arrive after the next input was queued.
            const orphanedMessageUuids = event.state === "idle" ? this.finishRunningInputs() : [];
            notify("state_changed", { ...event, sessionId: this.id, orphanedMessageUuids });
            return;
          }
          case "commands_changed": {
            const commands = await this.query.supportedCommands();
            notify("commands_changed", {
              ...event,
              sessionId: this.id,
              commands,
              skills: commands.filter((c) => !c.builtin).map((c) => c.name),
            });
            return;
          }
          case "compact_boundary":
          case "status":
            return "compact";
          case "task_started":
          case "task_progress":
          case "task_updated":
          case "task_notification":
            return "task_event";
          default:
            return;
        }
      }
      case "stream_event":
      case "assistant":
        if (event.parent_tool_use_id == null && !("agent_id" in event && event.agent_id)) {
          this.markRunning(
            event.user_message_uuids?.length
              ? event.user_message_uuids
              : event.user_message_uuid
                ? [event.user_message_uuid]
                : undefined,
          );
          if (event.type === "assistant" && usableModel(event.message.model))
            this.model = event.message.model;
        }
        return event.type === "assistant" ? "assistant" : "partial";
      case "result": {
        const ids = event.user_message_uuids?.length
          ? event.user_message_uuids
          : event.user_message_uuid
            ? [event.user_message_uuid]
            : [];
        for (const id of ids) this.uncredited.delete(id);
        // A late background result carries no credit for the foreground prompt.
        if (!ids.length && (!event.origin || event.origin.kind === "human"))
          this.finishRunningInputs();
        const models = Object.keys(event.modelUsage ?? {}).filter(usableModel);
        if (!this.model && models.length === 1) this.model = models[0];
        return "result";
      }
      case "rate_limit_event":
        return "rate_limit";
      case "user":
        if (
          event.parent_tool_use_id == null &&
          !("agent_id" in event && event.agent_id) &&
          !event.isSynthetic &&
          (!event.origin || event.origin.kind === "human")
        )
          this.markRunning(event.uuid ? [event.uuid] : undefined);
        return event.type;
      case "tool_progress":
        if (event.parent_tool_use_id == null && !event.task_id) this.markRunning();
        return event.type;
      default:
        return;
    }
  }
  input({ method, params: p }: Message): object {
    const steer = method === "session/steer";
    const idle = !this.uncredited.size;
    if (steer && this.asks.size) return { outcome: "waitsForAnswer" };
    if (steer && idle && !p.allowStartWhenIdle) return { outcome: "needsPrompt" };
    if (!steer && !idle) throw new Refusal("busy");
    const uuid = z
      .templateLiteral([
        z.string(),
        "-",
        z.string(),
        "-",
        z.string(),
        "-",
        z.string(),
        "-",
        z.string(),
      ])
      .parse(p.messageUuid);
    this.uncredited.set(uuid, "local");
    this.queue.push({
      type: "user",
      session_id: this.id,
      uuid,
      message: { role: "user", content: p.isCompaction ? "/compact" : p.contentBlocks },
      parent_tool_use_id: null,
      // "now" interrupts foreground tools. "next" joins at their next boundary.
      priority: steer && !idle ? "next" : undefined,
      client_composed: p.clientComposed && !p.isCompaction ? true : undefined,
    });
    this.wake?.();
    return steer
      ? { outcome: idle ? "startedNewTurn" : "enqueued", messageUuid: uuid }
      : { accepted: true, messageUuid: uuid };
  }
  async setEffort(wanted: z.infer<typeof effort>): Promise<void> {
    await applySdkSetting(() =>
      this.query.applyFlagSettings({ effortLevel: wanted === "default" ? null : wanted }),
    );
    this.level = wanted;
  }
  async settings(p: Setting): Promise<object> {
    let value: string | undefined;
    switch (p.kind) {
      case "mode":
        value = await this.applyMode(
          permissionMode.parse(p.value),
          p.allowDangerouslySkipPermissions,
        );
        break;
      case "model":
        await applySdkSetting(() => this.query.setModel(z.string().parse(p.value)));
        value = (await this.query.getContextUsage({ detail: "summary" })).model;
        if (usableModel(value)) this.model = value;
        else value = undefined;
        break;
      case "effort": {
        const wanted = effort.parse(p.value);
        await this.setEffort(wanted);
        value = wanted;
        break;
      }
      case "fast":
        await applySdkSetting(() =>
          this.query.applyFlagSettings({
            fastMode: z
              .union([z.boolean(), z.enum(["on", "off"]).transform((v) => v === "on")])
              .parse(p.value),
          }),
        );
        this.fast = (await this.query.reinitialize()).fast_mode_state;
        value = this.fast;
        break;
    }
    return {
      applied: value !== undefined,
      value,
      mode: this.mode,
      models: await this.query.supportedModels(),
      effort: this.level,
      fastModeState: this.fast,
      refusalReason: value === undefined ? "readback_unavailable" : undefined,
    };
  }
}
async function modeForOpen(sdk: Sdk, p: Open): Promise<PermissionMode> {
  try {
    const resolved = await sdk.resolveSettings({ cwd: p.cwd, settingSources: sources });
    if (resolved.machinePolicy?.didNotLoad) throw new Refusal("settings_unavailable");
    const filtered = sdk.filterEscalatingDefaultMode(resolved);
    const effective = p.permissionMode ?? resolved.effective.permissions?.defaultMode;
    const filteredDefault = filtered.permissions?.defaultMode;
    // An explicit safe mode overrides settings. Neither settings source can grant full access.
    if (
      (effective === "bypassPermissions" ||
        (p.permissionMode === undefined && filteredDefault === "bypassPermissions")) &&
      !(p.permissionMode === "bypassPermissions" && p.allowDangerouslySkipPermissions)
    )
      throw new Refusal(blocked);
    return permissionMode.parse(p.permissionMode ?? "auto");
  } catch (error) {
    if (error instanceof Refusal) throw error;
    throw new Refusal("settings_unavailable", sanitizeErrorMessage(error));
  }
}
async function readModel(query: Query): Promise<string> {
  return (await query.getContextUsage({ detail: "summary" })).model;
}

async function restoreBaseModel(session: LiveSession, wanted: string): Promise<string> {
  const offered = (await session.query.supportedModels()).find(
    (model) => model.value === wanted || model.resolvedModel === wanted,
  );
  if (!offered) throw new Refusal("not_restored");
  try {
    await session.query.setModel(wanted);
  } catch (error) {
    throw new Refusal("not_restored", sanitizeErrorMessage(error));
  }
  const observed = await readModel(session.query);
  // A resumed query may already be in plan mode. Its context names the
  // answering model, so the requested base is then checked by offer and setter.
  if (observed !== offered.value && observed !== offered.resolvedModel && session.mode !== "plan")
    throw new Refusal("not_restored");
  return observed;
}

async function applyOpeningSettings(
  session: LiveSession,
  p: Open,
  mode: PermissionMode,
  enforceSavedSettings: boolean,
): Promise<string> {
  const savedModel = enforceSavedSettings ? p.model : undefined;
  if (mode === "plan" && savedModel) await restoreBaseModel(session, savedModel);
  const confirmedMode = await session.applyMode(mode, p.allowDangerouslySkipPermissions);
  if (!confirmedMode) throw new Refusal("mode_unconfirmed");
  if (enforceSavedSettings && p.permissionMode !== undefined && confirmedMode !== mode)
    throw new Refusal("not_restored");
  const model =
    savedModel && mode !== "plan"
      ? await restoreBaseModel(session, savedModel)
      : await readModel(session.query);
  if (p.effort !== undefined && p.effort !== session.level) await session.setEffort(p.effort);
  return model;
}

async function openLiveSession(
  sdk: Sdk,
  p: Open,
  sessionId: string,
  createOnSdk: boolean,
): Promise<{ session: LiveSession; init: SDKControlInitializeResponse; createOnSdk: boolean }> {
  if (sessions.has(sessionId)) throw new Refusal("already_open");
  const session = new LiveSession(sdk, p, sessionId, createOnSdk);
  sessions.set(sessionId, session);
  void session.read();
  try {
    const init = await session.query.initializationResult();
    return { session, init, createOnSdk };
  } catch (error) {
    session.close();
    if (session.unauthorized) throw new Refusal(blocked);
    throw error;
  }
}

export async function openSession(sdk: Sdk, p: Open, id: string): Promise<object> {
  const sessionId = p.sessionId ?? (p.kind === "create" ? id : undefined);
  if (!sessionId || sessions.has(sessionId)) throw new Refusal("invalid_session");
  const mode = await modeForOpen(sdk, p);
  const options = { ...p, permissionMode: mode };
  const enforceSavedSettings = p.kind !== "create";
  let opened;
  try {
    opened = await openLiveSession(sdk, options, sessionId, p.kind === "create");
  } catch (error) {
    if (
      p.kind === "create" ||
      !p.recreateIfEmpty ||
      classifyBridgeError(error).code !== "session_not_found"
    )
      throw error;
    opened = await openLiveSession(sdk, options, sessionId, true);
  }

  // Only a failed SDK resume permits recreation. Once initialized, even a
  // missing history read must fail the load without opening another query.
  const { session, init, createOnSdk } = opened;
  try {
    if (Object.keys(p.mcpServers).length && init.mcp_servers_applied !== true)
      throw new Refusal("mcp_not_applied");
    if (p.plugins.length && init.plugins_applied !== true) throw new Refusal("plugins_not_applied");
    if (session.closed) throw new Refusal("session_ended");
    const model = await applyOpeningSettings(session, p, mode, enforceSavedSettings);
    const fastModeState = session.fast ?? init.fast_mode_state;
    if (enforceSavedSettings && p.fast !== undefined && fastModeState !== (p.fast ? "on" : "off"))
      throw new Refusal("not_restored");
    const history =
      p.kind === "load" && !createOnSdk
        ? await sdk.getSessionMessages(sessionId, { dir: p.cwd, includeSystemMessages: true })
        : [];
    if (session.closed) throw new Refusal(session.unauthorized ? blocked : "session_ended");
    for (const message of history) notify("replay", { sessionId, ...message });
    session.opening = false;
    return {
      sessionId,
      model,
      permissionMode: session.mode,
      effort: session.level,
      fastModeState,
      models: init.models,
      commands: init.commands,
      skills: init.commands.filter((c) => !c.builtin).map((c) => c.name),
      plugins: p.plugins,
      mcpServers: Object.keys(p.mcpServers),
      account: init.account,
      capabilities: { claudeCodeVersion: init.claude_code_version },
    };
  } catch (error) {
    session.close();
    if (session.unauthorized) throw new Refusal(blocked);
    throw error;
  }
}
