import { z } from "zod";
import type {
  CanUseTool,
  Query,
  SDKMessage,
  SDKUserMessage,
  PermissionResult,
  PermissionMode,
  SettingSource,
} from "../../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
import {
  notify,
  notifyConversationReset,
  Refusal,
  permissionMode,
  effort,
  type Open,
  type Setting,
  type Request,
  type Sdk,
} from "./wire-schema.ts";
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
  private active = new Set<string>();
  private uncredited = new Set<string>();
  private asks = new Set<string>();
  private async *inputs(): AsyncGenerator<SDKUserMessage> {
    while (!this.closed) {
      const next = this.queue.shift();
      if (next) yield next;
      else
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
  constructor(sdk: Sdk, p: Open, id: string) {
    this.id = id;
    this.claudeSessionId = id;
    this.authorised = p.permissionMode === "bypassPermissions" && p.allowDangerouslySkipPermissions;
    this.mode = p.permissionMode;
    this.query = sdk.query({
      prompt: this.inputs(),
      options: {
        cwd: p.cwd,
        settingSources: sources,
        additionalDirectories: p.additionalDirectories,
        ...(p.kind === "create" ? { sessionId: id } : { resume: id }),
        permissionMode: p.permissionMode,
        allowDangerouslySkipPermissions: this.authorised,
        model: p.model,
        effort: p.effort === "default" ? undefined : p.effort,
        settings: { deniedMcpServers: p.deniedMcpServers, fastMode: p.fast },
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
  private observeMode(mode?: PermissionMode): void {
    if (mode === "bypassPermissions" && !this.authorised) {
      this.unauthorized = true;
      this.close();
      notify(blocked, { sessionId: this.id });
      throw new Refusal(blocked);
    }
    if (mode) this.mode = mode;
  }
  async read(): Promise<void> {
    try {
      for await (const event of this.query) {
        if (this.closed) return;
        const method = await this.observe(event);
        if (method) notify(method, { ...event, sessionId: this.id });
      }
    } catch (error) {
      if (error instanceof Refusal) return;
    }
    if (!this.closed) {
      this.close();
      notify("ended", { sessionId: this.id });
    }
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
            this.observeTranscript(event.session_id);
            this.model = event.model;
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
            const orphanedMessageUuids = event.state === "idle" ? [...this.uncredited] : [];
            if (event.state === "idle") {
              this.active.clear();
              this.uncredited.clear();
            }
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
      case "assistant":
        if (event.parent_tool_use_id == null) this.model = event.message.model;
        return "assistant";
      case "result": {
        const ids =
          event.user_message_uuids ?? (event.user_message_uuid ? [event.user_message_uuid] : []);
        for (const id of ids) {
          this.active.delete(id);
          this.uncredited.delete(id);
        }
        // A background result can arrive after a new foreground prompt was accepted.
        if (ids.length || !event.origin || event.origin.kind === "human") {
          if (!ids.length) this.uncredited.clear();
          if (!event.queued_turn_count) this.active.clear();
        }
        const models = Object.keys(event.modelUsage ?? {});
        if (!this.model && models.length === 1) this.model = models[0];
        return "result";
      }
      case "stream_event":
        return "partial";
      case "rate_limit_event":
        return "rate_limit";
      case "user":
      case "tool_progress":
        return event.type;
      default:
        return;
    }
  }
  input({ method, params: p }: Message): object {
    const steer = method === "session/steer";
    const idle = !this.active.size;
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
    this.active.add(uuid);
    this.uncredited.add(uuid);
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
    await this.query.applyFlagSettings({ effortLevel: wanted === "default" ? null : wanted });
    this.level = wanted;
  }
  async settings(p: Setting): Promise<object> {
    let value: string | undefined;
    switch (p.kind) {
      case "mode": {
        const wanted = permissionMode.parse(p.value);
        if (wanted === "bypassPermissions" && !p.allowDangerouslySkipPermissions)
          throw new Refusal(blocked);
        const result = await this.query.setPermissionMode(wanted);
        this.authorised =
          wanted === "bypassPermissions" &&
          p.allowDangerouslySkipPermissions &&
          result?.mode === wanted;
        this.observeMode(result?.mode);
        value = result?.mode;
        break;
      }
      case "model":
        await this.query.setModel(z.string().parse(p.value));
        value = (await this.query.getContextUsage({ detail: "summary" })).model;
        this.model = value;
        break;
      case "effort": {
        const wanted = effort.parse(p.value);
        await this.setEffort(wanted);
        value = wanted;
        break;
      }
      case "fast":
        await this.query.applyFlagSettings({
          fastMode: z
            .union([z.boolean(), z.enum(["on", "off"]).transform((v) => v === "on")])
            .parse(p.value),
        });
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
    throw new Refusal("settings_unavailable");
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
  } catch {
    throw new Refusal("not_restored");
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
): Promise<string> {
  const savedModel = p.kind === "create" ? undefined : p.model;
  if (mode === "plan" && savedModel) await restoreBaseModel(session, savedModel);
  const confirmation = await session.query.setPermissionMode(mode);
  if (!confirmation?.mode) throw new Refusal("mode_unconfirmed");
  if (confirmation.mode === "bypassPermissions" && !session.authorised) throw new Refusal(blocked);
  if (p.kind !== "create" && p.permissionMode !== undefined && confirmation.mode !== mode)
    throw new Refusal("not_restored");
  session.mode = confirmation.mode;
  const model =
    savedModel && mode !== "plan"
      ? await restoreBaseModel(session, savedModel)
      : await readModel(session.query);
  if (p.effort !== undefined && p.effort !== session.level) await session.setEffort(p.effort);
  return model;
}
export async function openSession(sdk: Sdk, p: Open, id: string): Promise<object> {
  const sessionId = p.sessionId ?? (p.kind === "create" ? id : undefined);
  if (!sessionId || sessions.has(sessionId)) throw new Refusal("invalid_session");
  const mode = await modeForOpen(sdk, p);
  if (sessions.has(sessionId)) throw new Refusal("already_open");
  const session = new LiveSession(sdk, { ...p, permissionMode: mode }, sessionId);
  sessions.set(sessionId, session);
  void session.read();
  try {
    const init = await session.query.initializationResult();
    if (Object.keys(p.mcpServers).length && init.mcp_servers_applied !== true)
      throw new Refusal("mcp_not_applied");
    if (p.plugins.length && init.plugins_applied !== true) throw new Refusal("plugins_not_applied");
    if (session.closed) throw new Refusal("session_ended");
    const model = await applyOpeningSettings(session, p, mode);
    const history =
      p.kind === "load"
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
      fastModeState: session.fast ?? init.fast_mode_state,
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
