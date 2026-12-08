// Probe library: the UNCHANGED vendored OpenCode client data layer (createData) and, where asked,
// its real event connection (createClientConnection: SSE parse + 10 ms batch), against a fake fetch.
// Run with: bun --conditions=browser <script>. Synthetic content only.
import { createRoot, createSignal } from "solid-js";
import { createData } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/data.ts";
import { createClientConnection } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/connection.ts";
import { OpenCode } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/promise/index.ts";
export { create as mintId } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/schema/src/identifier.ts";
// Without --conditions=browser, solid-js resolves to its server build (dist/server.js), whose store does not run
// the client's reducers; the data layer then misbehaves (e.g. null rows). Refuse to run rather than mislead.
if (import.meta.resolve("solid-js").endsWith("/server.js"))
  throw new Error("Run with: bun --conditions=browser <script> (solid-js resolved to its server build)");

export const SESSION = "ses_probe0001";
export const MODEL = { id: "fixture", providerID: "fixture" };
export type Msg = Record<string, any>;
export const tick = () => new Promise<void>((r) => setTimeout(r, 0));
export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
export async function flush(n = 4) { for (let i = 0; i < n; i++) await tick(); }
export function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>((r) => (resolve = r)); return { promise, resolve }; }

export const user = (id: string, text: string, created = 1): Msg => ({ id, type: "user", text, time: { created } });
export const assistant = (id: string, content: Msg[], completed = false, created = 2): Msg => ({
  id, type: "assistant", agent: "fixture", model: MODEL, content,
  time: completed ? { created, completed: created + 1 } : { created }, ...(completed ? { finish: "stop" } : {}),
});
export const text = (t: string): Msg => ({ type: "text", text: t });
export const tool = (id: string, status: string): Msg =>
  status === "streaming" ? { type: "tool", id, name: "shell", time: { created: 1 }, state: { status, input: "" } }
  : status === "running" ? { type: "tool", id, name: "shell", time: { created: 1, ran: 2 }, state: { status, input: { command: "echo x" }, metadata: {} } }
  : { type: "tool", id, name: "shell", time: { created: 1, ran: 2, completed: 3 }, state: { status: "completed", input: { command: "echo x" }, metadata: {}, content: [{ type: "text", text: "out" }] } };

/** One line per row: what a reader of the transcript would see. */
export function summarise(list: readonly Msg[]): string {
  return list.map((m) => {
    if (m.type === "assistant") {
      const parts = (m.content as Msg[]).map((p) => p.type === "text" ? JSON.stringify(p.text) : p.type === "tool" ? `tool(${p.id}:${p.state.status})` : p.type).join(",");
      return `A ${m.id}${m.time?.completed ? "+done" : ""}[${parts}]`;
    }
    if (m.type === "user") return `U ${m.id}`;
    return `${m.type} ${m.id}`;
  }).join(" | ");
}

let seq = 0;
export const ev = (type: string, data: Msg, id?: string): Msg => ({ id: id ?? `evt_probe_${String(++seq).padStart(6, "0")}`, created: Date.now(), type, data: type.startsWith("session.") ? { sessionID: SESSION, ...data } : data });

export interface Handler { (req: { method: string; path: string; query: URLSearchParams; body: any; signal: AbortSignal }): Promise<Response> | Response | undefined }

export interface Client {
  data: any; api: any; requests: Array<{ t: number; method: string; path: string; query: string; body?: any; status?: number }>;
  emit(event: Msg): void; setStatus(s: "connected" | "reconnecting"): void; errors: unknown[]; dispose(): void;
  sse?: { push(event: Msg): void; listeners: number };
}

