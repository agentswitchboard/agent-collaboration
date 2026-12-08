// Link-hidden experiment entry (copy of the client-load entry, 2026-12-03). The far side (farside.ts)
// produces a live turn; a link layer between it and the screen drops and returns, and either SHOWS the
// drop (ends the event stream, refuses calls) or HIDES it (keeps the stream open with keep-alives and
// delivers what was missed on return). Original header follows.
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
import { buildTimeline, compressBuffered, FarSide, type JsonObject as FarJson } from "./farside";
import { linkStatusPlugin, setLinkStatusLabel } from "./link-status";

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
  readonly mode: "control" | "shown" | "hidden-burst" | "hidden-whole";
  readonly outageMs: number;
  readonly preDropMs: number;
  readonly prompt: "none" | "P1" | "P2";
  readonly olderPages: number;
  /** Register the experiment's link-status plugin and drive its line from the shim's link state. */
  readonly plugin?: boolean;
  /** Send `tui.toast.show` events on drop and on return: "default" omits duration, a number sets it. */
  readonly toast?: "default" | number;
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
const timeline = buildTimeline({ preDropMs: scenario.preDropMs, outageMs: scenario.outageMs, realOutageMs: scenario.outageMs, tailMs: 4000 });
let far: FarSide | undefined;
const live = (): HistoryMessage[] => (far?.projector.live ?? []) as HistoryMessage[];
const totalMessages = (): number => history.count + extraMessages.length + live().length;
const messageAt = (index: number): HistoryMessage =>
  index < history.count
    ? history.at(index)
    : index < history.count + extraMessages.length
      ? extraMessages[index - history.count]!
      : live()[index - history.count - extraMessages.length]!;
