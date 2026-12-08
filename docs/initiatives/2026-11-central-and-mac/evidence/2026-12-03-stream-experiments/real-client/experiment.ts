// Client-load experiment entry. Extended copy of tmp/2026-12-03-screen-events/experiment.ts:
// runs the vendored OpenCode TUI against a scripted in-process shim (same launch shape as
// apps/agentswitchboard-tui/render-attachment.ts) and adds what a load measurement needs:
// generated history of any length, timed page responses, a high-rate event emitter, a
// process sampler (memory, CPU, event-loop delay) and scripted load programs.
// Evidence gathering only. All content is synthetic.
import { createWriteStream, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { isolateLaunchProfile } from "#app/launch-profile";
import { installLaunchTransport, syntheticOrigin } from "#app/launch-transport";
import { createHistory, historyIndexOfID, type HistoryMessage, type HistorySpec } from "./history";
import { runProgram, type ProgramSpec } from "./programs";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

interface Scenario {
  readonly name: string;
  readonly sessionID: string;
  readonly title?: string;
  readonly history: HistorySpec;
  /** Messages after the generated history (for example the user message a live turn answers). */
  readonly extraMessages?: JsonObject[];
  readonly modelContext?: number;
  // Experiment-only TUI config overrides (e.g. session.verbosity). The real app passes none.
  readonly config?: JsonObject;
  readonly program: ProgramSpec;
}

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
const epochNow = (): number => performance.timeOrigin + performance.now();
const enteredAt = epochNow();
const scenarioPath = parsed.values.scenario!;
const out = parsed.values.out!;
const tmux = parsed.values.tmux!;
const tmuxSocket = parsed.values["tmux-socket"]!;
const tmuxTarget = parsed.values["tmux-target"]!;
// Unix socket paths are limited to ~104 bytes, so the socket is relative to this folder.
const tmuxCwd = parsed.values["tmux-cwd"]!;
mkdirSync(out, { recursive: true });
const scenario = JSON.parse(readFileSync(scenarioPath, "utf8")) as Scenario;

// Buffered trace: one JSON line per record, written asynchronously so tracing does not stall the screen.
const traceStream = createWriteStream(join(out, "trace.jsonl"), { flags: "a" });
const trace = (event: Record<string, unknown>): void => {
  const at = epochNow();
  traceStream.write(`${JSON.stringify({ t: Math.round(at - enteredAt), at: Math.round(at * 10) / 10, ...event })}\n`);
};
const flushTrace = (): Promise<void> => new Promise((done) => traceStream.write("", () => done()));
trace({ kind: "mark", name: "entry", timeOrigin: performance.timeOrigin });

const profile = isolateLaunchProfile();
const directory = process.cwd();
const sessionID = scenario.sessionID;
const location = { directory };

// ---- History -----------------------------------------------------------------------------------
const history = createHistory(scenario.history, Date.now());
const extraMessages = (scenario.extraMessages ?? []).map((message) => ({
  ...message,
  time: { created: Date.now() - 20_000 },
})) as HistoryMessage[];
const totalMessages = (): number => history.count + extraMessages.length;
const messageAt = (index: number): HistoryMessage =>
  index < history.count ? history.at(index) : extraMessages[index - history.count]!;
const indexOfMessage = (id: string): number => {
  const generated = historyIndexOfID(id);
  if (generated !== undefined) return generated;
  const extra = extraMessages.findIndex((message) => message.id === id);
  return extra < 0 ? -1 : history.count + extra;
};
trace({ kind: "mark", name: "history-ready", mode: scenario.history.mode, count: history.count, buildMs: history.buildMs });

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
    limit: { context: scenario.modelContext ?? 200_000, output: 1024 },
    time: { released: 1_700_000_000_000 },
    variants: [],
    cost: [],
  },
];
const providers = [
  { id: model.providerID, name: "In-process fixture", activation: "enabled", package: "fixture" },
];
const created = Date.now() - 3_600_000;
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
  title: scenario.title ?? `Load ${scenario.name}`,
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
// The screen aborts and reconnects a stream that is silent for 45 s (`client/src/solid/connection.ts:33-34, :91`),
// then re-reads the newest page. The app's own shim sends this comment too (`open-code-stream.ts:25-27`).
setInterval(() => {
  const bytes = encoder.encode(": keepalive\n\n");
  for (const controller of listeners) controller.enqueue(bytes);
}, 15_000).unref();
let eventSeq = 0;
const emitted = { events: 0, bytes: 0, shimMs: 0 };
/** Sends one event. `quiet` skips the per-event trace line (used for high-rate streams). */
function sendEvent(type: string, data: JsonObject, quiet = false): void {
  const started = performance.now();
  const event = {
    id: `evt_exp_${String(++eventSeq).padStart(8, "0")}`,
    created: Date.now(),
    type,
    data: type.startsWith("session.") && !("sessionID" in data) ? { sessionID, ...data } : data,
  };
  const bytes = encoder.encode(`data: ${JSON.stringify(event)}\n\n`);
  for (const controller of listeners) controller.enqueue(bytes);
  emitted.events++;
  emitted.bytes += bytes.byteLength;
  emitted.shimMs += performance.now() - started;
  if (!quiet) {
    const text = typeof data.text === "string" ? { text: `<${data.text.length} chars>` } : {};
    trace({ kind: "sse-send", listeners: listeners.size, bytes: bytes.byteLength, event: { ...event, data: { ...event.data, ...text } } });
  }
}

