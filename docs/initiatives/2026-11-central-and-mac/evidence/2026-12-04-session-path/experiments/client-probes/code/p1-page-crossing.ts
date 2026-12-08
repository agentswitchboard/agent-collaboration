// P1: a newest-page read crossing live events. Level: unchanged client data layer (createData) with a fake
// fetch; events handed straight to the data layer's listener (orders a, b, c) or through the real
// connection (SSE parse + 10 ms batch, order q). Oracle: summary of the projection after all facts.
import { writeFileSync } from "node:fs";
import { assistant, deferred, ev, flush, list, makeClient, openSession, sleep, SESSION, summarise, text, tool, user, type Msg } from "./lib";

interface Case { name: string; p0: Msg[]; e: Msg[]; p1: Msg[]; f: Msg[]; p2: Msg[] }
const U1 = user("msg_0001", "question u0001");
const A = "msg_0002", A2 = "msg_0003";
const cases: Case[] = [
  { name: "text.delta", p0: [U1, assistant(A, [text("aa")])], e: [ev("session.text.delta", { assistantMessageID: A, ordinal: 0, delta: "bb" })],
    p1: [U1, assistant(A, [text("aabb")])], f: [ev("session.text.delta", { assistantMessageID: A, ordinal: 0, delta: "cc" })], p2: [U1, assistant(A, [text("aabbcc")])] },
  { name: "text.started", p0: [U1, assistant(A, [text("aa")])], e: [ev("session.text.started", { assistantMessageID: A, ordinal: 1 })],
    p1: [U1, assistant(A, [text("aa"), text("")])], f: [ev("session.text.delta", { assistantMessageID: A, ordinal: 1, delta: "cc" })], p2: [U1, assistant(A, [text("aa"), text("cc")])] },
  { name: "text.ended", p0: [U1, assistant(A, [text("aa")])], e: [ev("session.text.ended", { assistantMessageID: A, ordinal: 0, text: "aabb" })],
    p1: [U1, assistant(A, [text("aabb")])], f: [ev("session.tool.input.started", { assistantMessageID: A, id: "tool_1", name: "shell" })], p2: [U1, assistant(A, [text("aabb"), tool("tool_1", "streaming")])] },
  { name: "tool.input.started", p0: [U1, assistant(A, [text("aa")])], e: [ev("session.tool.input.started", { assistantMessageID: A, id: "tool_1", name: "shell" })],
    p1: [U1, assistant(A, [text("aa"), tool("tool_1", "streaming")])], f: [ev("session.tool.called", { assistantMessageID: A, id: "tool_1", input: { command: "echo x" }, executed: false })], p2: [U1, assistant(A, [text("aa"), tool("tool_1", "running")])] },
  { name: "new assistant (step.started)", p0: [U1, assistant(A, [text("aa")], true)], e: [ev("session.step.started", { assistantMessageID: A2, agent: "fixture", model: { id: "fixture", providerID: "fixture" }, started: 5 })],
    p1: [U1, assistant(A, [text("aa")], true), assistant(A2, [], false, 5)], f: [ev("session.text.started", { assistantMessageID: A2, ordinal: 0 }), ev("session.text.delta", { assistantMessageID: A2, ordinal: 0, delta: "cc" })], p2: [U1, assistant(A, [text("aa")], true), assistant(A2, [text("cc")], false, 5)] },
];

type Order = "a" | "b" | "c" | "q" | "q3";
async function run(k: Case, order: Order) {
  let server = k.p0;
  let hold: ReturnType<typeof deferred<Msg[]>> | undefined;
  const c = makeClient({
    page: () => server, realConnection: order.startsWith("q"),
    handler: async ({ method, path }) => {
      if (method === "GET" && path.endsWith("/message") && hold) {
        const page = await hold.promise; hold = undefined;
        return Response.json({ data: page.toReversed().map((m) => structuredClone(m)), cursor: {} });
      }
    },
  });
  if (order.startsWith("q")) for (let i = 0; i < 100 && c.sse!.listeners === 0; i++) await sleep(5);
  await openSession(c);
  await sleep(30);
  const t0 = performance.now(); const timing: Record<string, number | undefined> = {}; const applied: number[] = [];
  c.data.on?.("x", () => {});
  const wantIds = new Set(k.e.map((e) => e.id));
  (c as any).probeListen = (e: any) => { if (wantIds.has(e.id)) applied.push(performance.now() - t0); };
  const opened = summarise(list(c));
  // Re-read the newest page (what the TUI does on reconnect or a turn end with an open tool).
  hold = deferred<Msg[]>();
  c.data.session.message.invalidate(SESSION);
  const read = c.data.session.message.sync(SESSION);
  await flush();
  const deliver = async (events: Msg[]) => { if (order.startsWith("q")) { events.forEach((e) => c.sse!.push(e)); await sleep(40); } else { events.forEach(c.emit); await flush(); } };
  if (order === "a") { await deliver(k.e); hold.resolve(k.p1); await read; await flush(); }
  if (order === "b") { await deliver(k.e); hold.resolve(k.p0); await read; await flush(); }
  if (order === "c") { hold.resolve(k.p1); await read; await flush(); await deliver(k.e); }
  if (order === "q") {
    // The feed writes the event on the stream, then (same tick) answers the page, which already holds its
    // effect; nothing else is emitted. The event sits in the client's 10 ms batch while the page lands.
    k.e.forEach((e) => c.sse!.push(e));
    hold.resolve(k.p1);
    await read; timing.pageApplied = performance.now() - t0;
    await sleep(40);
  }
  if (order === "q3") {
    // Event written 3 ms before the page answer (already parsed, still inside the 10 ms batch window).
    k.e.forEach((e) => c.sse!.push(e)); timing.eventWritten = performance.now() - t0;
    await sleep(3);
    hold.resolve(k.p1); await read; timing.pageApplied = performance.now() - t0;
    await sleep(40);
  }
  const afterCross = summarise(list(c));
  timing.eventApplied = applied[0];
  await deliver(k.f);
  const final = summarise(list(c));
  c.dispose();
  const oracleCross = summarise(k.p1), oracleFinal = summarise(k.p2);
  return { case: k.name, order, timing: Object.fromEntries(Object.entries(timing).map(([a, b]) => [a, b === undefined ? undefined : Math.round(b * 10) / 10])), opened, afterCross, oracleCross, crossOk: afterCross === oracleCross, final, oracleFinal, finalOk: final === oracleFinal, errors: c.errors.map(String) };
}

const results: any[] = [];
for (const k of cases) for (const order of ["a", "b", "c", "q", "q3"] as Order[]) {
  const r = await run(structuredClone(k), order);
  results.push(r);
  console.log(`${r.case.padEnd(30)} ${r.order.padEnd(2)} ${r.timing.pageApplied !== undefined ? JSON.stringify(r.timing) : ""}  cross ${r.crossOk ? "OK " : "BAD"} final ${r.finalOk ? "OK " : "BAD"}  | got: ${r.final}${r.finalOk ? "" : "  | want: " + r.oracleFinal}`);
}
writeFileSync(process.argv[2]!, JSON.stringify(results, null, 2));