const indexOfMessage = (id: string): number => {
  const generated = historyIndexOfID(id);
  if (generated !== undefined) return generated;
  const extra = extraMessages.findIndex((message) => message.id === id);
  if (extra >= 0) return history.count + extra;
  const found = live().findIndex((message) => message.id === id);
  return found < 0 ? -1 : history.count + extraMessages.length + found;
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
function sendEvent(type: string, data: JsonObject, quiet = false, id?: string, created?: number): void {
  const started = performance.now();
  const event = {
    id: id ?? `evt_exp_${String(++eventSeq).padStart(8, "0")}`,
    created: created ?? Date.now(),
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

// ---- Link layer ------------------------------------------------------------------------------
// "up" or "down". SHOWN: on drop the event streams are ended and every call is refused until return.
// HIDDEN: streams stay open (the 15 s keep-alive above keeps flowing), far-side events are buffered and
// calls that need the far side are held until return. Prompt POSTs follow the P1 / P2 policy in both.
let link: "up" | "down" = "up";
const releaseOnReturn: Array<() => void> = [];
const heldPrompts: Array<{ id: string; text: string }> = [];
const hiddenBuffer: Array<{ type: string; id: string; data: FarJson; created: number }> = [];
let droppedWhileShown = 0;
const farNow = (): number => (turnStartedAt === undefined ? 0 : epochNow() - turnStartedAt);
let turnStartedAt: number | undefined;
function forwardPrompt(id: string, text: string): void {
  far?.acceptPrompt(farNow(), id, text);
  trace({ kind: "prompt-forwarded", id, text });
}
function promptAnswer(path: string, body: any): Response {
  if (path === `${sessionPath}/model`) return new Response(null, { status: 204 });
  return Response.json({ data: { id: body.id, sessionID, type: "user", time: { created: Date.now() }, delivery: body.delivery ?? "steer", payload: { text: body.text } } });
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
  requests.push({ index: requests.length, method: request.method, path, at: epochNow() });
  const isPromptPost = request.method === "POST" && (path === `${sessionPath}/model` || path === `${sessionPath}/prompt`);
  if (isPromptPost) {
    const b = body as any;
    if (link === "up") {
      trace({ kind: "request", method: request.method, path, query, disposition: "answered", link });
      if (path === `${sessionPath}/prompt`) forwardPrompt(b.id, b.text);
      return promptAnswer(path, b);
    }
    if (scenario.prompt === "P1") {
      trace({ kind: "request", method: request.method, path, query, disposition: "answered-at-once-held", link });
      if (path === `${sessionPath}/prompt`) heldPrompts.push({ id: b.id, text: b.text });
      return promptAnswer(path, b);
    }
    trace({ kind: "request", method: request.method, path, query, disposition: "unanswered-until-return", link });
    return new Promise<Response>((resolve) =>
      releaseOnReturn.push(() => {
        trace({ kind: "response-released", method: request.method, path });
        if (path === `${sessionPath}/prompt`) forwardPrompt(b.id, b.text);
        resolve(promptAnswer(path, b));
      }),
    );
  }
  if (link === "down" && scenario.mode === "shown") {
    trace({ kind: "request", method: request.method, path, query, disposition: "refused-link-down", link });
    throw new TypeError("link down");
  }
  if (link === "down" && scenario.mode !== "control" && path !== "/api/event") {
    trace({ kind: "request", method: request.method, path, query, disposition: "held-link-down", link });
    return new Promise<Response>((resolve) =>
      releaseOnReturn.push(() => {
        trace({ kind: "response-released", method: request.method, path });
        resolve(respond(request.method, path, url.searchParams, body, request.signal));
      }),
    );
  }
  const response = respond(request.method, path, url.searchParams, body, request.signal);
  trace({ kind: "request", method: request.method, path, query, status: response.status, disposition: "served", link });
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
      return Response.json({ data: far?.projector.running ? { [sessionID]: { type: "running" } } : {} });
    case sessionPath:
      return Response.json({ data: session });
    case `${sessionPath}/message`:
      return messagePage(query);
    case `${sessionPath}/inbox`:
      return Response.json({ data: far?.projector.inbox ?? [] });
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
  // Link-hidden: the same pane with colour escapes, so a pending prompt row's border colour can be read.
  if (!label.startsWith("sweep")) writeFileSync(join(out, `${label}.ansi`), tmuxRun("capture-pane", "-e", "-p", "-t", tmuxTarget));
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

function keysLiteral(text: string): void {
  tmuxRun("send-keys", "-t", tmuxTarget, "-l", text);
}
const pad = (value: number, width: number): string => String(value).padStart(width, "0");

function deliver(event: { type: string; id: string; data: FarJson; created: number }): void {
  if (scenario.mode === "control" || link === "up") {
    sendEvent(event.type, event.data as JsonObject, event.type === "session.text.delta", event.id, event.created);
    return;
  }
  if (scenario.mode === "shown") {
    droppedWhileShown++;
    return;
  }
  hiddenBuffer.push(event);
}
let linkLostAt: number | undefined;
let linkLabelTimer: ReturnType<typeof setInterval> | undefined;
function showLinkLabel(): void {
  const seconds = Math.floor((epochNow() - linkLostAt!) / 1000);
  setLinkStatusLabel(`link lost ${seconds} s, catching up`);
}
function sendToast(message: string): void {
  const duration = scenario.toast === "default" ? {} : { duration: scenario.toast as number };
  // Sent straight onto the open stream (HIDDEN keeps it open through the outage).
  const event = { id: `evt_toast_${++eventSeq}`, created: Date.now(), type: "tui.toast.show", location: { directory }, data: { title: "toastmark link", message, variant: "warning", ...duration } };
  const bytes = encoder.encode(`data: ${JSON.stringify(event)}\n\n`);
  for (const controller of listeners) controller.enqueue(bytes);
  trace({ kind: "toast-sent", message, listeners: listeners.size, ...duration });
}
function dropLink(): void {
  if (scenario.plugin) {
    linkLostAt = epochNow();
    showLinkLabel();
    linkLabelTimer = setInterval(showLinkLabel, 1000);
    trace({ kind: "mark", name: "plugin-label-on" });
  }
  if (scenario.toast !== undefined) sendToast("toastmark link interrupted, catching up on return");
  link = "down";
  trace({ kind: "mark", name: "link-drop", far: farNow(), listeners: listeners.size });
  if (scenario.mode === "shown") {
    for (const controller of [...listeners]) {
      listeners.delete(controller);
      try {
        controller.close();
      } catch {}
    }
  }
}
function returnLink(): void {
  link = "up";
  trace({ kind: "mark", name: "link-return", far: farNow(), buffered: hiddenBuffer.length, droppedWhileShown, held: releaseOnReturn.length, heldPrompts: heldPrompts.length });
  for (const prompt of heldPrompts.splice(0)) forwardPrompt(prompt.id, prompt.text);
  for (const release of releaseOnReturn.splice(0)) release();
  if (scenario.mode === "hidden-burst" || scenario.mode === "hidden-whole") {
    const owed =
      scenario.mode === "hidden-whole"
        ? compressBuffered(hiddenBuffer.splice(0), (id) => (far!.projector.live.find((m) => m.id === id)!.content as any[]).findLast((p) => p.type === "text").text)
        : hiddenBuffer.splice(0);
    trace({ kind: "mark", name: "hidden-flush", events: owed.length, types: owed.reduce((acc: Record<string, number>, e) => ((acc[e.type] = (acc[e.type] ?? 0) + 1), acc), {}) });
    for (const event of owed) sendEvent(event.type, event.data as JsonObject, event.type === "session.text.delta", event.id, event.created);
  }
  // The shim has handed every owed event to the stream: it has caught up.
  if (scenario.plugin) {
    clearInterval(linkLabelTimer);
    setLinkStatusLabel(undefined);
    trace({ kind: "mark", name: "plugin-label-off" });
  }
  if (scenario.toast !== undefined) sendToast("toastmark link back, caught up");
}

async function runScript(): Promise<void> {
  await waitFor(() => firstPageSeen && listeners.size > 0, 60_000);
  trace({ kind: "mark", name: "script-start", firstPageSeen, listeners: listeners.size });
  const D = timeline.dropAt;
  const R = timeline.returnAt;
  try {
    await sleep(1500);
    capture("00-opened");
    turnStartedAt = epochNow();
    far = new FarSide(timeline, Date.now());
    trace({ kind: "mark", name: "turn-start", D, R, reply1Tokens: timeline.reply1Tokens, reply2Tokens: timeline.reply2Tokens, endAt: timeline.endAt });
    let dropped = false;
    let returned = false;
    const pump = setInterval(() => {
      const now = farNow();
      if (scenario.mode !== "control" && !dropped && now >= D) {
        dropped = true;
        dropLink();
      }
      if (dropped && !returned && now >= R) {
        returned = true;
        returnLink();
      }
      for (const event of far!.due(now)) deliver(event);
    }, 5);
    const until = async (farTime: number) => {
      const wait = farTime - farNow();
      if (wait > 0) await sleep(wait);
    };
    // Scroll up until the screen has asked for `olderPages` older pages.
    await until(1000);
    const target = 1 + scenario.olderPages;
    let presses = 0;
    while (pages.requests < target && farNow() < D - 1500) {
      tmuxRun("send-keys", "-t", tmuxTarget, "PageUp");
      presses++;
      await sleep(60);
    }
    trace({ kind: "mark", name: "scrolled", presses, pageRequests: pages.requests, messagesServed: pages.messagesServed, far: farNow() });
    await until(D - 400);
    capture("01-before-drop");
    if (scenario.prompt !== "none") {
      await until(D + 2000);
      keysLiteral("prompt one p0000001z");
      tmuxRun("send-keys", "-t", tmuxTarget, "Enter");
      trace({ kind: "mark", name: "prompt-1-typed", far: farNow() });
      await until(D + 2400);
      capture("02-prompt1-drawn");
      await until(D + 7000);
      keysLiteral("prompt two p0000002z");
      tmuxRun("send-keys", "-t", tmuxTarget, "Enter");
      trace({ kind: "mark", name: "prompt-2-typed", far: farNow() });
      await until(D + 7400);
      capture("03-prompt2-drawn");
    } else {
      await until(D + 1500);
      capture("02-outage-1500ms");
    }
    await until(D + Math.max(1500, (R - D) / 2));
    capture("04-outage-mid");
    await until(R - 300);
    capture("05-outage-end");
    for (const after of [500, 1500, 3000, 6000, 10000]) {
      await until(R + after);
      capture(`06-after-return-${pad(after, 5)}ms`);
    }
    await until(timeline.endAt + 1000);
    clearInterval(pump);
    capture("07-turn-ended-scroll-untouched");
    tmuxRun("send-keys", "-t", tmuxTarget, "End");
    await sleep(1500);
    capture("08-final-bottom");
    await sweepUp("sweep", "s0000001z");
  } catch (error) {
    trace({ kind: "script-error", message: error instanceof Error ? `${error.message}\n${error.stack}` : String(error) });
  }
  sample("script-done");
  trace({ kind: "mark", name: "script-done" });
  await flushTrace();
  writeFileSync(join(out, "DONE"), "");
}

/** Pages up through the transcript, saving each pane, until `stopText` is on screen. */
async function sweepUp(label: string, stopText: string, maximumPages = 400): Promise<void> {
  let previous = "";
  let unchanged = 0;
  for (let page = 0; page < maximumPages; page++) {
    const pane = capture(`${label}-${pad(page, 3)}`);
    if (pane.includes(stopText)) {
      trace({ kind: "sweep-complete", label, pages: page + 1 });
      return;
    }
    unchanged = pane === previous ? unchanged + 1 : 0;
    previous = pane;
    if (unchanged >= 4) {
      trace({ kind: "sweep-reached-top-without-stop-text", label, pages: page + 1 });
      return;
    }
    tmuxRun("send-keys", "-t", tmuxTarget, "PageUp");
    await sleep(170);
  }
  trace({ kind: "sweep-gave-up", label, pages: maximumPages });
}

// ---- Launch (mirrors render-attachment.ts) ---------------------------------------------------
// The link-status plugin lives in this binary. The plugin loader imports a module from disk, so
// `packages.prepare` answers with a folder holding one file that re-exports the in-binary object.
(globalThis as Record<string, unknown>).__expLinkStatusPlugin = linkStatusPlugin;
const pluginShimFolder = join(out, "plugin-shim");
const launchConfig = {
  get: async () => ({
    plugins: scenario.plugin ? ["exp-link-status"] : [],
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
const { Effect } = await import("../../vendors/opencode/packages/tui/node_modules/effect/dist/index.js");
const { layer: nodeFileSystem } = await import(
  "../../vendors/opencode/packages/cli/node_modules/@effect/platform-node/dist/NodeFileSystem.js"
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
        prepare: async (spec: string) => {
          trace({ kind: "plugin-prepare", spec });
          if (spec !== "exp-link-status") throw new Error("External plugins are disabled in attach-only mode");
          mkdirSync(pluginShimFolder, { recursive: true });
          writeFileSync(join(pluginShimFolder, "tui.js"), "export default globalThis.__expLinkStatusPlugin;\n");
          return { directory: pluginShimFolder };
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
