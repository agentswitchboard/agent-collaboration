// Test support: a scripted Router and agent for the journeys that steer by a second prompt and
// reload settings. It answers MCP calls in the product's shapes and writes the frames the ACP
// gate would record, following the recorded agy session. `fault` makes it behave as one wrong
// Router would. It shows that the journeys notice; it is never Host, runtime or provider proof.
import { appendFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { z } from "zod";
import { decode, encode } from "../../../exact-json.ts";
import type { ControlPlan } from "../admission/control-plan.ts";
import type { SessionRef } from "../observations/observation-models.ts";
import { standInPlan } from "./journey-stand-in-plan.ts";
import { STAND_IN_EPOCH, STAND_IN_OWNER, STAND_IN_SERVICE } from "./journey-stand-in.ts";
import { listenOnTestPort } from "./loopback-test-port.ts";

type Json = Readonly<Record<string, unknown>>;
type Answer = { readonly result: Json } | { readonly error: Json };

export type RouterFault =
  | "none"
  | "nothingReapplied"
  | "effortNotReapplied"
  | "earlyEndBelieved"
  | "answerCutShort"
  | "approvalNeeded"
  | "idleSteerSentAsPrompt"
  | "idleSteerSentLater"
  | "idleSteerWithoutNextMoves"
  | "epochNotReturned"
  | "noHttpMcp";

export const SELECTION = { model: "gemini-4-neon", effort: "low" };
const AGENT_DEFAULTS = { model: "gemini-4-neon", effort: "high" };
const REOPENED_EPOCH = "33333333-3333-4333-8333-333333333333";
const SESSION = "antigravity-session-1";
const target: SessionRef = {
  endpoint: { serviceId: STAND_IN_SERVICE, endpointId: "antigravity-local" },
  sessionId: SESSION,
};
const callSchema = z.object({
  id: z.union([z.string(), z.number(), z.bigint()]),
  params: z.object({ name: z.string(), arguments: z.record(z.string(), z.unknown()) }),
});

const steps = (toolKind: string, title: string) => (status: string) => ({
  kind: "itemUpdated",
  item: { itemId: "tool", kind: { kind: "toolCall", tool_kind: toolKind, status }, text: title },
});
const says = (text: string): Json => ({
  kind: "itemUpdated",
  item: { itemId: "answer", kind: { kind: "agentMessage" }, text },
});

/** One Host lifetime over a store that outlives it. */
class ScriptedLifetime {
  readonly calls: string[] = [];
  private readonly wirePath: string;
  private readonly store: string;
  private readonly fault: RouterFault;
  private readonly epoch: string;
  private settings = { ...AGENT_DEFAULTS };
  private state: "unloaded" | "idle" | "running";
  private sequence = 0;
  private requestId = 0;
  private turn = 0;
  private events: Json[] = [];
  private readonly operations = new Map<string, Json>();
  private running: { operationId: string; id: number; text: string; turnId: string } | null = null;
  private late: string | null = null;

  constructor(props: {
    readonly wirePath: string;
    readonly store: string;
    readonly fault: RouterFault;
    readonly epoch: string;
    readonly reopened: boolean;
  }) {
    this.wirePath = props.wirePath;
    this.store = props.store;
    this.fault = props.fault;
    this.epoch = props.epoch;
    this.state = props.reopened ? "unloaded" : "idle";
    this.frame("agentToHost", "initialize", null, {
      id: 0,
      result: {
        agentInfo: { name: "Antigravity ACP Server", version: "1.6.4" },
        agentCapabilities: {
          loadSession: true,
          sessionCapabilities: { resume: {}, close: {} },
          ...(this.fault === "noHttpMcp" ? {} : { mcpCapabilities: { http: true } }),
        },
      },
    });
  }

  answer(name: string, args: Json): Answer {
    this.calls.push(name);
    const operationId = z.string().catch("").parse(args["operationId"]);
    switch (name) {
      case "conversation_create":
        this.settings = z.object({ model: z.string(), effort: z.string() }).parse(args);
        this.operation(operationId, "conversationCreate", { kind: "created", target });
        this.write("INSERT INTO provider_session_records VALUES (?, ?, ?, ?, ?)", [
          STAND_IN_SERVICE,
          target.endpoint.endpointId,
          SESSION,
          encode({ humanId: STAND_IN_OWNER }),
          encode({ humanId: STAND_IN_OWNER }),
        ]);
        return { result: { kind: "created", operationId, target } };
      case "provider_session_inspect":
        return { result: this.inspected() };
      case "conversation_load":
        this.load();
        return this.admitted(operationId, "conversationLoad", { kind: "loaded", target });
      case "conversation_close":
        this.closed();
        return this.admitted(operationId, "conversationClose", { kind: "closed", target });
      case "conversation_prompt":
        return this.prompt(operationId, args);
      case "conversation_operation_show":
        return { result: this.snapshot(operationId) };
      case "conversation_operation_wait":
        return {
          result: {
            operation: this.snapshot(operationId),
            output: {
              kind: "available",
              settlement: this.operations.get(operationId)?.["settled"],
            },
          },
        };
      case "events_observe":
        return { result: this.observed(args) };
      default:
        throw new Error(`the scripted Router has no ${name}`);
    }
  }

  private inspected(): Json {
    const option = (id: string, category: string, value: string): Json => ({
      id,
      category,
      currentValue: { kind: "select", value },
    });
    return {
      target,
      state: this.state,
      capabilities: { steer: true },
      settingsCatalog: {
        currentMode: "auto",
        configOptions: [
          option("model", "model", this.settings.model),
          option("thought_level", "effort", this.settings.effort),
        ],
      },
    };
  }

  private load(): void {
    const id = this.request("session/load", {});
    this.settings = { ...AGENT_DEFAULTS };
    this.reply("session/load", id, this.advertised());
    this.state = "idle";
    if (this.fault === "nothingReapplied") return;
    this.set("model", SELECTION.model);
    if (this.fault !== "effortNotReapplied") this.set("effort", SELECTION.effort);
  }

  private set(setting: "model" | "effort", value: string): void {
    const method = "session/set_config_option";
    const configId = setting === "model" ? "model" : "thought_level";
    const id = this.request(method, { configId, value });
    this.settings[setting] = value;
    this.reply(method, id, this.advertised());
  }

  private advertised(): Json {
    return {
      configOptions: [
        { id: "model", category: "model", currentValue: this.settings.model },
        { id: "thought_level", category: "thought_level", currentValue: this.settings.effort },
      ],
    };
  }

  private closed(): void {
    if (this.late !== null) this.request("session/prompt", { prompt: [{ text: this.late }] });
    this.reply("session/close", this.request("session/close", {}), {});
  }

  private prompt(operationId: string, args: Json): Answer {
    const { text } = z.object({ text: z.string() }).parse(args["message"]);
    if (args["delivery"] === "steer")
      return this.running === null
        ? this.idleSteer(operationId, text)
        : this.steer(operationId, text);
    const id = this.request("session/prompt", { prompt: [{ text }] });
    this.turn += 1;
    const turnId = `turn-${this.turn}`;
    this.events.push({ kind: "turnStarted", turnId, inputId: `input-${this.turn}` });
    if (text.includes("sleep 8")) {
      this.state = "running";
      this.running = { operationId, id, text, turnId };
      this.events.push(steps("execute", "sleep 8")("inProgress"));
      if (this.fault === "approvalNeeded")
        this.events.push({ kind: "interactionRequested", interaction: {} });
      this.operation(operationId, "conversationPrompt", this.completed());
      return { result: { kind: "pending", operationId, target } };
    }
    if (text.includes("endpoints_list")) {
      this.events.push(steps("execute", "MCP Tool endpoints_list")("completed"));
      this.events.push(says(this.fault === "epochNotReturned" ? "unavailable" : this.epoch));
    } else this.events.push(says("READY"));
    this.reply("session/prompt", id, { stopReason: "end_turn" });
    this.endTurn(turnId);
    return this.admitted(operationId, "conversationPrompt", this.completed());
  }

  /** The recorded steer: the first request answers at once while the tool and the turn go on. */
  private steer(operationId: string, text: string): Answer {
    const { running } = this;
    if (running === null) throw new Error("no running turn");
    this.running = null;
    const id = this.request("session/prompt", { prompt: [{ text }] });
    this.reply("session/prompt", running.id, { stopReason: "end_turn" });
    this.events.push({ kind: "inputAccepted", turnId: running.turnId, inputId: "steer-input" });
    if (this.fault === "earlyEndBelieved") this.endTurn(running.turnId);
    this.events.push(steps("execute", "sleep 8")("completed"));
    const [first] = running.text.match(/ORIGINAL-[0-9A-F]+-/) ?? [];
    const [marker] = text.match(/STEERED-[0-9A-F]+/) ?? [];
    const lines = this.fault === "answerCutShort" ? 4 : 20;
    const answer = Array.from(
      { length: lines },
      (_, index) => `${first}${String(index + 1).padStart(2, "0")} is one line of the first answer`,
    ).join("\n");
    this.events.push(says(`${answer}\n${marker}`));
    this.reply("session/prompt", id, { stopReason: "end_turn" });
    if (this.fault !== "earlyEndBelieved") this.endTurn(running.turnId);
    this.state = "idle";
    return this.admitted(operationId, "conversationPrompt", { kind: "steered", target });
  }

  private idleSteer(operationId: string, text: string): Answer {
    if (this.fault === "idleSteerSentAsPrompt")
      this.request("session/prompt", { prompt: [{ text }] });
    if (this.fault === "idleSteerSentLater") this.late = text;
    return {
      error: {
        operationId,
        target,
        kind: "noActiveTurn",
        message:
          this.fault === "idleSteerWithoutNextMoves"
            ? "no running turn"
            : "no running turn; send a prompt, or use auto",
        effect: "none",
      },
    };
  }

  private endTurn(turnId: string): void {
    this.events.push({
      kind: "turnEnded",
      turnId,
      outcome: { kind: "ended", stop_reason: "endTurn", local_cause: null },
    });
  }

  private completed(): Json {
    return { kind: "promptCompleted", target, stopReason: "end_turn" };
  }

  private observed(args: Json): Json {
    const after = z.bigint().catch(0n).parse(args["afterSequence"]);
    return {
      target,
      generation: { serviceEpoch: this.epoch },
      attached: true,
      events: this.events
        .map((event, index) => ({ sequence: BigInt(index + 1), event }))
        .filter((event) => event.sequence > after),
      endReason: "deadlineReached",
      continuationGap: true,
      epoch: 0n,
    };
  }

  private admitted(operationId: string, kind: string, settled: Json): Answer {
    this.operation(operationId, kind, settled);
    return { result: { kind: "completed", operationId, target } };
  }

  private operation(operationId: string, kind: string, settled: Json): void {
    this.operations.set(operationId, { kind, settled });
    this.write(
      "INSERT INTO provider_operations VALUES (?, ?, ?, ?, ?, 'terminal', 'applied', 'confirmed', 1, 2)",
      [operationId, kind, STAND_IN_SERVICE, target.endpoint.endpointId, SESSION],
    );
  }

  private snapshot(operationId: string): Json {
    return {
      operationId,
      operation: this.operations.get(operationId)?.["kind"],
      target,
      stage: "terminal",
      effect: "applied",
      reconciliation: "confirmed",
    };
  }

  private write(sql: string, values: readonly string[]): void {
    const database = new DatabaseSync(this.store);
    database.prepare(sql).run(...values);
    database.close();
  }

  private request(method: string, params: Json): number {
    this.requestId += 1;
    this.frame("hostToAgent", method, SESSION, { id: this.requestId, method, params });
    return this.requestId;
  }

  private reply(method: string, id: number, result: Json): void {
    this.frame("agentToHost", method, SESSION, { id, result });
  }

  private frame(direction: string, method: string, sessionId: string | null, frame: Json): void {
    const entry = {
      connection: "scripted",
      sequence: this.sequence,
      monotonicMs: this.sequence,
      direction,
      disposition: "forwarded",
      method,
      sessionId,
      frame: { jsonrpc: "2.0", ...frame },
    };
    this.sequence += 1;
    appendFileSync(this.wirePath, `${JSON.stringify(entry)}\n`);
  }
}

export interface ScriptedHost {
  readonly url: string;
  readonly plan: ControlPlan;
  readonly calls: readonly string[];
  readonly store: string;
}

/** Runs `drive` against one Host lifetime per phase, over one store, then removes everything. */
export async function withScriptedHosts(
  fault: RouterFault,
  drive: (
    host: (lifetime: "seed" | "reopen" | "single", name: string) => Promise<ScriptedHost>,
  ) => Promise<void>,
): Promise<void> {
  const root = mkdtempSync(join(tmpdir(), "concurrent-steer-"));
  const store = join(root, "provider-operations.sqlite");
  const database = new DatabaseSync(store);
  database.exec(
    "CREATE TABLE provider_session_records (target_service_id TEXT, target_endpoint_id TEXT, target_session_id TEXT, created_by_json TEXT, approver_json TEXT); CREATE TABLE provider_operations (operation_id TEXT, operation_kind TEXT, target_service_id TEXT, target_endpoint_id TEXT, target_session_id TEXT, stage TEXT, effect TEXT, reconciliation_state TEXT, admitted_at_ms INTEGER, terminal_at_ms INTEGER);",
  );
  database.close();
  const seedRecord = join(root, "seed.json");
  const servers: { close(): Promise<void> }[] = [];
  try {
    await drive(async (lifetime, name) => {
      const gateDirectory = join(root, `gate-${lifetime}`);
      const evidence = join(root, `evidence-${lifetime}`);
      mkdirSync(gateDirectory);
      mkdirSync(evidence);
      const epoch = lifetime === "reopen" ? REOPENED_EPOCH : STAND_IN_EPOCH;
      const host = new ScriptedLifetime({
        wirePath: join(gateDirectory, "wire.jsonl"),
        store,
        fault,
        epoch,
        reopened: lifetime === "reopen",
      });
      const server = createServer((request, response) => {
        let body = "";
        request.on("data", (chunk: Buffer) => (body += chunk.toString("utf8")));
        request.on("end", () => {
          const call = callSchema.parse(decode(body));
          const answer = host.answer(call.params.name, call.params.arguments);
          response.setHeader("content-type", "application/json");
          response.end(
            encode({
              jsonrpc: "2.0",
              id: call.id,
              result:
                "error" in answer
                  ? { isError: true, structuredContent: answer.error }
                  : { structuredContent: answer.result },
            }),
          );
        });
      });
      const port = await listenOnTestPort(server);
      servers.push({
        close: () => {
          server.closeAllConnections();
          return new Promise((resolve) => server.close(() => resolve()));
        },
      });
      const restart =
        lifetime === "single"
          ? undefined
          : lifetime === "seed"
            ? { phase: "seed", record: seedRecord }
            : { phase: "reopen", record: seedRecord, sha256: "0".repeat(64) };
      const plan = standInPlan({ root, receipt: root }, [name], {
        endpointId: "antigravity-local",
        expectedServiceEpoch: epoch,
        evidence,
        peer: {
          kind: "provider",
          selection: {
            ...SELECTION,
            selectOnCreate: true,
            selectOnRestore: true,
            requiredOptions: {},
          },
        },
        sessionControl: {
          gateDirectory,
          restore: "load",
          savedMode: "auto",
          ...(restart === undefined ? {} : { restart }),
        },
      });
      return { url: `http://127.0.0.1:${port}/mcp`, plan, calls: host.calls, store };
    });
  } finally {
    for (const server of servers) await server.close();
    rmSync(root, { recursive: true, force: true });
  }
}
