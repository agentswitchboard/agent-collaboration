// Headless state comparison for the link-hidden experiment. Drives the vendored OpenCode client data
// layer (createData: the real page loader, real event reducer, real connection-status invalidation)
// with a fake fetch and a fake event source, on a virtual clock, through SHOWN / HIDDEN / control.
// Run: bun --conditions=browser headless.ts <out.json>
// All content synthetic. Ids and times are fixed by this script (virtual clock, Date.now pinned).
import { createRoot, createSignal } from "solid-js";
import { writeFileSync } from "node:fs";
import { createData } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/data.ts";
import { OpenCode } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/promise/index.ts";
import { capture, diff, flush, type Json } from "./client-state";
import { createHistory } from "./history";
import { A2, buildTimeline, compressBuffered, FarSide, MODEL, SESSION, type JsonObject } from "./farside";

const T0 = 1_800_000_000_000;
let virtualNow = 0;
const realDateNow = Date.now;
Date.now = () => T0 + virtualNow;

type Mode = "control" | "shown" | "hidden-burst" | "hidden-whole";
type PromptVariant = "none" | "P1" | "P2";
interface Case {
  readonly mode: Mode;
  readonly outageMs: number;
  readonly prompt: PromptVariant;
  /** Send `tui.toast.show` on the open stream at the drop and at the return (HIDDEN only). */
  readonly toast?: boolean;
}
const PRE_DROP = 8000;
const SHOWN_RECONNECT_AFTER_RETURN = 500; // the real client retries every ~1 s; mid-point

