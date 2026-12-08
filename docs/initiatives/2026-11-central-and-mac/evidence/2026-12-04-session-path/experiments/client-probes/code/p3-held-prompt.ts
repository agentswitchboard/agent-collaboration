// P3: the reply to a prompt is held. P4 (part): the exact interrupt request. Level: unchanged data layer
// (data.session.prompt = optimistic row + per-session send chain) + generated promise client, fake fetch.
// Real time (not virtual): the 30 s hold is a real 30 s.
import { writeFileSync } from "node:fs";
import { assistant, deferred, ev, list, makeClient, openSession, SESSION, sleep, text, user, type Msg } from "./lib";
const page = [user("msg_0001", "q u0001"), assistant("msg_0002", [text("aa")], true)];
const results: any[] = [];
type Variant = { name: string; holdMs: number | "never"; observeMs: number; echoAtMs?: number; firstReply: "ok" | "error" };
const variants: Variant[] = [
  { name: "V1 hold 30 s then 200", holdMs: 30_000, observeMs: 31_000, firstReply: "ok" },
  { name: "V2 never answered (observed 60 s)", holdMs: "never", observeMs: 60_000, firstReply: "ok" },
  { name: "V3 echo (enqueued+delivered) at 1 s while POST held, then 400 at 5 s", holdMs: 5_000, observeMs: 6_000, echoAtMs: 1_000, firstReply: "error" },
  { name: "V4 first reply 400 at 2 s, no echo", holdMs: 2_000, observeMs: 3_000, firstReply: "error" },
];
for (const v of variants.filter((x) => !process.argv[3] || x.name.startsWith(process.argv[3]))) {
  const held = deferred<void>();
  let firstSeen = false;
  const c = makeClient({ page: () => page, handler: async ({ method, path, body }) => {
    if (method === "POST" && path.endsWith("/prompt")) {
      const ok = () => Response.json({ data: { id: body.id, sessionID: SESSION, type: "user", time: { created: Date.now() }, delivery: "steer", payload: { text: body.text } } });
      if (!firstSeen) { firstSeen = true; await held.promise; return v.firstReply === "ok" ? ok() : Response.json({ _tag: "BadRequest", message: "refused" }, { status: 400 }); }
      return ok();
    }
  } });
  await openSession(c);
  const t0 = performance.now();
  const at = () => Math.round(performance.now() - t0);
  const settled: string[] = [];
  const p1 = c.data.session.prompt({ sessionID: SESSION, text: "prompt one p0001" }).then(() => settled.push(`p1 ok @${at()}`), (e: any) => settled.push(`p1 error ${e?._tag} @${at()}`));
  await sleep(100);
  const p2 = c.data.session.prompt({ sessionID: SESSION, text: "prompt two p0002" }).then(() => settled.push(`p2 ok @${at()}`), (e: any) => settled.push(`p2 error ${e?._tag} @${at()}`));
  const snaps: any[] = [];
  const snap = (label: string) => snaps.push({ label, t: at(), promptPostsOnWire: c.requests.filter((r) => r.path.endsWith("/prompt")).length, rows: list(c).map((m: Msg) => m.text ?? m.id), pending: c.data.session.pending.list(SESSION).map((i: Msg) => i.payload?.text), status: c.data.session.pending.list(SESSION).map((i: Msg) => c.data.session.pending.status(SESSION, i.id)) });
  snap("after both submitted");
  if (v.holdMs !== "never") setTimeout(() => held.resolve(), v.holdMs);
  if (v.echoAtMs !== undefined) setTimeout(() => {
    const id = c.data.session.pending.list(SESSION).find((i: Msg) => i.payload?.text === "prompt one p0001")?.id;
    c.emit(ev("session.inbox.enqueued", { inboxID: id, item: { type: "user", payload: { text: "prompt one p0001" }, delivery: "steer" } }));
    c.emit(ev("session.inbox.delivered", { inboxID: id }));
    setTimeout(() => snap("after echo of prompt one"), 50);
  }, v.echoAtMs);
  for (let t = 1000; t <= v.observeMs; t += t < 5000 ? 1000 : 10_000) { await sleep(t - at()); snap(`t=${t}`); }
  await sleep(Math.max(0, v.observeMs - at())); snap(`t=${v.observeMs}`);
  await sleep(200); snap("end");
  const posts = c.requests.filter((r) => r.path.endsWith("/prompt")).map((r) => ({ t: r.t, body: r.body }));
  results.push({ variant: v.name, posts, settled, snaps });
  console.log(`${v.name}\n  prompt POSTs on wire: ${posts.map((p) => "@" + p.t + "ms").join(", ")}\n  settled: ${settled.join(", ") || "nothing"}`);
  for (const s of snaps) console.log(`  ${s.label.padEnd(28)} posts=${s.promptPostsOnWire} rows=${JSON.stringify(s.rows.slice(2))} pending=${JSON.stringify(s.pending)} status=${JSON.stringify(s.status)}`);
  if (v.holdMs === "never") held.resolve();
  await Promise.race([Promise.all([p1, p2]), sleep(500)]);
  c.dispose();
}
// P4: the interrupt request as the generated client sends it (TUI calls: component/prompt/index.tsx:525-528 with
// resume: true; routes/session/index.tsx:1142 without).
{
  const c = makeClient({ page: () => page, handler: ({ method, path }) => (method === "POST" && path.endsWith("/interrupt") ? Response.json({ interrupted: true }) : undefined) });
  await openSession(c);
  await c.api.session.interrupt({ sessionID: SESSION, resume: true });
  await c.api.session.interrupt({ sessionID: SESSION });
  const reqs = c.requests.filter((r) => r.path.endsWith("/interrupt"));
  results.push({ p4: reqs });
  console.log("P4 interrupt requests:", JSON.stringify(reqs));
  c.dispose();
}
writeFileSync(process.argv[2]!, JSON.stringify(results, null, 2));
