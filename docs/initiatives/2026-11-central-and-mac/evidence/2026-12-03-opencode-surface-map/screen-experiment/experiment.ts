// Experiment entry: runs the vendored OpenCode TUI against a scripted in-process shim.
// Same launch shape as apps/agentswitchboard-tui/render-attachment.ts (profile isolation,
// fetch/WebSocket guards, run(tuiInput) under Effect), but the shim serves a scenario file:
// a message page, an SSE script, and recorded requests. Evidence gathering only.
import { existsSync, mkdirSync, readFileSync, writeFileSync, appendFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { isolateLaunchProfile } from "#app/launch-profile";
import { installLaunchTransport, syntheticOrigin } from "#app/launch-transport";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

interface Scenario {
  readonly name: string;
  readonly sessionID: string;
  readonly title?: string;
  readonly startDelay?: number;
  readonly pace?: number;
  readonly messages: Json[];
  readonly messageSets?: Record<string, Json[]>;
  readonly active?: JsonObject;
  readonly modelContext?: number;
  readonly shellOutput?: Record<string, JsonObject>;
  // Experiment-only TUI config overrides (e.g. session.verbosity). The real app passes none.
  readonly config?: JsonObject;
  readonly steps: Step[];
}

type Step = JsonObject & { delay?: number };

const parsed = parseArgs({
  options: {
    scenario: { type: "string" },
    out: { type: "string" },
    tmux: { type: "string" },
    "tmux-socket": { type: "string" },
    "tmux-target": { type: "string" },
    "tmux-cwd": { type: "string" },
  },
});
const scenarioPath = parsed.values.scenario!;
const out = parsed.values.out!;
const tmux = parsed.values.tmux!;
const tmuxSocket = parsed.values["tmux-socket"]!;
const tmuxTarget = parsed.values["tmux-target"]!;
// Unix socket paths are limited to ~104 bytes, so the socket is relative to this folder.
const tmuxCwd = parsed.values["tmux-cwd"]!;
mkdirSync(join(out, "triggers"), { recursive: true });
const scenario = JSON.parse(readFileSync(scenarioPath, "utf8")) as Scenario;
const traceFile = join(out, "trace.jsonl");
const launchedAt = Date.now();
const trace = (event: Record<string, unknown>): void => {
  appendFileSync(traceFile, `${JSON.stringify({ t: Date.now() - launchedAt, ...event })}\n`);
};

const profile = isolateLaunchProfile();
const directory = process.cwd();
const sessionID = scenario.sessionID;
const location = { directory };
let lastPrompt: JsonObject | undefined;

// "$T-5000" -> now - 5000; "$DIR" -> directory; "$SESSION" -> session id; "$LOCATION" -> location object;
// "$PROMPT_ID" / "$PROMPT_DELIVERY" / "$PROMPT_TEXT" -> fields of the last POST .../prompt body.
function resolve(value: Json): Json {
  if (typeof value === "string") {
    const time = /^\$T([+-]\d+)?$/.exec(value);
    if (time) return Date.now() + Number(time[1] ?? 0);
    if (value === "$LOCATION") return { ...location };
    if (value === "$PROMPT_ID") return (lastPrompt?.id as string) ?? "msg_missing_prompt";
    if (value === "$PROMPT_DELIVERY") return (lastPrompt?.delivery as string) ?? "steer";
    if (value === "$PROMPT_TEXT") return (lastPrompt?.text as string) ?? "";
    return value.replaceAll("$DIR", directory).replaceAll("$SESSION", sessionID);
  }
  if (Array.isArray(value)) return value.map(resolve);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, resolve(item)]));
  return value;
}

let messages = resolve(scenario.messages) as JsonObject[];
let active = (scenario.active ?? {}) as JsonObject;

