// P5: two clocks. The client mints the person's prompt id from its own clock (data.ts:1784); the far side
// mints every other id from its clock, here 10 min behind, equal, or 10 min ahead. Then a revert.committed
// to a boundary id; the client cuts by comparing ids as text (data.ts:1265-1281). Level: unchanged data layer.
import { writeFileSync } from "node:fs";
import { assistant, ev, flush, list, makeClient, mintId, openSession, SESSION, text, user, type Msg } from "./lib";

const realNow = Date.now.bind(Date);
let shift = 0;
Date.now = () => realNow() + shift;
const results: any[] = [];
for (const offsetMin of [-10, 0, 10]) for (const target of ["P", "U2", "U1"] as const) {
  shift = 0;
  const T = Date.now(); const off = offsetMin * 60_000;
  const remote = (dt: number) => "msg_" + mintId(false, T + dt + off);
  const U1 = user(remote(-120_000), "first u0001", T - 120_000); const A1 = assistant(remote(-119_000), [text("reply a0001")], true, T - 119_000);
  let server: Msg[] = [U1, A1];
  let inbox: Msg[] = [];
  const c = makeClient({ page: () => server, inbox: () => inbox, handler: ({ method, path, body }) => {
    if (method === "POST" && path.endsWith("/prompt")) return Response.json({ data: { id: body.id, sessionID: SESSION, type: "user", time: { created: Date.now() }, delivery: body.delivery ?? "steer", payload: { text: body.text } } });
  } });
  await openSession(c);
  // The person's own prompt: the client mints its id (client clock).
  await c.data.session.prompt({ sessionID: SESSION, text: "mine p0001" });
  const P = c.data.session.pending.list(SESSION)[0]?.id ?? c.data.session.message.list(SESSION).find((m: Msg) => m.text === "mine p0001")?.id;
  const A2 = assistant(remote(1000), [text("reply a0002")], true, T + 1000);
  const U2 = user(remote(2000), "other device u0002", T + 2000);
  const A3 = assistant(remote(3000), [text("reply a0003")], true, T + 3000);
  server = [U1, A1, user(P, "mine p0001", T), A2, U2, A3];
  // A queued prompt from this person after A3 (client clock 4 s later), not yet delivered.
  shift = 4000;
  await c.data.session.prompt({ sessionID: SESSION, text: "queued q0001", delivery: "queue" });
  const Q = c.data.session.pending.list(SESSION).find((i: Msg) => i.payload?.text === "queued q0001")?.id;
  inbox = [{ id: Q, sessionID: SESSION, type: "user", time: { created: T + 4000 }, delivery: "queue", payload: { text: "queued q0001" } }];
  c.data.session.message.invalidate(SESSION); c.data.session.pending.invalidate(SESSION);
  await Promise.all([c.data.session.message.sync(SESSION), c.data.session.pending.sync(SESSION)]); await flush();
  const names: Record<string, string> = { [U1.id]: "U1", [A1.id]: "A1", [P]: "P", [A2.id]: "A2", [U2.id]: "U2", [A3.id]: "A3", [Q]: "Q" };
  const before = list(c).map((m) => names[m.id] ?? m.id);
  const pendingBefore = c.data.session.pending.list(SESSION).map((i: Msg) => names[i.id] ?? i.id);
  const to = target === "P" ? P : target === "U2" ? U2.id : U1.id;
  c.emit(ev("session.revert.committed", { to })); await flush();
  const kept = list(c).map((m) => names[m.id] ?? m.id);
  const pendingKept = c.data.session.pending.list(SESSION).map((i: Msg) => names[i.id] ?? i.id);
  const order = ["U1", "A1", "P", "A2", "U2", "A3"];
  const oracleKept = order.slice(0, order.indexOf(target));
  const ok = JSON.stringify(kept) === JSON.stringify(oracleKept) && pendingKept.length === 0;
  const idsSorted = Object.entries(names).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([, n]) => n);
  results.push({ offsetMin, target, before, pendingBefore, kept, oracleKept, pendingKept, oraclePending: [], ok, idTextOrder: idsSorted });
  console.log(`${ok ? "OK " : "BAD"} remote ${String(offsetMin).padStart(3)} min, revert to ${target.padEnd(2)}: kept [${kept}] pending [${pendingKept}]  oracle [${oracleKept}] pending []   id text order ${idsSorted.join("<")}`);
  c.dispose();
}
const wrapPeriodMs = 2 ** 48 / 4096;
const pos = (realNow() * 4096) % 2 ** 48 / 4096;
console.log(`id time field is 48 bits of ms*4096: wraps every ${(wrapPeriodMs / 86400000).toFixed(1)} days; now is ${((wrapPeriodMs - pos) / 86400000).toFixed(1)} days before the next wrap`);
writeFileSync(process.argv[2]!, JSON.stringify(results, null, 2));
