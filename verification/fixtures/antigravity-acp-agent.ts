// An ACP agent that answers the way `agy acp` (Antigravity CLI 1.5.18–1.5.20)
// was observed to answer, for Router tests of the Antigravity built-in agent.
// Every behaviour below is taken from the real-session record
// (docs/initiatives/2026-11-central-and-mac/evidence/2026-11-27-structure-inventory/
// e-antigravity-real-session.md in the design worktree):
//
// - initialize: protocol 1, load/resume/close/list/additionalDirectories, no
//   `_meta.steering` and no MCP transport capability.
// - session/new: standard configOptions `model` (current gemini-4-neon),
//   `thought_level` (current high) and `mode` (default, accept-edits, auto,
//   plan); `compact` among the available commands.
// - `_session/steering` is method-not-found (-32601).
// - A session/prompt while a turn runs is a steer: the earlier prompt RPC is
//   answered `end_turn` at once while the turn's tool keeps running, and the
//   later RPC is answered once the combined work is done.
// - session/cancel answers every outstanding prompt `cancelled`.
// - session/load replays history before replying and resets the model and
//   thinking level to gemini-4-neon / high.
//
// argv: <scenario> <receipt>. Scenario "reactive" answers every request and
// records every frame it reads to <receipt> as a JSON array. The first prompt
// of a session starts a tool call that runs until <receipt>.release exists;
// the turn's last prompt RPC then ends `max_tokens`, so a test can tell the
// turn's own end from the early `end_turn`. A prompt at idle ends at once.
import { writeFileSync } from "node:fs";
import { requestParameters, requireArgument, wireJson } from "./acp-stdio.ts";
import { AcpExchange } from "./acp-exchange.ts";
import { fileAppears, startReleaseBarrier } from "./release-barrier.ts";

const MODELS = ["gemini-4-neon", "gemini-4-hydrogen"] as const;
const THOUGHT_LEVELS = ["low", "medium", "high", "xhigh"] as const;
const MODES = ["default", "accept-edits", "auto", "plan"] as const;

interface SessionSettings {
  model: string;
  thoughtLevel: string;
  mode: string;
}

function configOptions(settings: SessionSettings): Record<string, unknown>[] {
  const select = (id: string, category: string, current: string, values: readonly string[]) => ({
    id,
    name: id,
    category,
    type: "select",
    currentValue: current,
    options: values.map((value) => ({ value, name: value })),
  });
  return [
    select("model", "model", settings.model, MODELS),
    select("thought_level", "thought_level", settings.thoughtLevel, THOUGHT_LEVELS),
    select("mode", "mode", settings.mode, MODES),
  ];
}

function defaultSettings(): SessionSettings {
  return { model: "gemini-4-neon", thoughtLevel: "high", mode: "default" };
}

function methodNotFound(agent: AcpExchange, request: Record<string, unknown>): void {
  if (request.id !== undefined)
    agent.send({
      jsonrpc: "2.0",
      id: request.id,
      error: { code: -32601n, message: `Method not found: ${String(request.method)}` },
    });
}

/** The running turn of one session: its outstanding prompt RPCs and tool. */
interface RunningTurn {
  original: string;
  steering: string[];
  outstanding: Record<string, unknown>[];
  toolCallId: string;
}

const COMPACT_COMMAND = {
  name: "compact",
  description: "Compact the conversation now (summarize history to free up the context window).",
};

/** One `agy acp` process: its sessions, their settings and running turns. */
class AntigravityAgent {
  private readonly settings = new Map<string, SessionSettings>();
  private readonly running = new Map<string, RunningTurn>();
  private readonly promptedSessions = new Set<string>();
  private sessions = 0;
  private tools = 0;
  /** Permission requests sent to the client, by id: the prompt each holds. */
  private readonly pendingPermissions = new Map<string, Record<string, unknown>>();

  private readonly agent: AcpExchange;
  private readonly receiptPath: string;

  constructor(agent: AcpExchange, receiptPath: string) {
    this.agent = agent;
    this.receiptPath = receiptPath;
  }