const model = { id: "fixture", providerID: "fixture" };
const agent = {
  id: "fixture",
  name: "Fixture",
  model,
  request: { settings: {}, headers: {}, body: {} },
  mode: "primary",
  hidden: false,
  permissions: [],
};
const catalog = [
  {
    ...model,
    modelID: model.id,
    name: "Fixture model",
    status: "active",
    enabled: true,
    capabilities: { tools: true, input: ["text"], output: ["text"] },
    limit: { context: scenario.modelContext ?? 10000, output: 1024 },
    time: { released: 1_700_000_000_000 },
    variants: [],
    cost: [],
  },
];
const providers = [
  { id: model.providerID, name: "In-process fixture", activation: "enabled", package: "fixture" },
];
const created = launchedAt - 3_600_000;
const project = {
  id: "prj_experiment",
  canonical: directory,
  name: "example-project",
  time: { created, updated: created, active: created },
  sandboxes: [],
};
const session = {
  id: sessionID,
  projectID: project.id,
  location,
  agent: agent.id,
  model,
  title: scenario.title ?? `Experiment ${scenario.name}`,
  cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created, updated: created },
};
const sessionPath = `/api/session/${sessionID}`;
const emptyLocationLists = new Set([
  "/api/command",
  "/api/skill",
  "/api/integration",
  "/api/mcp",
  "/api/reference",
  "/api/shell",
  "/api/form",
  "/api/plugin",
  "/api/vcs/status",
  "/api/vcs/branch",
  "/api/vcs/diff",
]);

// ---- SSE stream ------------------------------------------------------------------------------
const encoder = new TextEncoder();
const listeners = new Set<ReadableStreamDefaultController<Uint8Array>>();
let streamsOpened = 0;
function openStream(signal: AbortSignal): Response {
  const ordinal = ++streamsOpened;
  let self: ReadableStreamDefaultController<Uint8Array> | undefined;
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      self = controller;
      controller.enqueue(
        encoder.encode(`data: ${JSON.stringify({ id: "evt_exp_connected", type: "server.connected", data: {} })}\n\n`),
      );
      listeners.add(controller);
      trace({ kind: "sse-open", ordinal });
      signal.addEventListener(
        "abort",
        () => {
          if (listeners.delete(controller)) trace({ kind: "sse-client-abort", ordinal });
          try {
            controller.close();
          } catch {}
        },
        { once: true },
      );
    },
    cancel() {
      if (self && listeners.delete(self)) trace({ kind: "sse-client-cancel", ordinal });
    },
  });
  return new Response(body, { headers: { "content-type": "text/event-stream" } });
}
function closeStreams(): void {
  for (const controller of listeners) {
    try {
      controller.close();
    } catch {}
  }
  trace({ kind: "sse-server-close", listeners: listeners.size });
  listeners.clear();
}
let eventSeq = 0;
function sendEvent(template: JsonObject, raw: boolean): void {
  const event = resolve(template) as JsonObject;
  if (!raw) {
    event.id ??= `evt_exp_${String(++eventSeq).padStart(4, "0")}`;
    event.created ??= Date.now();
    const data = event.data;
    if (
      typeof event.type === "string" &&
      event.type.startsWith("session.") &&
      data &&
      typeof data === "object" &&
      !Array.isArray(data) &&
      !("sessionID" in data)
    )
      event.data = { sessionID, ...data };
  }
  const bytes = encoder.encode(`data: ${JSON.stringify(event)}\n\n`);
  for (const controller of listeners) controller.enqueue(bytes);
  trace({ kind: "sse-send", listeners: listeners.size, event });
}

// ---- HTTP shim -------------------------------------------------------------------------------
interface RecordedRequest {
  readonly index: number;
  readonly method: string;
  readonly path: string;
}
const requests: RecordedRequest[] = [];
let firstPageSeen = false;

function refuse(status: number, tag: string, message: string): Response {
  return Response.json({ _tag: tag, message }, { status });
}
const atLocation = (data: unknown): Response => Response.json({ location, data });

function messagePage(query: URLSearchParams): Response {
  const limit = Number(query.get("limit") ?? 50);
  const order = query.get("order") ?? "desc";
  const cursor = query.get("cursor") ?? undefined;
  const type = query.get("type");
  const entries = messages.filter((message) => !type || message.type === type);
  if (order === "desc") entries.reverse();
  const offset = cursor === undefined ? 0 : entries.findIndex((entry) => entry.id === cursor) + 1;
  const data = entries.slice(offset, offset + limit);
  const next = offset + limit < entries.length ? data.at(-1)?.id : undefined;
  return Response.json({ data, cursor: { next } });
}

async function route(request: Request): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname;
  const query = Object.fromEntries(url.searchParams);
  let body: unknown;
  if (request.method !== "GET" && request.method !== "HEAD") {
    const text = await request.text();
    try {
      body = text ? JSON.parse(text) : undefined;
    } catch {
      body = text;
    }
  }
  const response = respond(request.method, path, url.searchParams, body, request.signal);
  const recorded = { index: requests.length, method: request.method, path };
  requests.push(recorded);
  trace({ kind: "request", method: request.method, path, query, body, status: response.status });
  if (request.method === "GET" && path === `${sessionPath}/message`) firstPageSeen = true;
  return response;
}

