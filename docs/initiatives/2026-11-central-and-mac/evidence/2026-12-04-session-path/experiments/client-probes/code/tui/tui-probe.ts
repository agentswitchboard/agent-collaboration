// Client probes through the REAL, unchanged OpenCode TUI (vendored), launched the way
// apps/agentswitchboard-tui/render-attachment.ts launches it (in-process transport), against a scripted
// local feed. Launch section copied from tmp/2026-12-04-exp-link-hidden/experiment.ts. Synthetic content only.
// Scenarios: p1 (page read crossing queued events), p3a/p3b/p3c (held prompt reply), p4 (interrupt), p7 (warm switch).
import { createWriteStream, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { isolateLaunchProfile } from "#app/launch-profile";
import { installLaunchTransport, syntheticOrigin } from "#app/launch-transport";
import { probePlugin } from "./probe-plugin";

type Msg = Record<string, any>;
const parsed = parseArgs({ options: { scenario: { type: "string" }, out: { type: "string" }, tmux: { type: "string" }, "tmux-socket": { type: "string" }, "tmux-target": { type: "string" }, "tmux-cwd": { type: "string" } } });
const scenario = parsed.values.scenario!;
const out = parsed.values.out!;
const tmux = parsed.values.tmux!, tmuxSocket = parsed.values["tmux-socket"]!, tmuxTarget = parsed.values["tmux-target"]!, tmuxCwd = parsed.values["tmux-cwd"]!;
mkdirSync(out, { recursive: true });
const epochNow = (): number => performance.timeOrigin + performance.now();
const enteredAt = epochNow();
const traceStream = createWriteStream(join(out, "trace.jsonl"), { flags: "a" });
const trace = (event: Record<string, unknown>): void => { const at = epochNow(); traceStream.write(JSON.stringify({ t: Math.round(at - enteredAt), at: Math.round(at * 10) / 10, ...event }) + "\n"); };
const flushTrace = (): Promise<void> => new Promise((done) => traceStream.write("", () => done()));
(globalThis as any).__probeTrace = trace;
const profile = isolateLaunchProfile();
const directory = process.cwd();
const location = { directory };
const model = { id: "fixture", providerID: "fixture" };
const agent = { id: "fixture", name: "Fixture", model, request: { settings: {}, headers: {}, body: {} }, mode: "primary", hidden: false, permissions: [] };
const catalog = [{ ...model, modelID: model.id, name: "Fixture model", status: "active", enabled: true, capabilities: { tools: true, input: ["text"], output: ["text"] }, limit: { context: 200_000, output: 1024 }, time: { released: 1_700_000_000_000 }, variants: [], cost: [] }];
const providers = [{ id: model.providerID, name: "In-process fixture", activation: "enabled", package: "fixture" }];
const created = Date.now() - 3_600_000;
const project = { id: "prj_experiment", canonical: directory, name: "example-project", time: { created, updated: created, active: created }, sandboxes: [] };
const A = "ses_probeA0001", B = "ses_probeB0001";
const now0 = Date.now();
const asst = (id: string, content: Msg[], done: boolean, t: number): Msg => ({ id, type: "assistant", agent: "fixture", model, content, time: done ? { created: t, completed: t + 1 } : { created: t }, ...(done ? { finish: "stop" } : {}) });
const sessions: Record<string, { info: Msg; messages: Msg[]; inbox: Msg[]; running: boolean }> = {};
const addSession = (id: string, title: string, messages: Msg[]) => (sessions[id] = { info: { id, projectID: project.id, location, agent: agent.id, model, title, cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, time: { created, updated: created } }, messages, inbox: [], running: false });
if (scenario === "p1") {
  addSession(A, "probe p1", [{ id: "msg_a_0001", type: "user", text: "question one u0000001z", time: { created: now0 - 9000 } }, asst("msg_a_0002", [{ type: "text", text: "base-text MARKA " }], false, now0 - 8000)]);
  sessions[A]!.running = true;
} else if (scenario === "p7") {
  addSession(A, "probe A", [{ id: "msg_a_0001", type: "user", text: "question a0000001z", time: { created: now0 - 9000 } }, asst("msg_a_0002", [{ type: "text", text: "answer MARKA a0000002z" }], true, now0 - 8000)]);
  addSession(B, "probe B", [{ id: "msg_b_0001", type: "user", text: "question b0000001z", time: { created: now0 - 7000 } }, asst("msg_b_0002", [{ type: "text", text: "answer MARKB b0000002z" }], true, now0 - 6000)]);
} else {
  addSession(A, "probe " + scenario, [{ id: "msg_a_0001", type: "user", text: "question a0000001z", time: { created: now0 - 9000 } }, asst("msg_a_0002", [{ type: "text", text: "answer MARKA a0000002z" }], true, now0 - 8000)]);
}
const first = A;

// ---- SSE ----
const encoder = new TextEncoder();
const listeners = new Set<ReadableStreamDefaultController<Uint8Array>>();
let streamsOpened = 0;
function openStream(signal: AbortSignal): Response {
  const ordinal = ++streamsOpened;
  const body = new ReadableStream<Uint8Array>({ start(controller) {
    controller.enqueue(encoder.encode("data: " + JSON.stringify({ id: "evt_exp_connected", type: "server.connected", data: {} }) + "\n\n"));
    listeners.add(controller); trace({ kind: "sse-open", ordinal });
    signal.addEventListener("abort", () => { if (listeners.delete(controller)) trace({ kind: "sse-client-abort", ordinal }); try { controller.close(); } catch {} }, { once: true });
  } });
  return new Response(body, { headers: { "content-type": "text/event-stream" } });
}
setInterval(() => { const b = encoder.encode(": keepalive\n\n"); for (const c of listeners) c.enqueue(b); }, 15_000).unref();
let eventSeq = 0;
function sendEvent(sessionID: string, type: string, data: Msg): Msg {
  const event = { id: "evt_exp_" + String(++eventSeq).padStart(8, "0"), created: Date.now(), type, data: type.startsWith("session.") ? { sessionID, ...data } : data };
  const bytes = encoder.encode("data: " + JSON.stringify(event) + "\n\n");
  for (const c of listeners) c.enqueue(bytes);
  trace({ kind: "sse-send", listeners: listeners.size, event });
  return event;
}
function dropStreams(): void { for (const c of [...listeners]) { listeners.delete(c); try { c.close(); } catch {} } trace({ kind: "mark", name: "streams-dropped" }); }

// ---- HTTP feed ----
type Req = { method: string; path: string; query: URLSearchParams; body: any; bodyText: string; headers: Record<string, string>; signal: AbortSignal; at: number };
let intercept: ((req: Req) => Promise<Response> | Response | undefined) | undefined;
const requests: Req[] = [];
const refuse = (status: number, tag: string, message: string): Response => Response.json({ _tag: tag, message }, { status });
const atLocation = (data: unknown): Response => Response.json({ location, data });
const sessionOf = (path: string): string | undefined => /^\/api\/session\/(ses_[^/]+)/.exec(path)?.[1];
const firstPage: Record<string, boolean> = {};
async function route(request: Request): Promise<Response> {
  const url = new URL(request.url);
  const bodyText = request.method === "GET" || request.method === "HEAD" ? "" : await request.text();
  let body: any; try { body = bodyText ? JSON.parse(bodyText) : undefined; } catch { body = bodyText; }
  const req: Req = { method: request.method, path: url.pathname, query: url.searchParams, body, bodyText, headers: Object.fromEntries(request.headers.entries()), signal: request.signal, at: epochNow() };
  requests.push(req);
  if (url.pathname === "/api/rpc/probe.focus/report") { trace({ kind: "plugin-call-arrived", body }); return Response.json({ data: null }); }
  trace({ kind: "request", method: req.method, path: req.path, query: url.search, ...(req.method === "POST" ? { body: bodyText.slice(0, 300) } : {}) });
  const custom = await intercept?.(req);
  if (custom) { trace({ kind: "response", path: req.path, status: custom.status, intercepted: true }); return custom; }
  const response = respond(req);
  if (req.method === "GET" && req.path.endsWith("/message")) firstPage[sessionOf(req.path)!] = true;
  return response;
}
function messagePage(id: string, query: URLSearchParams): Response {
  const all = sessions[id]!.messages; const limit = Number(query.get("limit") ?? 50); const cursor = query.get("cursor");
  const start = cursor ? all.findIndex((m) => m.id === cursor) - 1 : all.length - 1;
  const data: Msg[] = []; for (let i = start; i >= 0 && data.length < limit; i--) data.push(structuredClone(all[i]!));
  const oldest = start - data.length + 1;
  trace({ kind: "page", session: id, count: data.length, newest: data[0]?.id });
  return Response.json({ data, cursor: { next: oldest > 0 ? data.at(-1)?.id : undefined } });
}
export function promptAnswer(sessionID: string, body: any): Response { return Response.json({ data: { id: body.id, sessionID, type: "user", time: { created: Date.now() }, delivery: body.delivery ?? "steer", payload: { text: body.text } } }); }
export function admit(sessionID: string, id: string, text: string): void {
  sendEvent(sessionID, "session.inbox.enqueued", { inboxID: id, item: { type: "user", payload: { text }, delivery: "steer" } });
  sessions[sessionID]!.messages.push({ id, type: "user", text, time: { created: Date.now() } });
  sendEvent(sessionID, "session.inbox.delivered", { inboxID: id });
}
function respond(req: Req): Response {
  const { method, path, query } = req; const sid = sessionOf(path); const s = sid ? sessions[sid] : undefined;
  if (method === "POST") {
    if (s && (path.endsWith("/model") || path.endsWith("/agent"))) return new Response(null, { status: 204 });
    if (s && path.endsWith("/prompt")) { const r = promptAnswer(sid!, req.body); queueMicrotask(() => admit(sid!, req.body.id, req.body.text)); return r; }
    if (s && path.endsWith("/interrupt")) return Response.json({ interrupted: true });
    if (s && path.endsWith("/view")) return new Response(null, { status: 204 });
    if (path === "/api/rpc/opencode.goal/get") return refuse(404, "NotFound", "Capability unavailable");
    return refuse(400, "BadRequest", "Not handled by the probe feed");
  }
  if (method === "DELETE") return new Response(null, { status: 204 });
  if (sid && !s) return Response.json({ _tag: "SessionNotFoundError", sessionID: sid, message: "unknown" }, { status: 404 });
  if (s) {
    const single = /\/message\/([^/]+)$/.exec(path);
    if (single) { const m = s.messages.find((x) => x.id === single[1]); return m ? Response.json({ data: m }) : Response.json({ _tag: "MessageNotFoundError", sessionID: sid, messageID: single[1], message: "unknown" }, { status: 404 }); }
    if (path === "/api/session/" + sid) return Response.json({ data: s.info });
    if (path.endsWith("/message")) return messagePage(sid!, query);
    if (path.endsWith("/inbox")) return Response.json({ data: s.inbox });
    if (path.endsWith("/form") || path.endsWith("/permission")) return Response.json({ data: [] });
    if (path.endsWith("/children")) return Response.json({ data: [], cursor: {} });
  }
  switch (path) {
    case "/api/info": return Response.json({ version: "0.1.0", pid: process.pid, urls: [], paths: { tmp: profile.temporary }, capabilities: { persistentPty: false } });
    case "/api/fs/list": return query.has("path") ? refuse(404, "NotFound", "Capability unavailable") : atLocation([]);
    case "/api/location": return Response.json({ ...location, project: { id: project.id, directory, canonical: directory } });
    case "/api/event": return openStream(req.signal);
    case "/api/session": return Response.json({ data: query.get("parentID") && query.get("parentID") !== "null" ? [] : Object.values(sessions).map((x) => x.info), cursor: {} });
    case "/api/session/active": return Response.json({ data: Object.fromEntries(Object.entries(sessions).filter(([, x]) => x.running).map(([id]) => [id, { type: "running" }])) });
    case "/api/form": case "/api/permission/request": case "/api/permission/saved": return Response.json({ data: [] });
    case "/api/project": return Response.json([project]);
    case "/api/vcs": return atLocation({ branch: {} });
    case "/api/vcs/base": case "/api/experimental/usage/limits": return atLocation(null);
    case "/api/config": return Response.json([]);
    case "/api/mcp/resource": return atLocation({ resources: [], templates: [] });
    case "/api/experimental/migration/v1": return Response.json({ status: "completed" });
    case "/api/agent": return atLocation([agent]);
    case "/api/model": return atLocation(catalog);
    case "/api/provider": return atLocation(providers);
    default: return ["/api/command", "/api/skill", "/api/integration", "/api/mcp", "/api/reference", "/api/shell", "/api/plugin", "/api/vcs/status", "/api/vcs/branch", "/api/vcs/diff"].includes(path) ? atLocation([]) : refuse(404, "NotFound", "Capability unavailable");
  }
}

// ---- Script helpers ----
const sleep = (ms: number) => new Promise<void>((d) => setTimeout(d, ms));
const tmuxRun = (...args: string[]): string => Bun.spawnSync([tmux, "-S", tmuxSocket, ...args], { cwd: tmuxCwd }).stdout.toString();
const capture = (label: string): string => { const p = tmuxRun("capture-pane", "-p", "-t", tmuxTarget); writeFileSync(join(out, label + ".txt"), p); trace({ kind: "capture", label }); return p; };
const keys = (...k: string[]) => { tmuxRun("send-keys", "-t", tmuxTarget, ...k); trace({ kind: "keys-sent", keys: k }); };
const typeText = (text: string) => { tmuxRun("send-keys", "-t", tmuxTarget, "-l", text); trace({ kind: "typed", text }); };
async function waitFor(p: () => boolean, timeout: number): Promise<boolean> { const d = Date.now() + timeout; while (Date.now() < d) { if (p()) return true; await sleep(20); } return p(); }
const storeSummary = (sid: string): string => {
  const ctx = (globalThis as any).__probeCtx; if (!ctx) return "no plugin ctx";
  return JSON.stringify((ctx.data.session.message.list(sid) as Msg[]).map((m) => m.type === "assistant" ? { id: m.id, parts: m.content.map((p: Msg) => p.type === "text" ? p.text : p.type + ":" + p.id + ":" + p.state?.status), done: !!m.time.completed } : { id: m.id, type: m.type, text: m.text }));
};

async function scriptP1(): Promise<void> {
  const A2 = "msg_a_0002";
  sendEvent(A, "session.execution.started", {});
  await sleep(1500); capture("00-opened"); trace({ kind: "store", label: "opened", store: storeSummary(A) });
  // Force a newest-page re-read: end the stream; the client reconnects (~1 s), invalidates every key and re-reads.
  intercept = (req) => {
    if (req.method !== "GET" || req.path !== "/api/session/" + A + "/message") return undefined;
    intercept = undefined;
    // The feed writes two live events on the stream, applies them to its own projection, and answers the page in
    // the same tick: the page already holds both effects; the events sit in the client's 10 ms batch.
    sendEvent(A, "session.text.delta", { assistantMessageID: A2, ordinal: 0, delta: "DELTA-BB " });
    sendEvent(A, "session.tool.input.started", { assistantMessageID: A2, id: "tool_p1", name: "bash" });
    const m = sessions[A]!.messages[1]!;
    m.content[0].text += "DELTA-BB ";
    m.content.push({ type: "tool", id: "tool_p1", name: "bash", time: { created: Date.now() }, state: { status: "streaming", input: "" } });
    trace({ kind: "mark", name: "page-answered-with-events-queued" });
    return messagePage(A, req.query);
  };
  dropStreams();
  await waitFor(() => intercept === undefined, 10_000);
  await sleep(800); capture("01-after-reread"); trace({ kind: "store", label: "after-reread", store: storeSummary(A) });
  sendEvent(A, "session.text.delta", { assistantMessageID: A2, ordinal: 0, delta: "DELTA-CC " });
  sendEvent(A, "session.tool.called", { assistantMessageID: A2, id: "tool_p1", input: { command: "echo probe", description: "Probe tool" }, executed: false });
  sendEvent(A, "session.tool.success", { assistantMessageID: A2, id: "tool_p1", content: [{ type: "text", text: "probe-output" }], metadata: { status: "exited", truncated: false, exit: 0 }, executed: false });
  await sleep(800); capture("02-after-followup"); trace({ kind: "store", label: "after-followup", store: storeSummary(A) });
}

async function scriptP3(variant: "p3a" | "p3b" | "p3c"): Promise<void> {
  await sleep(1500); capture("00-opened");
  let heldBody: any; let release: ((r: Response) => void) | undefined; let promptPosts = 0;
  intercept = (req) => {
    if (req.method !== "POST" || !req.path.endsWith("/prompt")) return undefined;
    promptPosts++;
    if (promptPosts > 1) { trace({ kind: "mark", name: "second-prompt-post-arrived", n: promptPosts }); return undefined; }
    heldBody = req.body;
    req.signal.addEventListener("abort", () => trace({ kind: "mark", name: "held-prompt-request-aborted-by-client" }), { once: true });
    trace({ kind: "mark", name: "first-prompt-held", id: req.body.id });
    return new Promise<Response>((r) => (release = r));
  };
  const t0 = Date.now(); const at = (ms: number) => sleep(Math.max(0, t0 + ms - Date.now()));
  typeText("prompt one p0000001z"); keys("Enter");
  await at(1000); capture("01-t1s");
  await at(2000); typeText("prompt two p0000002z"); keys("Enter");
  await at(3000); capture("02-t3s");
  if (variant === "p3c") {
    release!(Response.json({ _tag: "BadRequest", message: "Session mutations are disabled in attach-only mode" }, { status: 400 }));
    trace({ kind: "mark", name: "first-prompt-answered-400" });
    await at(3500); capture("03-t3.5s"); await at(6000); capture("04-t6s");
    return;
  }
  await at(10_000); capture("03-t10s");
  if (variant === "p3b") {
    await at(15_000); admit(A, heldBody.id, heldBody.text); trace({ kind: "mark", name: "echo-sent-while-post-held" });
    await at(16_000); capture("04-t16s-after-echo");
    await at(30_000); capture("05-t30s");
    await at(45_000); capture("06-t45s-never-answered");
    trace({ kind: "mark", name: "p3b-end", promptPosts, firstStillHeld: release !== undefined });
    return;
  }
  await at(20_000); capture("04-t20s"); await at(29_000); capture("05-t29s");
  await at(30_000); release!(promptAnswer(A, heldBody)); trace({ kind: "mark", name: "first-prompt-answered-200" }); admit(A, heldBody.id, heldBody.text);
  await at(31_000); capture("06-t31s"); await at(33_000); capture("07-t33s");
}

async function scriptP4(): Promise<void> {
  const A2 = "msg_a_0003", A3 = "msg_a_0005";
  sessions[A]!.running = true;
  sendEvent(A, "session.execution.started", {});
  sendEvent(A, "session.step.started", { assistantMessageID: A2, agent: "fixture", model, started: Date.now() });
  sendEvent(A, "session.text.started", { assistantMessageID: A2, ordinal: 0 });
  sendEvent(A, "session.text.delta", { assistantMessageID: A2, ordinal: 0, delta: "turn one streaming t0000001z " });
  await sleep(1500); capture("00-turn1-running");
  const interrupts: Req[] = []; let release: ((r: Response) => void) | undefined;
  intercept = (req) => {
    if (req.method !== "POST" || !req.path.endsWith("/interrupt")) return undefined;
    interrupts.push(req);
    trace({ kind: "interrupt-request", n: interrupts.length, method: req.method, path: req.path, query: req.query.toString(), body: req.bodyText, headers: req.headers });
    if (interrupts.length === 1) return new Promise<Response>((r) => (release = r));
    return Response.json({ interrupted: true });
  };
  keys("Escape"); await sleep(200); keys("Escape");
  await waitFor(() => interrupts.length === 1, 5000);
  trace({ kind: "mark", name: "interrupt-1-received-during-turn-1" });
  // Hold it. Turn 1 ends on its own; a new prompt from elsewhere starts turn 2.
  sendEvent(A, "session.text.ended", { assistantMessageID: A2, ordinal: 0, text: "turn one streaming t0000001z done" });
  sendEvent(A, "session.step.ended", { assistantMessageID: A2, finish: "stop", cost: 0, tokens: { input: 1, output: 1, reasoning: 0, cache: { read: 0, write: 0 } } });
  sendEvent(A, "session.execution.succeeded", {});
  await sleep(500);
  admit(A, "msg_a_0004", "turn two from elsewhere u0000002z");
  sendEvent(A, "session.execution.started", {});
  sendEvent(A, "session.step.started", { assistantMessageID: A3, agent: "fixture", model, started: Date.now() });
  sendEvent(A, "session.text.started", { assistantMessageID: A3, ordinal: 0 });
  sendEvent(A, "session.text.delta", { assistantMessageID: A3, ordinal: 0, delta: "turn two streaming t0000002z " });
  await sleep(1200); capture("01-turn2-running-interrupt1-still-held");
  release!(Response.json({ interrupted: true })); trace({ kind: "mark", name: "interrupt-1-released-during-turn-2" });
  await sleep(6000); // the TUI resets its double-press arm after 5 s (component/prompt/index.tsx:520-522)
  keys("Escape"); await sleep(200); keys("Escape");
  await waitFor(() => interrupts.length === 2, 5000);
  trace({ kind: "mark", name: "interrupt-2-received-during-turn-2" });
  const strip = (r: Req) => ({ method: r.method, path: r.path, query: r.query.toString(), body: r.bodyText, headers: r.headers });
  writeFileSync(join(out, "interrupts.json"), JSON.stringify(interrupts.map(strip), null, 2));
  trace({ kind: "mark", name: "interrupts-identical", identical: interrupts.length === 2 && JSON.stringify(strip(interrupts[0]!)) === JSON.stringify(strip(interrupts[1]!)) });
  await sleep(500); capture("02-end");
}

async function scriptP7(): Promise<void> {
  await sleep(1500); capture("00-open-A");
  const ctx = (globalThis as any).__probeCtx;
  trace({ kind: "mark", name: "navigate-B-via-plugin" });
  ctx.ui.router.navigate({ type: "session", sessionID: B });
  await sleep(3000); capture("01-open-B");
  trace({ kind: "tabs", tabs: ctx.ui.tabs.list().map((t: Msg) => ({ id: t.sessionID, active: t.active })) });
  await sleep(1000);
  for (let i = 0; i < 8; i++) {
    const key = i % 2 === 0 ? "M-Up" : "M-Down";
    const before = requests.length;
    trace({ kind: "mark", name: "switch-key", i, key, target: i % 2 === 0 ? A : B, keyAt: epochNow() });
    tmuxRun("send-keys", "-t", tmuxTarget, key);
    trace({ kind: "mark", name: "switch-key-sent", i, sentAt: epochNow() });
    await sleep(1500);
    const during = requests.slice(before).filter((r) => r.path !== "/api/rpc/probe.focus/report").map((r) => r.method + " " + r.path + (r.query.toString() ? "?" + r.query : ""));
    trace({ kind: "switch-window", i, requests: during, route: JSON.stringify(ctx.ui.router.current()) });
    capture("02-switch-" + i);
  }
}

// ---- Launch (mirrors render-attachment.ts / the link-hidden harness) ----
(globalThis as Record<string, unknown>).__expProbePlugin = probePlugin;
const pluginShimFolder = join(out, "plugin-shim");
const launchConfig = {
  get: async () => ({ plugins: ["exp-probe"], experimental: { "client-mcp": false }, attention: { sound: false, notifications: false }, prompt: { editor: false }, ...(scenario === "p7" ? { tabs: { mode: "on" } } : {}) }),
  update: async (): Promise<never> => { throw new Error("TUI configuration is managed by the app"); },
};
const transport = installLaunchTransport(route as never, (event) => trace({ kind: "transport", ...event }));
trace({ kind: "launch", scenario, pid: process.pid });
const { Effect } = await import("/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/node_modules/effect/dist/index.js");
const { layer: nodeFileSystem } = await import("/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/cli/node_modules/@effect/platform-node/dist/NodeFileSystem.js");
const { run } = await import("#opencode-tui");
const { Global } = await import("#opencode-global");
async function runScript(): Promise<void> {
  await waitFor(() => !!firstPage[first] && listeners.size > 0, 60_000);
  trace({ kind: "mark", name: "script-start" });
  try {
    if (scenario === "p1") await scriptP1();
    else if (scenario === "p3a" || scenario === "p3b" || scenario === "p3c") await scriptP3(scenario);
    else if (scenario === "p4") await scriptP4();
    else if (scenario === "p7") await scriptP7();
  } catch (error) { trace({ kind: "script-error", message: error instanceof Error ? error.message + "\n" + error.stack : String(error) }); }
  trace({ kind: "mark", name: "script-done", requests: requests.length });
  await flushTrace();
  writeFileSync(join(out, "DONE"), "");
}
void runScript();
try {
  await Effect.runPromise(
    run({
      app: { name: "AgentSwitchboard TUI", version: "0.1.0", channel: "composition" },
      server: { endpoint: { url: syntheticOrigin }, local: false },
      args: { sessionID: first },
      config: launchConfig as never,
      packages: { prepare: async (spec: string) => {
        trace({ kind: "plugin-prepare", spec });
        if (spec !== "exp-probe") throw new Error("External plugins are disabled");
        mkdirSync(pluginShimFolder, { recursive: true });
        writeFileSync(join(pluginShimFolder, "tui.js"), "export default globalThis.__expProbePlugin;\n");
        return { directory: pluginShimFolder };
      } },
      log: (level: string, message: string) => { if (level !== "debug") trace({ kind: "tui-log", level, message }); },
    } as never).pipe(Effect.provide(Global.layerWith({ home: profile.home, tmp: profile.temporary })), Effect.provide(nodeFileSystem)),
  );
  trace({ kind: "tui-exit" });
} catch (error) { trace({ kind: "tui-error", message: error instanceof Error ? error.message + "\n" + error.stack : String(error) }); }
finally { await flushTrace(); transport.close(); profile.close(); }
