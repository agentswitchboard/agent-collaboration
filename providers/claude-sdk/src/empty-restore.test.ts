import assert from "node:assert/strict";
import { test } from "node:test";
import { connect } from "./bridge-test-client.ts";

for (const kind of ["load", "resume"]) {
  test(`an empty ${kind} recreates the same ID with its saved setup and no replay`, async (t) => {
    const { rpc, uid, events } = connect(t);
    const sessionId = uid();
    const answer = await rpc("session/open", {
      kind,
      sessionId,
      cwd: "/empty-settings",
      recreateIfEmpty: true,
      permissionMode: "default",
      model: "sonnet",
      effort: "high",
      fast: true,
      additionalDirectories: ["/extra"],
      plugins: [{ type: "local", path: "/plugin" }],
      mcpServers: { fixture: { command: "fixture" } },
    });
    assert.equal(answer.ok, true, JSON.stringify(answer.error));
    assert.equal(answer.result?.sessionId, sessionId);
    assert.equal(answer.result?.model, "sonnet");
    assert.equal(answer.result?.permissionMode, "default");
    assert.equal(answer.result?.effort, "high");
    assert.equal(answer.result?.fastModeState, "on");
    assert.deepEqual(events, []);
    assert.ok((await rpc("session/close", { sessionId })).ok);
  });
}
test("an unproved missing transcript is refused before any ended notice", async (t) => {
  const { rpc, uid, events } = connect(t);
  for (const recreateIfEmpty of [undefined, false]) {
    const answer = await rpc("session/open", {
      kind: "load",
      sessionId: uid(),
      cwd: "/empty-no-proof",
      recreateIfEmpty,
    });
    assert.equal(answer.error?.code, "session_not_found");
    assert.deepEqual(events, []);
  }
});
test("a missing transcript is the only error that permits another query", async (t) => {
  const { rpc, uid } = connect(t);
  for (const [cwd, code] of [
    ["/resume-auth", "authentication_required"],
    ["/missing-history", "session_not_found"],
    ["/resume-sdk", "sdk_failure"],
    ["/settings-threw", "settings_unavailable"],
    ["/unsafe", "unauthorized_full_access"],
    ["/empty-mode", "not_restored"],
    ["/empty-rejected-model", "not_restored"],
    ["/empty-effort", "setting_refused"],
    ["/empty-fast", "not_restored"],
  ] as const) {
    const sessionId = uid();
    const answer = await rpc("session/open", {
      kind: "load",
      sessionId,
      cwd,
      recreateIfEmpty: true,
      permissionMode: cwd === "/unsafe" ? undefined : "default",
      model: "haiku",
      effort: "high",
      fast: cwd === "/empty-fast" ? true : undefined,
    });
    assert.equal(answer.error?.code, code, cwd);
    assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
  }
});
test("a successful resume of an eligible record retains its real history", async (t) => {
  const { rpc, uid, events } = connect(t);
  const sessionId = uid();
  const answer = await rpc("session/open", {
    kind: "load",
    cwd: "/work",
    sessionId,
    recreateIfEmpty: true,
  });
  assert.equal(answer.result?.sessionId, sessionId);
  assert.deepEqual(
    events.map((event) => event.method),
    ["session/replay"],
  );
});