function respond(method: string, path: string, query: URLSearchParams, body: unknown, signal: AbortSignal): Response {
  if (method === "POST") {
    if (path === "/api/rpc/opencode.goal/get") return refuse(404, "NotFound", "Capability unavailable");
    if (path === `${sessionPath}/model` || path === `${sessionPath}/agent`) return new Response(null, { status: 204 });
    if (path === `${sessionPath}/prompt`) {
      const prompt = body as JsonObject;
      lastPrompt = prompt;
      return Response.json({
        data: {
          id: prompt.id,
          sessionID,
          time: { created: Date.now() },
          type: "user",
          delivery: prompt.delivery ?? "steer",
          payload: { text: prompt.text },
        },
      });
    }
    if (path === `${sessionPath}/interrupt`) return Response.json({ interrupted: true });
    if (/^\/api\/session\/[^/]+\/permission\/[^/]+\/reply$/.test(path)) return new Response(null, { status: 204 });
    if (/^\/api\/session\/[^/]+\/form\/[^/]+\/reply$/.test(path)) return new Response(null, { status: 204 });
    return refuse(400, "BadRequest", "Not handled by the experiment shim");
  }
  if (method === "DELETE") return new Response(null, { status: 204 });
  if (method !== "GET") return refuse(400, "BadRequest", "Not handled by the experiment shim");

  const shellOutput = /^\/api\/shell\/([^/]+)\/output$/.exec(path);
  if (shellOutput) {
    const data = scenario.shellOutput?.[shellOutput[1]!];
    return data ? Response.json({ location, data }) : refuse(404, "NotFound", "Unknown shell");
  }
  const single = new RegExp(`^${sessionPath}/message/([^/]+)$`).exec(path);
  if (single) {
    const found = messages.find((message) => message.id === single[1]);
    return found ? Response.json({ data: found }) : refuse(404, "NotFound", "Unknown message");
  }
  switch (path) {
    case "/api/info":
      return Response.json({
        version: "0.1.0",
        pid: process.pid,
        urls: [],
        paths: { tmp: profile.temporary },
        capabilities: { persistentPty: false },
      });
    case "/api/fs/list":
      return query.has("path") ? refuse(404, "NotFound", "Capability unavailable") : atLocation([]);
    case "/api/location":
      return Response.json({ ...location, project: { id: project.id, directory, canonical: directory } });
    case "/api/event":
      return openStream(signal);
    case "/api/session":
      return Response.json({
        data: query.get("parentID") && query.get("parentID") !== "null" ? [] : [session],
        cursor: {},
      });
    case "/api/session/active":
      return Response.json({ data: active });
    case sessionPath:
      return Response.json({ data: session });
    case `${sessionPath}/message`:
      return messagePage(query);
    case `${sessionPath}/inbox`:
    case `${sessionPath}/form`:
    case `${sessionPath}/permission`:
    case "/api/permission/request":
    case "/api/permission/saved":
      return Response.json({ data: [] });
    case "/api/project":
      return Response.json([project]);
    case "/api/vcs":
      return atLocation({ branch: {} });
    case "/api/vcs/base":
    case "/api/experimental/usage/limits":
      return atLocation(null);
    case "/api/config":
      return Response.json([]);
    case "/api/mcp/resource":
      return atLocation({ resources: [], templates: [] });
    case "/api/experimental/migration/v1":
      return Response.json({ status: "completed" });
    case "/api/agent":
      return atLocation([agent]);
    case "/api/model":
      return atLocation(catalog);
    case "/api/provider":
      return atLocation(providers);
    default:
      return emptyLocationLists.has(path) ? atLocation([]) : refuse(404, "NotFound", "Capability unavailable");
  }
}

// ---- Script ----------------------------------------------------------------------------------
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
function tmuxRun(...args: string[]): string {
  const result = Bun.spawnSync([tmux, "-S", tmuxSocket, ...args], { cwd: tmuxCwd });
  return result.stdout.toString();
}
function capture(label: string): void {
  const plain = tmuxRun("capture-pane", "-p", "-t", tmuxTarget);
  writeFileSync(join(out, `${label}.txt`), plain);
  writeFileSync(join(out, `${label}.ansi`), tmuxRun("capture-pane", "-p", "-e", "-t", tmuxTarget));
  trace({ kind: "capture", label });
}
async function waitFor(predicate: () => boolean, timeout: number): Promise<boolean> {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (predicate()) return true;
    await sleep(50);
  }
  return predicate();
}