async function runCase(spec: Case) {
  virtualNow = 0;
  const timeline = buildTimeline({ preDropMs: PRE_DROP, outageMs: spec.mode === "control" ? 0 : spec.outageMs, realOutageMs: spec.outageMs, tailMs: 4000 });
  const far = new FarSide(timeline, T0);
  const history = createHistory({ count: 300, seed: 7, mode: "eager" }, T0);
  const liveUser = { id: "msg_live_user_01", type: "user", text: "Run the live scenario u0000001z", time: { created: T0 - 20_000 } };
  const all = (): any[] => [...Array.from({ length: history.count }, (_, i) => history.at(i)), liveUser, ...far.projector.live];
  const D = timeline.dropAt;
  const R = timeline.returnAt;
  const linkDown = () => spec.mode !== "control" && virtualNow >= D && virtualNow < R;
  const fetches: Array<{ t: number; call: string; held?: boolean }> = [];
  const held: Array<() => void> = [];
  const promptsForwarded: string[] = [];
  const errors: string[] = [];
  const base = "/api/session/" + SESSION;

  const forwardPrompt = (body: any) => {
    promptsForwarded.push(body.id);
    far.acceptPrompt(virtualNow, body.id, body.text);
  };
  const api = OpenCode.make({
    baseUrl: "http://opencode.local",
    fetch: (async (input: Request | string | URL, init?: RequestInit) => {
      const request = input instanceof Request ? input : new Request(input, init);
      const url = new URL(request.url);
      const call = request.method + " " + url.pathname + url.search;
      const body = request.method === "POST" ? await request.json().catch(() => undefined) : undefined;
      if (request.method === "POST" && (url.pathname === base + "/model" || url.pathname === base + "/prompt")) {
        const answer = () => {
          if (url.pathname === base + "/model") return new Response(null, { status: 204 });
          return Response.json({ data: { id: body.id, sessionID: SESSION, type: "user", time: { created: Date.now() }, delivery: "steer", payload: { text: body.text } } });
        };
        if (!linkDown()) {
          fetches.push({ t: virtualNow, call });
          if (url.pathname === base + "/prompt") forwardPrompt(body);
          return answer();
        }
        if (spec.prompt === "P1") {
          fetches.push({ t: virtualNow, call: call + " (answered at once, held)" });
          if (url.pathname === base + "/prompt") held.push(() => forwardPrompt(body));
          return answer();
        }
        fetches.push({ t: virtualNow, call: call + " (unanswered until return)", held: true });
        return new Promise<Response>((resolve) =>
          held.push(() => {
            fetches.push({ t: virtualNow, call: call + " answered" });
            if (url.pathname === base + "/prompt") forwardPrompt(body);
            resolve(answer());
          }),
        );
      }
      fetches.push({ t: virtualNow, call });
      if (linkDown() && spec.mode === "shown") throw new TypeError("link down");
      if (url.pathname === base + "/message") {
        const messages = all();
        const limit = Number(url.searchParams.get("limit") ?? 20);
        const cursor = url.searchParams.get("cursor");
        const first = cursor ? messages.findIndex((m) => m.id === cursor) - 1 : messages.length - 1;
        const data: any[] = [];
        for (let i = first; i >= 0 && data.length < limit; i--) data.push(structuredClone(messages[i]));
        const oldest = first - data.length + 1;
        return Response.json({ data, cursor: { next: oldest > 0 ? data.at(-1)?.id : undefined } });
      }
      if (url.pathname === base)
        return Response.json({ data: { id: SESSION, projectID: "prj_exp", location: { directory: "/synthetic" }, title: "link", cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, time: { created: T0 - 3_600_000, updated: T0 - 3_600_000 } } });
      if (url.pathname === base + "/inbox") return Response.json({ data: structuredClone(far.projector.inbox) });
      if (url.pathname === base + "/permission" || url.pathname === base + "/form") return Response.json({ data: [] });
      if (url.pathname === "/api/session/active") return Response.json({ data: far.projector.running ? { [SESSION]: { type: "running" } } : {} });
      return Response.json({ _tag: "NotFound", message: "not served: " + url.pathname }, { status: 404 });
    }) as typeof fetch,
  });
  const listeners = new Set<(event: { name: string; details: Json }) => void>();
  const [status, setStatus] = createSignal<"connected" | "connecting" | "reconnecting">("connected");
  let seq = 0;
  const send = (e: { type: string; id?: string; data: JsonObject; created: number }) => {
    const event = { id: e.id ?? `evt_shim_${String(++seq).padStart(6, "0")}`, created: e.created, type: e.type, data: e.type.startsWith("session.") ? { sessionID: SESSION, ...e.data } : e.data };
    for (const l of listeners) l({ name: e.type, details: event as unknown as Json });
  };
  const setup = createRoot((dispose) => ({
    data: createData({
      api: () => api,
      directory: "/synthetic",
      connection: { status },
      event: { on: () => () => {}, listen: (h: any) => (listeners.add(h), () => listeners.delete(h)) } as any,
      onError: (error) => errors.push(String(error)),
    }),
    dispose,
  }));
  const data = setup.data;
  const list = () => data.session.message.list(SESSION) as any[];
  const held_ids = () => ({ count: list().length, oldest: list()[0]?.id, newest: list().at(-1)?.id });
  const syncOpen = async () => {
    await data.session.sync(SESSION);
    await Promise.all([data.session.pending.sync(SESSION), data.session.message.sync(SESSION), data.session.permission.sync(SESSION), data.session.form.sync(SESSION)]);
    await flush();
  };
  await syncOpen();
  const opened = held_ids();
  for (let i = 0; i < 3; i++) await data.session.message.loadMore(SESSION);
  await flush();
  const afterScroll = held_ids();

  const buffer: Array<{ type: string; id: string; data: JsonObject; created: number }> = [];
  let beforeDrop: ReturnType<typeof held_ids> | undefined;
  let afterReturn: ReturnType<typeof held_ids> | undefined;
  let shownReconnected = false;
  const promptAt = spec.prompt === "none" ? [] : [D + 2000, D + 7000];
  const promptPromises: Promise<unknown>[] = [];
  const promptTimes: Record<string, number> = {};
  const end = timeline.endAt + 3000;
  for (let t = 0; t <= end; t += 10) {
    virtualNow = t;
    if (spec.toast && (t === D || t === R)) send({ type: "tui.toast.show", id: `evt_toast_${t}`, data: { title: "toastmark link", message: "m", variant: "warning" }, created: T0 + t });
    if (t === D && spec.mode !== "control") {
      beforeDrop = held_ids();
      if (spec.mode === "shown") setStatus("reconnecting");
    }
    if (t === R && spec.mode !== "control") {
      held.splice(0).forEach((release) => release());
      if (spec.mode === "hidden-burst" || spec.mode === "hidden-whole") {
        const owed = spec.mode === "hidden-whole" ? compressBuffered(buffer.splice(0), (id) => far.projector.live.find((m) => m.id === id)!.content.findLast((p: any) => p.type === "text").text) : buffer.splice(0);
        owed.forEach(send);
        await flush();
      }
    }
    if (spec.mode === "control" && t === D) beforeDrop = held_ids();
    for (const [index, at] of promptAt.entries())
      if (t === at) {
        const text = `prompt ${index + 1} p000000${index + 1}z`;
        promptTimes[text] = t;
        promptPromises.push(
          data.session
            .prompt({ sessionID: SESSION, id: `msg_prompt_0${index + 1}`, text, delivery: "steer", prepare: () => api.session.switchModel({ sessionID: SESSION, model: MODEL }) } as any)
            .catch((error: unknown) => errors.push("prompt: " + String(error))),
        );
        await flush();
      }
    if (spec.mode === "shown" && !shownReconnected && t === R + SHOWN_RECONNECT_AFTER_RETURN) {
      shownReconnected = true;
      setStatus("connected");
      // What the stream's first event and rows.ts:124-130 do on (re)connect.
      send({ type: "server.connected", data: {}, created: T0 + t });
      await Promise.all([data.session.pending.sync(SESSION), data.session.message.sync(SESSION)]).catch((e) => errors.push(String(e)));
      await flush();
    }
    const produced = far.due(t);
    for (const event of produced) {
      if (spec.mode === "control" || !(t >= D && t < R)) {
        if (spec.mode === "shown" && t >= R && !shownReconnected) continue; // no stream yet: the page covers it
        send(event);
      } else if (spec.mode !== "shown") buffer.push(event);
    }
    if (produced.length > 0) await flush();
    if (t === R + 1000 || (spec.mode === "control" && t === R + 1000)) afterReturn = held_ids();
  }
  await Promise.all(promptPromises);
  await flush();
  const state = {
    messages: capture(data.session.message.list(SESSION)),
    pending: capture(data.session.pending.list(SESSION)),
    status: data.session.status(SESSION) as Json,
  };
  setup.dispose();
  return { spec, D, R, opened, afterScroll, beforeDrop, afterReturn, final: held_ids_of(state.messages), fetches, errors, promptsForwarded, state, reply1Tokens: timeline.reply1Tokens, reply2Tokens: timeline.reply2Tokens };
}
const held_ids_of = (messages: Json) => {
  const m = messages as any[];
  return { count: m.length, oldest: m[0]?.id, newest: m.at(-1)?.id };
};

