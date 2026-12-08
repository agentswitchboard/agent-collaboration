// P6: error names. Answer requests with the shim's names (NotFound / BadRequest, open-code-shim.ts:149-158,
// 246, 285-292) and with the names the client recognises for the same condition. Level: unchanged data layer
// + generated promise client; TUI's own errorMessage() (tui/src/util/error.ts:121) for the toast text.
import { writeFileSync } from "node:fs";
import { errorMessage } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/util/error.ts";
import { assistant, ev, flush, list, makeClient, openSession, SESSION, text, user, type Msg } from "./lib";
const page = [user("msg_0001", "q u0001"), assistant("msg_0002", [text("aa")], true)];
const results: any[] = [];
const describe = (e: unknown) => e === undefined ? "resolved" : `threw name=${(e as any)?.name} _tag=${(e as any)?._tag} toast="${errorMessage(e)}"`;
async function scenario(label: string, variant: string, reply: { status: number; body: Msg }, act: (c: any) => Promise<Record<string, unknown>>, matcher: (path: string, method: string) => boolean) {
  let armed = false;
  const c = makeClient({ page: () => page, handler: ({ method, path }) => {
    if (path.endsWith("/permission") && method === "GET") return Response.json({ data: [{ id: "per_1", sessionID: SESSION, action: "bash", patterns: ["x"], metadata: {}, always: [], time: { created: 1 } }] });
    if (path.endsWith("/form") && method === "GET") return Response.json({ data: [{ id: "frm_1", sessionID: SESSION, title: "t", questions: [], time: { created: 1 } }] });
    if (armed && matcher(path, method)) return Response.json(reply.body, { status: reply.status });
  } });
  await openSession(c);
  armed = true;
  const out = await act(c);
  await flush(); await new Promise((r) => setTimeout(r, 20));
  const row = { probe: label, variant, reply: `${reply.status} ${reply.body._tag}`, ...out, missing: c.data.session.missing(SESSION) ?? false, sessionInfoHeld: !!c.data.session.get(SESSION), rows: list(c).length, onError: c.errors.map((e: any) => `${e?._tag ?? e?.name}`) };
  results.push(row); console.log(JSON.stringify(row));
  c.dispose();
}
const tryIt = async (f: () => Promise<unknown>) => { try { await f(); return undefined; } catch (e) { return e; } };
const S = SESSION;
// E1 session read, direct (what opening a session does) and via a refresh (session.viewed event, data.ts:1252).
for (const [variant, reply] of [["shim", { status: 404, body: { _tag: "NotFound", message: "Session is outside this attachment" } }], ["client-name", { status: 404, body: { _tag: "SessionNotFoundError", sessionID: S, message: "Session not found" } }]] as const) {
  await scenario("E1a session GET (open)", variant, reply, async (c) => { c.data.session.invalidate(S); return { result: describe(await tryIt(() => c.data.session.sync(S))) }; }, (p, m) => m === "GET" && p === "/api/session/" + S);
  await scenario("E1b session GET (refresh after session.viewed)", variant, reply, async (c) => { c.emit(ev("session.viewed", {})); return {}; }, (p, m) => m === "GET" && p === "/api/session/" + S);
  await scenario("E2 newest page GET", variant, reply, async (c) => { c.data.session.message.invalidate(S); return { result: describe(await tryIt(() => c.data.session.message.sync(S))) }; }, (p, m) => m === "GET" && p.endsWith("/message"));
}
// E3 single message read after model.selected (data.ts:819-843).
for (const [variant, reply] of [["shim", { status: 404, body: { _tag: "NotFound", message: "Unknown message" } }], ["client-name", { status: 404, body: { _tag: "MessageNotFoundError", sessionID: S, messageID: "x", message: "Message not found" } }]] as const)
  await scenario("E3 message GET (after model.selected)", variant, reply, async (c) => { c.emit(ev("session.model.selected", { model: { id: "fixture", providerID: "fixture" } })); return {}; }, (p, m) => m === "GET" && p.includes("/message/"));
// E4 permission reply. Shim today answers every non-GET 400 BadRequest.
for (const [variant, reply] of [["shim", { status: 400, body: { _tag: "BadRequest", message: "Session mutations are disabled in attach-only mode" } }], ["shim-404", { status: 404, body: { _tag: "NotFound", message: "Capability unavailable in this fixture" } }], ["client-name", { status: 404, body: { _tag: "PermissionNotFoundError", requestID: "per_1", message: "Permission not found" } }]] as const)
  await scenario("E4 permission reply", variant, reply, async (c) => { const r = describe(await tryIt(() => c.data.session.permission.reply({ sessionID: S, requestID: "per_1", decision: "once" }))); return { result: r, permissionsLeft: (c.data.session.permission.list(S) ?? []).length }; }, (p, m) => m === "POST" && p.includes("/permission/"));
// E5 form reply.
for (const [variant, reply] of [["shim", { status: 400, body: { _tag: "BadRequest", message: "Session mutations are disabled in attach-only mode" } }], ["client-name NotFound", { status: 404, body: { _tag: "FormNotFoundError", id: "frm_1", message: "Form not found" } }], ["client-name Settled", { status: 409, body: { _tag: "FormAlreadySettledError", id: "frm_1", message: "Form already settled" } }]] as const)
  await scenario("E5 form reply", variant, reply, async (c) => { const r = describe(await tryIt(() => c.data.session.form.reply({ sessionID: S, formID: "frm_1", answer: {} } as any))); return { result: r, formsLeft: (c.data.session.form.list(S) ?? []).length }; }, (p, m) => m === "POST" && p.includes("/form/"));
// E6 prompt.
for (const [variant, reply] of [["shim", { status: 400, body: { _tag: "BadRequest", message: "Session mutations are disabled in attach-only mode" } }], ["client-name busy", { status: 409, body: { _tag: "SessionBusyError", sessionID: S, message: "Session is busy" } }], ["client-name missing", { status: 404, body: { _tag: "SessionNotFoundError", sessionID: S, message: "Session not found" } }], ["undeclared 503", { status: 503, body: { _tag: "ServiceUnavailableError", message: "unavailable" } }]] as const)
  await scenario("E6 prompt POST", variant, reply, async (c) => { const r = describe(await tryIt(() => c.data.session.prompt({ sessionID: S, text: "p e0006" }))); return { result: r, promptRowKept: list(c).some((m: Msg) => m.text === "p e0006"), pending: c.data.session.pending.list(S).length }; }, (p, m) => m === "POST" && p.endsWith("/prompt"));
// E7 (older page, InvalidCursorError) dropped: no consumer in client/src/solid or tui/src tests for that name (grep).
// E8 interrupt (TUI calls it with `void`, component/prompt/index.tsx:525).
for (const [variant, reply] of [["shim", { status: 400, body: { _tag: "BadRequest", message: "Session mutations are disabled in attach-only mode" } }], ["client-name", { status: 404, body: { _tag: "SessionNotFoundError", sessionID: S, message: "Session not found" } }]] as const)
  await scenario("E8 interrupt POST", variant, reply, async (c) => ({ result: describe(await tryIt(() => c.api.session.interrupt({ sessionID: S, resume: true }))) }), (p, m) => m === "POST" && p.endsWith("/interrupt"));
writeFileSync(process.argv[2]!, JSON.stringify(results, null, 2));