async function runScript(): Promise<void> {
  await waitFor(() => firstPageSeen && listeners.size > 0, 30_000);
  trace({ kind: "script-start", firstPageSeen, listeners: listeners.size });
  await sleep(scenario.startDelay ?? 1500);
  const pace = scenario.pace ?? 250;
  for (const [index, step] of scenario.steps.entries()) {
    if (step.delay !== undefined) await sleep(step.delay);
    trace({ kind: "step", index, step: Object.keys(step).filter((key) => key !== "delay")[0] });
    if (step.event) {
      sendEvent(step.event as JsonObject, step.raw === true);
      if (step.delay === undefined) await sleep(pace);
    } else if (step.capture) {
      if (step.delay === undefined) await sleep(900);
      capture(step.capture as string);
    } else if (step.keys) {
      tmuxRun("send-keys", "-t", tmuxTarget, ...(step.keys as string[]));
      trace({ kind: "keys", keys: step.keys });
      await sleep(300);
    } else if (step.text) {
      tmuxRun("send-keys", "-l", "-t", tmuxTarget, step.text as string);
      trace({ kind: "typed", text: step.text });
      await sleep(300);
    } else if (step.pause) {
      const trigger = join(out, "triggers", step.pause as string);
      trace({ kind: "pause", trigger });
      await waitFor(() => existsSync(trigger), 600_000);
    } else if (step.wait) {
      await sleep(step.wait as number);
    } else if (step.setMessages) {
      messages = resolve(scenario.messageSets![step.setMessages as string]!) as JsonObject[];
      trace({ kind: "set-messages", key: step.setMessages, count: messages.length });
    } else if (step.setActive) {
      active = resolve(step.setActive) as JsonObject;
      trace({ kind: "set-active", active });
    } else if (step.closeStream) {
      closeStreams();
    } else if (step.waitForRequest) {
      const spec = step.waitForRequest as { method: string; path: string };
      const start = requests.length;
      const pattern = new RegExp(spec.path);
      const seen = await waitFor(
        () => requests.slice(start).some((r) => r.method === spec.method && pattern.test(r.path)),
        (step.timeout as number) ?? 10_000,
      );
      trace({ kind: "wait-for-request", spec, seen });
      await sleep(300);
    } else if (step.note) {
      trace({ kind: "note", note: step.note });
    }
  }
  trace({ kind: "script-done" });
  writeFileSync(join(out, "DONE"), "");
}

// ---- Launch (mirrors render-attachment.ts) ---------------------------------------------------
const launchConfig = {
  get: async () => ({
    plugins: [],
    experimental: { "client-mcp": false },
    attention: { sound: false, notifications: false },
    prompt: { editor: false },
    ...(scenario.config ?? {}),
  }),
  update: async (): Promise<never> => {
    throw new Error("TUI configuration is managed by the app");
  },
};

const transport = installLaunchTransport(route as never, (event) => trace({ kind: "transport", ...event }));
trace({ kind: "launch", scenario: scenario.name, directory, profile: profile.root, origin: syntheticOrigin });
const { Effect } = await import("../../vendors/opencode/packages/tui/node_modules/effect/dist/index.js");
const { layer: nodeFileSystem } = await import(
  "../../vendors/opencode/packages/cli/node_modules/@effect/platform-node/dist/NodeFileSystem.js"
);
const { run } = await import("#opencode-tui");
const { Global } = await import("#opencode-global");
void runScript().catch((error) => trace({ kind: "script-error", message: String(error) }));
try {
  await Effect.runPromise(
    run({
      app: { name: "AgentSwitchboard TUI", version: "0.1.0", channel: "composition" },
      server: { endpoint: { url: syntheticOrigin }, local: false },
      args: { sessionID },
      config: launchConfig as never,
      packages: {
        prepare: async (): Promise<never> => {
          throw new Error("External plugins are disabled in attach-only mode");
        },
      },
      log: (level, message, tags) => {
        if (level === "debug") return;
        try {
          trace({ kind: "tui-log", level, message, tags });
        } catch {
          trace({ kind: "tui-log", level, message });
        }
      },
    }).pipe(
      Effect.provide(Global.layerWith({ home: profile.home, tmp: profile.temporary })),
      Effect.provide(nodeFileSystem),
    ),
  );
  trace({ kind: "tui-exit" });
} catch (error) {
  trace({ kind: "tui-error", message: error instanceof Error ? `${error.message}\n${error.stack}` : String(error) });
} finally {
  transport.close();
  profile.close();
}
