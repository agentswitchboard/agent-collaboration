import { test, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { connect } from "./bridge-test-client.ts";

async function openFixture(t: TestContext, cwd = "/work") {
  const bridge = connect(t);
  const { rpc, uid } = bridge;
  const sessionId = uid();
  assert.ok((await rpc("session/open", { sessionId, kind: "create", cwd })).ok);
  async function send(text: string, method = "session/prompt"): Promise<string> {
    const messageUuid = uid();
    const response = await rpc(method, {
      sessionId,
      messageUuid,
      contentBlocks: [{ type: "text", text }],
    });
    assert.ok(response.ok, JSON.stringify(response.error));
    return messageUuid;
  }
  return { ...bridge, sessionId, send };
}

for (const kind of ["stream_event", "assistant", "init", "tool_progress", "user"]) {
  test(`a foreground ${kind} without another running event lets idle release a lost prompt`, async (t) => {
    const { send, until, events } = await openFixture(t);
    const first = await send("bg-agent");
    assert.deepEqual((await until("result")).params?.user_message_uuids, [first]);
    assert.equal((await until("state_changed")).params?.state, "running");
    const second = await send("bg-orphan " + kind);
    const idle = await until("state_changed");
    assert.equal(idle.params?.state, "idle");
    assert.deepEqual(idle.params?.orphanedMessageUuids, [second]);
    assert.ok(!events.some((event) => event.method === "session/result"));
    const third = await send("continue");
    assert.deepEqual((await until("result")).params?.user_message_uuids, [third]);
  });
}

test("unrelated background work cannot assign the previous idle to a queued prompt", async (t) => {
  const { send, until } = await openFixture(t);
  await send("bg-agent");
  await until("result");
  await until("state_changed");
  const next = await send("bg-distractor");
  assert.deepEqual((await until("state_changed")).params?.orphanedMessageUuids, []);
  assert.deepEqual((await until("result")).params?.user_message_uuids, [next]);
});

test("interrupt cancels an SDK-queued steer before it can run", async (t) => {
  const { send, rpc, until, sessionId } = await openFixture(t, "/queued-steer");
  const held = await send("hold");
  await until("partial");
  const steer = await send("deferred", "session/steer");
  assert.equal((await until("task_event")).params?.subtype, "task_progress");
  const stop = await rpc("session/interrupt", { sessionId });
  assert.deepEqual(stop.result, { stillQueued: [], cancelled: [steer] });
  const aborted = (await until("result")).params;
  assert.equal(aborted?.terminal_reason, "aborted_tools");
  assert.equal(aborted?.user_message_uuid, held);
  const next = await send("continue");
  assert.deepEqual((await until("result")).params?.user_message_uuids, [next]);
});

test("interrupt drains a steer the SDK has not read yet", async (t) => {
  const { send, rpc, until, sessionId } = await openFixture(t, "/local-steer");
  const held = await send("hold");
  await until("partial");
  const steer = await send("local", "session/steer");
  const stop = await rpc("session/interrupt", { sessionId });
  assert.deepEqual(stop.result, { stillQueued: [], cancelled: [steer] });
  assert.equal((await until("result")).params?.user_message_uuid, held);
  const next = await send("continue");
  assert.deepEqual((await until("result")).params?.user_message_uuids, [next]);
});

test("an SDK without async cancellation reports survivors that still run", async (t) => {
  const { send, rpc, until, sessionId } = await openFixture(t, "/missing-cancel");
  const held = await send("hold");
  await until("partial");
  const steer = await send("deferred", "session/steer");
  await until("task_event");
  const stop = await rpc("session/interrupt", { sessionId });
  assert.deepEqual(stop.result, { stillQueued: [steer], cancelled: [] });
  assert.equal((await until("result")).params?.user_message_uuid, held);
  assert.deepEqual((await until("result")).params?.user_message_uuids, [steer]);
});

test("failed SDK cancellations leave accurate survivors and still attempt later IDs", async (t) => {
  const { send, rpc, until, sessionId } = await openFixture(t, "/queued-steer");
  await send("hold");
  await until("partial");
  const ids: string[] = [];
  for (const text of ["throws", "too late", "already cancelled", "deferred"]) {
    ids.push(await send(text, "session/steer"));
    await until("task_event");
  }
  const stop = await rpc("session/interrupt", { sessionId });
  assert.deepEqual(stop.result, { stillQueued: ids.slice(0, 2), cancelled: ids.slice(2) });
});

test("explicit setter refusals keep their reason, but a lost reply is still uncertain", async (t) => {
  const { rpc, sessionId } = await openFixture(t, "/bypass-disabled");
  for (const [kind, value, reason] of [
    [
      "mode",
      "bypassPermissions",
      "Cannot set permission mode to bypassPermissions because it is disabled by settings",
    ],
    ["model", "unsupported", "Unsupported model"],
    ["fast", "on", "Fast mode is not supported"],
    ["effort", "max", "Invalid effort level"],
  ] as const) {
    const response = await rpc("session/set_setting", {
      sessionId,
      kind,
      value,
      allowDangerouslySkipPermissions: true,
    });
    assert.deepEqual(response.error, { code: "setting_refused", message: reason });
  }
  const unknown = await rpc("session/set_setting", { sessionId, kind: "model", value: "lost" });
  assert.equal(unknown.error?.code, "sdk_failure");
  const approved = await rpc("session/set_setting", { sessionId, kind: "mode", value: "plan" });
  assert.equal(approved.result?.mode, "plan");
});