// ---- HTTP shim -------------------------------------------------------------------------------
interface RecordedRequest {
  readonly index: number;
  readonly method: string;
  readonly path: string;
  readonly at: number;
}
const requests: RecordedRequest[] = [];
const pages = { requests: 0, messagesServed: 0, oldestServedIndex: Number.POSITIVE_INFINITY };
let firstPageSeen = false;

function refuse(status: number, tag: string, message: string): Response {
  return Response.json({ _tag: tag, message }, { status });
}
const atLocation = (data: unknown): Response => Response.json({ location, data });

// Newest-first page by index: the shim holds (or can build) every message and slices by position.
function messagePage(query: URLSearchParams): Response {
  const started = performance.now();
  const sequence = ++pages.requests;
  const limit = Number(query.get("limit") ?? 50);
  const order = query.get("order") ?? "desc";
  const cursor = query.get("cursor") ?? undefined;
  if (order !== "desc" || query.get("type")) return refuse(400, "BadRequest", "Only newest-first pages are scripted");
  const first = cursor === undefined ? totalMessages() - 1 : indexOfMessage(cursor) - 1;
  const data: HistoryMessage[] = [];
  for (let index = first; index >= 0 && data.length < limit; index--) data.push(messageAt(index));
  const oldest = first - data.length + 1;
  const next = oldest > 0 ? (data.at(-1)?.id as string | undefined) : undefined;
  const body = encoder.encode(JSON.stringify({ data, cursor: { next } }));
  const buildMs = performance.now() - started;
  pages.messagesServed += data.length;
  pages.oldestServedIndex = Math.min(pages.oldestServedIndex, oldest);
  trace({ kind: "page", sequence, limit, cursor, count: data.length, bytes: body.byteLength, buildMs, newest: first, oldest, next });
  // A zero-buffer stream: `pull` runs only when the client reads, so the trace shows when the
  // client took the body and when it asked again after the last byte (= it finished reading).
  let handed = false;
  const stream = new ReadableStream<Uint8Array>(
    {
      pull(controller) {
        if (!handed) {
          handed = true;
          controller.enqueue(body);
          trace({ kind: "page-body-taken", sequence });
          return;
        }
        controller.close();
        trace({ kind: "page-body-drained", sequence });
      },
    },
    { highWaterMark: 0 },
  );
  return new Response(stream, { headers: { "content-type": "application/json" } });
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
  const isPage = request.method === "GET" && path === `${sessionPath}/message`;
  if (isPage && !firstPageSeen) trace({ kind: "mark", name: "first-page-request" });
  const response = respond(request.method, path, url.searchParams, body, request.signal);
  requests.push({ index: requests.length, method: request.method, path, at: epochNow() });
  trace({ kind: "request", method: request.method, path, query, body, status: response.status });
  if (isPage) firstPageSeen = true;
  return response;
}