// A fresh client that opens the final far-side state: tells projector-vs-reducer differences apart.
async function freshOpen(spec: Case) {
  const r = await runCase({ ...spec, mode: "control" });
  return r;
}
void freshOpen;

const out = process.argv[2]!;
const results: any[] = [];
const outages = [3000, 30000, 120000];
if (process.argv[3] === "toast") {
  for (let round = 1; round <= 2; round++) {
    const control = await runCase({ mode: "control", outageMs: 30000, prompt: "none" });
    const r = await runCase({ mode: "hidden-burst", outageMs: 30000, prompt: "none", toast: true });
    const d = diff(control.state as unknown as Json, r.state as unknown as Json);
    console.log(`toast round ${round}: hidden-burst 30 s with toasts vs control: ${d.length} differences; calls ${JSON.stringify(summarise(r).fetchesFromDropTo10sAfterReturn)}; errors ${r.errors.length}`);
  }
  process.exit(0);
}
const rounds = (process.argv[3] ?? "1,2").split(",").map(Number);
for (const round of rounds) {
  for (const outageMs of outages) {
    const control = await runCase({ mode: "control", outageMs, prompt: "none" });
    for (const mode of ["control", "shown", "hidden-burst", "hidden-whole"] as Mode[]) {
      const r = mode === "control" ? control : await runCase({ mode, outageMs, prompt: "none" });
      const d = diff(control.state as unknown as Json, r.state as unknown as Json);
      const missing = d.filter((x) => /^\.messages\[[^\]]+\]$/.test(x.path) && x.right === "«absent»");
      const other = d.filter((x) => !missing.includes(x));
      results.push({ round, ...summarise(r), diffCount: d.length, missingRows: missing.length, otherDiffs: other.slice(0, 40), otherDiffCount: other.length });
    }
  }
  for (const prompt of ["P1", "P2"] as PromptVariant[]) {
    const control = await runCase({ mode: "control", outageMs: 30000, prompt });
    for (const mode of ["control", "shown", "hidden-burst"] as Mode[]) {
      const r = mode === "control" ? control : await runCase({ mode, outageMs: 30000, prompt });
      const d = diff(control.state as unknown as Json, r.state as unknown as Json);
      const missing = d.filter((x) => /^\.messages\[[^\]]+\]$/.test(x.path) && x.right === "«absent»");
      const other = d.filter((x) => !missing.includes(x));
      results.push({ round, ...summarise(r), diffCount: d.length, missingRows: missing.length, otherDiffs: other.slice(0, 40), otherDiffCount: other.length, finalRows: (r.state.messages as any[]).slice(-6).map((m) => `${m.id}:${m.type}:${m.text ?? ""}`), pending: r.state.pending });
    }
  }
}
function summarise(r: Awaited<ReturnType<typeof runCase>>) {
  return {
    mode: r.spec.mode,
    outageMs: r.spec.outageMs,
    prompt: r.spec.prompt,
    held: { opened: r.opened.count, afterScroll: r.afterScroll.count, beforeDrop: r.beforeDrop?.count, afterReturn1s: r.afterReturn?.count, final: r.final.count, oldestBeforeDrop: r.beforeDrop?.oldest, oldestFinal: r.final.oldest },
    fetchesFromDropTo10sAfterReturn: r.fetches.filter((f) => f.t >= r.D && f.t <= r.R + 10_000).map((f) => `${f.t - r.D}ms ${f.call}`),
    errors: r.errors,
    reply1Tokens: r.reply1Tokens,
    reply2Tokens: r.reply2Tokens,
  };
}
writeFileSync(out, JSON.stringify(results, null, 2));
for (const r of results)
  console.log(`r${r.round} ${r.mode.padEnd(12)} ${String(r.outageMs).padStart(6)} ${r.prompt} held ${JSON.stringify(r.held)} diffs=${r.diffCount} missingRows=${r.missingRows} other=${r.otherDiffCount} calls=${r.fetchesFromDropTo10sAfterReturn.length} errors=${r.errors.length}`);
Date.now = realDateNow;