/** Default far side for one session; `handler` can override any request first. */
export function makeClient(opts: { page: () => Msg[]; handler?: Handler; realConnection?: boolean; inbox?: () => Msg[] }): Client {
  const t0 = performance.now();
  const requests: Client["requests"] = [];
  const enc = new TextEncoder();
  const sseControllers = new Set<ReadableStreamDefaultController<Uint8Array>>();
  const session = { id: SESSION, projectID: "prj_probe", location: { directory: "/synthetic" }, title: "probe", cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, time: { created: 1, updated: 1 } };
  const base = "/api/session/" + SESSION;
  const api = OpenCode.make({
    baseUrl: "http://opencode.local",
    fetch: (async (input: Request | string | URL, init?: RequestInit) => {
      const request = input instanceof Request ? input : new Request(input, init);
      const url = new URL(request.url);
      const raw = request.method === "GET" ? undefined : await request.text();
      let body: any = raw; try { body = raw ? JSON.parse(raw) : undefined; } catch {}
      const rec: any = { t: Math.round(performance.now() - t0), method: request.method, path: url.pathname, query: url.search, ...(raw !== undefined ? { body: raw } : {}) };
      requests.push(rec);
      const custom = await opts.handler?.({ method: request.method, path: url.pathname, query: url.searchParams, body, signal: request.signal });
      if (custom) { rec.status = custom.status; return custom; }
      if (url.pathname === "/api/event") {
        const stream = new ReadableStream<Uint8Array>({ start(c) { c.enqueue(enc.encode(`data: ${JSON.stringify({ id: "evt_conn", created: Date.now(), type: "server.connected", data: {} })}\n\n`)); sseControllers.add(c); request.signal.addEventListener("abort", () => { sseControllers.delete(c); try { c.close(); } catch {} }); } });
        return new Response(stream, { headers: { "content-type": "text/event-stream" } });
      }
      if (url.pathname === base + "/message") {
        const all = opts.page(); const limit = Number(url.searchParams.get("limit") ?? 20);
        return Response.json({ data: all.slice(-limit).toReversed().map((m) => structuredClone(m)), cursor: {} });
      }
      if (url.pathname === base) return Response.json({ data: session });
      if (url.pathname === base + "/inbox") return Response.json({ data: opts.inbox?.() ?? [] });
      if (url.pathname === base + "/permission" || url.pathname === base + "/form") return Response.json({ data: [] });
      if (url.pathname === "/api/session/active") return Response.json({ data: {} });
      if (url.pathname === "/api/location") return Response.json({ directory: "/synthetic", project: { id: "prj_probe", directory: "/synthetic", canonical: "/synthetic" } });
      rec.status = 404;
      return Response.json({ _tag: "NotFound", message: "not served: " + url.pathname }, { status: 404 });
    }) as typeof fetch,
  });
  const listeners = new Set<(e: { name: string; details: any }) => void>();
  const errors: unknown[] = [];
  const [status, setStatus] = createSignal<"connected" | "reconnecting">("connected");
  const out = createRoot((dispose) => {
    let connection: any = { status };
    if (opts.realConnection) {
      connection = createClientConnection(api as any, { onEvent: (e: any) => { (client as any).probeListen?.(e); for (const l of listeners) l({ name: e.type, details: e }); } });
    }
    const data = createData({ api: () => api, directory: "/synthetic", connection, event: { on: () => () => {}, listen: (h: any) => (listeners.add(h), () => listeners.delete(h)) } as any, onError: (e) => errors.push(e) });
    return { data, dispose };
  });
  const client: Client = {
    data: out.data, api, requests, errors, dispose: out.dispose, setStatus,
    emit: (e) => { for (const l of listeners) l({ name: e.type, details: e }); },
    sse: { push: (e) => { const b = enc.encode(`data: ${JSON.stringify(e)}\n\n`); for (const c of sseControllers) c.enqueue(b); }, get listeners() { return sseControllers.size; } },
  };
  return client;
}

export async function openSession(c: Client) {
  await c.data.session.sync(SESSION);
  await Promise.all([c.data.session.pending.sync(SESSION), c.data.session.message.sync(SESSION), c.data.session.permission.sync(SESSION), c.data.session.form.sync(SESSION)]);
  await flush();
}
export const list = (c: Client): Msg[] => JSON.parse(JSON.stringify(c.data.session.message.list(SESSION)));
