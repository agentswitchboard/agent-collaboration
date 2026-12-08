// P2: repeats and misorder with no page read. Level: unchanged client data layer, events to its listener.
import { writeFileSync } from "node:fs";
import { assistant, ev, flush, list, makeClient, openSession, summarise, text, tool, user, type Msg } from "./lib";
const U1 = user("msg_0001", "question u0001"); const A = "msg_0002";
const d = (ordinal: number, delta: string) => ev("session.text.delta", { assistantMessageID: A, ordinal, delta });
const st = (ordinal: number) => ev("session.text.started", { assistantMessageID: A, ordinal });
const en = (ordinal: number, t: string) => ev("session.text.ended", { assistantMessageID: A, ordinal, text: t });
const tIn = ev("session.tool.input.started", { assistantMessageID: A, id: "tool_1", name: "shell" });
const tCall = ev("session.tool.called", { assistantMessageID: A, id: "tool_1", input: { command: "echo x" }, executed: false });
const tOk = ev("session.tool.success", { assistantMessageID: A, id: "tool_1", content: [{ type: "text", text: "out" }], metadata: {}, executed: false });
const tDelta = ev("session.tool.input.delta", { assistantMessageID: A, id: "tool_1", delta: "zz" });
const tProg = ev("session.tool.progress", { assistantMessageID: A, id: "tool_1", metadata: { late: true } });
const cases: Array<{ name: string; start: Msg[]; events: Msg[]; oracle: Msg[] }> = [
  (() => { const e = d(0, "bb"); return { name: "repeated delta (same event id twice)", start: [text("aa")], events: [e, e, d(0, "cc")], oracle: [text("aabbcc")] }; })(),
  (() => { const e = st(1); return { name: "repeated start", start: [text("aa")], events: [e, e, d(1, "cc")], oracle: [text("aa"), text("cc")] }; })(),
  (() => { const e = en(0, "aabb"); return { name: "repeated end", start: [text("aa")], events: [e, e], oracle: [text("aabb")] }; })(),
  { name: "end of part 0 after part 1 started", start: [text("aa")], events: [st(1), d(1, "cc"), en(0, "aabb")], oracle: [text("aabb"), text("cc")] },
  { name: "end of part 0 after part 1 started, then part 1 delta", start: [text("aa")], events: [st(1), en(0, "aabb"), d(1, "cc")], oracle: [text("aabb"), text("cc")] },
  { name: "delta for part 0 after part 1 started", start: [text("aa")], events: [st(1), d(0, "bb"), d(1, "cc")], oracle: [text("aabb"), text("cc")] },
  { name: "tool.called after tool.success", start: [text("aa")], events: [tIn, tCall, tOk, tCall], oracle: [text("aa"), tool("tool_1", "completed")] },
  { name: "tool.input.started after tool.success", start: [text("aa")], events: [tIn, tCall, tOk, tIn], oracle: [text("aa"), tool("tool_1", "completed")] },
  { name: "tool.input.delta + progress after success", start: [text("aa")], events: [tIn, tCall, tOk, tDelta, tProg], oracle: [text("aa"), tool("tool_1", "completed")] },
  { name: "tool.success before tool.called", start: [text("aa")], events: [tIn, tOk, tCall], oracle: [text("aa"), tool("tool_1", "completed")] },
];
const results: any[] = [];
for (const k of cases) {
  const c = makeClient({ page: () => [U1, assistant(A, structuredClone(k.start))] });
  await openSession(c);
  for (const e of k.events) { c.emit(e); await flush(); }
  const got = summarise(list(c)), want = summarise([U1, assistant(A, k.oracle)]);
  const toolState = list(c)[1].content.filter((p: Msg) => p.type === "tool").map((p: Msg) => p.state);
  results.push({ case: k.name, events: k.events.map((e) => e.type + (e.data.ordinal !== undefined ? "#" + e.data.ordinal : "")), got, want, ok: got === want, toolState });
  console.log(`${got === want ? "OK " : "BAD"} ${k.name.padEnd(52)} got ${got}${got === want ? "" : "   want " + want}`);
  c.dispose();
}
writeFileSync(process.argv[2]!, JSON.stringify(results, null, 2));