  async initialize(): Promise<void> {
    await this.agent.initialize("Antigravity ACP Server", {
      agentInfo: { name: "Antigravity ACP Server", version: "1.5.20" },
      agentCapabilities: {
        loadSession: true,
        promptCapabilities: { image: true, audio: false, embeddedContext: true },
        sessionCapabilities: {
          resume: {},
          close: {},
          load: {},
          list: {},
          additionalDirectories: {},
        },
        auth: { logout: {} },
        _meta: { antigravity: { tier: true, systemPrompt: { append: true } } },
      },
    });
  }

  answer(request: Record<string, unknown>): void {
    if (request.method === undefined) return this.permissionAnswered(request);
    switch (request.method) {
      case "session/new":
        return this.newSession(request);
      case "session/load":
        return this.load(request);
      case "session/set_config_option":
        return this.setConfigOption(request);
      case "session/set_mode":
        return this.setMode(request);
      case "session/prompt":
        return this.prompt(request);
      case "session/cancel":
        return this.finishTurn(sessionOf(request), "cancelled");
      case "session/close":
        this.running.delete(sessionOf(request));
        return this.agent.respond(request, {});
      default:
        return methodNotFound(this.agent, request);
    }
  }

  private current(sessionId: string): SessionSettings {
    const current = this.settings.get(sessionId) ?? defaultSettings();
    this.settings.set(sessionId, current);
    return current;
  }

  private announce(sessionId: string): void {
    this.agent.update(
      { sessionUpdate: "available_commands_update", availableCommands: [COMPACT_COMMAND] },
      sessionId,
    );
  }

  private newSession(request: Record<string, unknown>): void {
    this.sessions += 1;
    const sessionId = this.sessions === 1 ? "fixture-session" : `fixture-session-${this.sessions}`;
    const current = this.current(sessionId);
    this.agent.respond(request, {
      sessionId,
      configOptions: configOptions(current),
      modes: { currentModeId: current.mode, availableModes: MODES.map((id) => ({ id, name: id })) },
    });
    this.announce(sessionId);
  }

  private load(request: Record<string, unknown>): void {
    const sessionId = sessionOf(request);
    for (const [sessionUpdate, text] of [
      ["user_message_chunk", "an old question"],
      ["agent_message_chunk", "an old answer"],
    ])
      this.agent.update({ sessionUpdate, content: { type: "text", text } }, sessionId);
    // Antigravity reloads every session on its default model and thinking level.
    const reset = { ...defaultSettings(), mode: this.current(sessionId).mode };
    this.settings.set(sessionId, reset);
    this.agent.respond(request, { configOptions: configOptions(reset) });
    this.announce(sessionId);
  }

  private setConfigOption(request: Record<string, unknown>): void {
    const parameters = requestParameters(request);
    const current = this.current(String(parameters.sessionId));
    const value = String(parameters.value);
    if (parameters.configId === "model") current.model = value;
    else if (parameters.configId === "thought_level") current.thoughtLevel = value;
    else if (parameters.configId === "mode") current.mode = value;
    this.agent.respond(request, { configOptions: configOptions(current) });
  }

  private setMode(request: Record<string, unknown>): void {
    const parameters = requestParameters(request);
    this.current(String(parameters.sessionId)).mode = String(parameters.modeId);
    this.agent.respond(request, {});
  }

  /**
   * "call router tool" and "call other tool": the agent asks permission for
   * one MCP tool call, titled as Antigravity titles them, and ends the turn
   * once the client answers, saying which option it got.
   */
  private askToolPermission(request: Record<string, unknown>, server: string, tool: string): void {
    this.tools += 1;
    const id = `permission-${this.tools}`;
    const toolCallId = `call_fixture_${this.tools}`;
    this.pendingPermissions.set(id, request);
    this.agent.send({
      jsonrpc: "2.0",
      id,
      method: "session/request_permission",
      params: {
        sessionId: sessionOf(request),
        toolCall: {
          toolCallId,
          name: `mcp_${server}_${tool}`,
          title: `Run mcp_${server}_${tool}`,
          kind: "other",
          status: "pending",
          rawInput: { toolSummary: "list the Router endpoints" },
        },
        options: [
          { optionId: "allow", name: "Allow", kind: "allow_once" },
          { optionId: "deny", name: "Deny", kind: "reject_once" },
        ],
      },
    });
  }