function respond(method: string, path: string, query: URLSearchParams, body: unknown, signal: AbortSignal): Response {
  if (method === "POST") {
    if (path === "/api/rpc/opencode.goal/get") return refuse(404, "NotFound", "Capability unavailable");
    if (path === `${sessionPath}/model` || path === `${sessionPath}/agent`) return new Response(null, { status: 204 });
    if (path === `${sessionPath}/interrupt`) return Response.json({ interrupted: true });
    void body;
    return refuse(400, "BadRequest", "Not handled by the experiment shim");
  }
  if (method === "DELETE") return new Response(null, { status: 204 });
  if (method !== "GET") return refuse(400, "BadRequest", "Not handled by the experiment shim");

  const single = new RegExp(`^${sessionPath}/message/([^/]+)$`).exec(path);
  if (single) {
    const index = indexOfMessage(single[1]!);
    return index >= 0 && index < totalMessages()
      ? Response.json({ data: messageAt(index) })
      : refuse(404, "NotFound", "Unknown message");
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
      return Response.json({ data: {} });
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

// ---- Process sampler ---------------------------------------------------------------------------
// Every 250 ms: resident memory, JS heap, cumulative CPU time of the whole process (all threads),
// the worst event-loop delay seen by a 5 ms timer, and the shim's own counters.
let worstLoopDelay = 0;
let lastTick = performance.now();
setInterval(() => {
  const now = performance.now();
  worstLoopDelay = Math.max(worstLoopDelay, now - lastTick - 5);
  lastTick = now;
}, 5).unref();
function sample(label?: string): void {
  const memory = process.memoryUsage();
  const cpu = process.cpuUsage();
  trace({
    kind: "sample",
    label,
    rss: memory.rss,
    heapUsed: memory.heapUsed,
    external: memory.external,
    cpuUserUs: cpu.user,
    cpuSystemUs: cpu.system,
    worstLoopDelayMs: Math.round(worstLoopDelay * 10) / 10,
    messagesServed: pages.messagesServed,
    pageRequests: pages.requests,
    emittedEvents: emitted.events,
    emittedBytes: emitted.bytes,
    shimEmitMs: Math.round(emitted.shimMs * 10) / 10,
  });
  worstLoopDelay = 0;
}
setInterval(() => sample(), 250).unref();

// ---- Script ----------------------------------------------------------------------------------
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
function tmuxRun(...args: string[]): string {
  const result = Bun.spawnSync([tmux, "-S", tmuxSocket, ...args], { cwd: tmuxCwd });
  return result.stdout.toString();
}
function capture(label: string): string {
  const plain = tmuxRun("capture-pane", "-p", "-t", tmuxTarget);
  writeFileSync(join(out, `${label}.txt`), plain);
  trace({ kind: "capture", label });
  return plain;
}
async function waitFor(predicate: () => boolean, timeout: number, interval = 20): Promise<boolean> {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (predicate()) return true;
    await sleep(interval);
  }
  return predicate();
}

async function runScript(): Promise<void> {
  await waitFor(() => firstPageSeen && listeners.size > 0, 60_000);
  trace({ kind: "mark", name: "script-start", firstPageSeen, listeners: listeners.size });
  try {
    await runProgram(scenario.program, {
      out,
      epochNow,
      sleep,
      waitFor,
      trace,
      sample,
      sendEvent,
      capture,
      keys: (...keys: string[]) => {
        tmuxRun("send-keys", "-t", tmuxTarget, ...keys);
      },
      pages,
      emitted,
      totalMessages,
      model,
    });
  } catch (error) {
    trace({ kind: "script-error", message: error instanceof Error ? `${error.message}\n${error.stack}` : String(error) });
  }
  sample("script-done");
  trace({ kind: "mark", name: "script-done" });
  await flushTrace();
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
trace({ kind: "launch", scenario: scenario.name, directory, profile: profile.root, origin: syntheticOrigin, pid: process.pid });
const { Effect } = await import("../../../vendors/opencode/packages/tui/node_modules/effect/dist/index.js");
const { layer: nodeFileSystem } = await import(
  "../../../vendors/opencode/packages/cli/node_modules/@effect/platform-node/dist/NodeFileSystem.js"
);
const { run } = await import("#opencode-tui");
const { Global } = await import("#opencode-global");
trace({ kind: "mark", name: "modules-loaded" });
sample("before-run");
void runScript().catch((error) => trace({ kind: "script-error", message: String(error) }));
try {
  trace({ kind: "mark", name: "tui-run" });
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
  await flushTrace();
  transport.close();
  profile.close();
}
