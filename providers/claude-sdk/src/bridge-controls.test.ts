import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "./bridge-test-client.ts";

test("full access requires explicit approval on an already-open session", async (t) => {
  const { uid, rpc, until } = connect(t);
  for (const permissionMode of ["default", "auto"]) {
    const sessionId = uid();
    assert.equal(
      (await rpc("session/open", { kind: "create", permissionMode, sessionId, cwd: "/work" }))
        .result?.permissionMode,
      permissionMode,
    );
    const change = { sessionId, kind: "mode", value: "bypassPermissions" };
    assert.equal(
      (await rpc("session/set_setting", change)).error?.code,
      "unauthorized_full_access",
    );
    const approved = await rpc("session/set_setting", {
      ...change,
      allowDangerouslySkipPermissions: true,
    });
    assert.equal(approved.result?.applied, true);
    assert.equal(approved.result?.mode, "bypassPermissions");
    assert.ok(
      (
        await rpc("session/prompt", {
          sessionId,
          messageUuid: uid(),
          contentBlocks: [{ type: "text", text: "continue" }],
        })
      ).ok,
    );
    assert.equal((await until("init_observed")).params?.permissionMode, "bypassPermissions");
    assert.equal((await until("result")).params?.result, "done");
    assert.ok((await rpc("session/close", { sessionId })).ok);
  }
});

test("unexpected live full-access confirmation kills the session", async (t) => {
  const { uid, rpc, events } = connect(t);
  const sessionId = uid();
  assert.ok(
    (await rpc("session/open", { kind: "create", sessionId, cwd: "/unsafe-live-confirmation" })).ok,
  );
  assert.equal(
    (
      await rpc("session/set_setting", {
        sessionId,
        kind: "mode",
        value: "plan",
        allowDangerouslySkipPermissions: true,
      })
    ).error?.code,
    "unauthorized_full_access",
  );
  assert.ok(
    events.some(
      (e) => e.method === "session/unauthorized_full_access" && e.params?.sessionId === sessionId,
    ),
  );
  assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
});

test("bridge failures carry bounded single-line SDK reasons with credential values removed", async (t) => {
  const { uid, rpc } = connect(t);
  const open = (cwd: string): ReturnType<typeof rpc> =>
    rpc("session/open", { kind: "load", sessionId: uid(), cwd });
  const missing = (await open("/missing-session")).error;
  assert.deepEqual(missing, {
    code: "session_not_found",
    message: "No conversation found for this session",
  });
  const auth = (await open("/auth-failure")).error;
  assert.equal(auth?.code, "authentication_required");
  assert.match(auth.message, /401 Unauthorized/);
  assert.doesNotMatch(auth.message, /TOP_SECRET|MOCK_A|MOCK_B/);
  const generic = (await open("/sdk-failure")).error;
  assert.equal(generic?.code, "sdk_failure");
  assert.match(generic.message, /^SDK failure details x+/);
  assert.equal(generic.message.length, 512);
  assert.doesNotMatch(generic.message, /[\r\n\0]/);
});

test("a stream exception emits its sanitized reason before closing", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  assert.ok((await rpc("session/open", { kind: "create", sessionId, cwd: "/stream-error" })).ok);
  await rpc("session/prompt", {
    sessionId,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text: "start" }],
  });
  const ended = (await until("ended")).params;
  assert.equal(ended?.sessionId, sessionId);
  assert.match(String(ended?.error), /^stream dropped /);
  assert.doesNotMatch(String(ended?.error), /[\r\n]|CANARY/);
  assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
});

test("interrupt settles held input as aborted_streaming and the next prompt gets its own result", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  const prompt = (text: string): ReturnType<typeof rpc> =>
    rpc("session/prompt", {
      sessionId,
      messageUuid: uid(),
      contentBlocks: [{ type: "text", text }],
    });
  assert.ok((await rpc("session/open", { kind: "create", sessionId, cwd: "/work" })).ok);
  const held = await prompt("hold");
  await until("partial");
  assert.ok((await rpc("session/interrupt", { sessionId })).ok);
  const abort = (await until("result")).params;
  assert.equal(abort?.subtype, "error_during_execution");
  assert.equal(abort.is_error, true);
  assert.equal(abort.terminal_reason, "aborted_streaming");
  assert.equal(abort.stop_reason, null);
  assert.equal(abort.user_message_uuid, held.result?.messageUuid);
  const next = await prompt("continue");
  assert.ok(next.ok);
  assert.deepEqual((await until("result")).params?.user_message_uuids, [next.result?.messageUuid]);
});

test("an API error carries its status and the next prompt opens on the previous model", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  const request = (text: string): ReturnType<typeof rpc> =>
    rpc("session/prompt", {
      sessionId,
      messageUuid: uid(),
      contentBlocks: [{ type: "text", text }],
    });
  assert.ok(
    (await rpc("session/open", { kind: "create", sessionId, cwd: "/work", model: "haiku" })).ok,
  );
  const failed = await request("auth failure");
  assert.equal((await until("init_observed")).params?.model, "haiku");
  const terminal = (await until("result")).params;
  assert.equal(terminal?.is_error, true);
  assert.equal(terminal.api_error_status, 401);
  assert.equal(terminal.terminal_reason, "api_error");
  assert.equal(terminal.user_message_uuid, failed.result?.messageUuid);
  const next = await request("continue");
  assert.ok(next.ok);
  assert.equal((await until("init_observed")).params?.model, "haiku");
  assert.deepEqual((await until("result")).params?.user_message_uuids, [next.result?.messageUuid]);
});

test("unsafe startup confirmation is reported before session refusal", async (t) => {
  const { uid, rpc, events } = connect(t);
  const sessionId = uid();
  const opened = await rpc("session/open", {
    kind: "create",
    sessionId,
    cwd: "/unsafe-confirmation",
  });
  assert.equal(opened.error?.code, "unauthorized_full_access");
  assert.ok(
    events.some(
      (e) => e.method === "session/unauthorized_full_access" && e.params?.sessionId === sessionId,
    ),
  );
  assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
});