  private permissionAnswered(response: Record<string, unknown>): void {
    const prompt = this.pendingPermissions.get(String(response.id));
    if (prompt === undefined) return;
    this.pendingPermissions.delete(String(response.id));
    const result = response.result as { outcome?: { optionId?: string } } | undefined;
    this.agent.update(
      {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: `permission:${result?.outcome?.optionId ?? "none"}` },
      },
      sessionOf(prompt),
    );
    this.agent.endTurn(prompt);
  }

  private prompt(request: Record<string, unknown>): void {
    const sessionId = sessionOf(request);
    const text = promptText(request);
    if (text === "call router tool")
      return this.askToolPermission(request, "router-session", "endpoints_list");
    if (text === "call other tool")
      return this.askToolPermission(request, "github", "endpoints_list");
    const turn = this.running.get(sessionId);
    if (turn !== undefined) {
      // A steer: the earlier RPC is answered at once while the tool runs on.
      const earlier = turn.outstanding.pop();
      turn.outstanding.push(request);
      turn.steering.push(text ?? "");
      if (earlier !== undefined) this.agent.endTurn(earlier, "end_turn");
      return;
    }
    if (this.promptedSessions.has(sessionId)) {
      this.agent.update(
        { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "ready" } },
        sessionId,
      );
      return this.agent.endTurn(request);
    }
    this.promptedSessions.add(sessionId);
    this.tools += 1;
    const toolCallId = `call_fixture_${this.tools}`;
    this.running.set(sessionId, {
      outstanding: [request],
      toolCallId,
      original: text ?? "",
      steering: [],
    });
    this.agent.update(
      {
        sessionUpdate: "tool_call",
        toolCallId,
        title: "sleep 8",
        kind: "execute",
        status: "in_progress",
      },
      sessionId,
    );
    void fileAppears(`${this.receiptPath}.release`).then((): void => {
      this.finishTurn(sessionId, "max_tokens");
    });
  }

  private finishTurn(sessionId: string, stopReason: string): void {
    const turn = this.running.get(sessionId);
    if (turn === undefined) return;
    this.running.delete(sessionId);
    const status = stopReason === "cancelled" ? "failed" : "completed";
    this.agent.update(
      { sessionUpdate: "tool_call_update", toolCallId: turn.toolCallId, status },
      sessionId,
    );
    const last = turn.outstanding.pop();
    for (const earlier of turn.outstanding) this.agent.endTurn(earlier, stopReason);
    if (last === undefined) return;
    if (stopReason !== "cancelled")
      this.agent.update(
        {
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text:
              turn.steering.length === 0
                ? "done"
                : [
                    "[original]",
                    turn.original,
                    "[/original]",
                    "[steer]",
                    ...turn.steering,
                    "[/steer]",
                  ].join("\n"),
          },
        },
        sessionId,
      );
    this.agent.endTurn(last, stopReason);
  }
}

function promptText(request: Record<string, unknown>): string | undefined {
  const prompt = requestParameters(request).prompt;
  if (!Array.isArray(prompt)) return undefined;
  const first: unknown = prompt[0];
  return typeof first === "object" && first !== null && "text" in first
    ? String(first.text)
    : undefined;
}

function sessionOf(request: Record<string, unknown>): string {
  return String(requestParameters(request).sessionId);
}

async function serveReactive(receiptPath: string): Promise<void> {
  startReleaseBarrier(receiptPath);
  const frames: Record<string, unknown>[] = [];
  const exchange = new AcpExchange((frame): void => {
    frames.push(frame);
    writeFileSync(receiptPath, wireJson(frames));
  });
  const agent = new AntigravityAgent(exchange, receiptPath);
  await agent.initialize();
  for (;;) {
    const request = await exchange.readRequest();
    if (request === undefined) break;
    agent.answer(request);
  }
  exchange.close();
}

const scenario = requireArgument(2);
if (scenario === "reactive") await serveReactive(requireArgument(3));
else throw new Error(`unknown antigravity scenario ${scenario}`);
