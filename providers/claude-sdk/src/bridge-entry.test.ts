import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { z } from "zod";
const frame = z.object({
  method: z.string().optional(),
  id: z.string().nullable().optional(),
  ok: z.boolean().optional(),
  result: z.record(z.string(), z.unknown()).optional(),
  params: z.record(z.string(), z.unknown()).optional(),
  error: z.object({ code: z.string() }).optional(),
});
function connect(t: import("node:test").TestContext): {
  child: ReturnType<typeof start>;
  read: () => Promise<z.infer<typeof frame>>;
  events: z.infer<typeof frame>[];
  rpc: (method: string, params?: object) => Promise<z.infer<typeof frame>>;
  until: (name: string) => Promise<z.infer<typeof frame>>;
  uid: () => string;
} {
  const start = () =>
    spawn(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        "await import(process.argv[2])",
        new URL("../fake-sdk.ts", import.meta.url).href,
        new URL("../../../crates/claude-sdk-harness/src/claude_sdk_bridge.mjs", import.meta.url)
          .href,
      ],
      { cwd: fileURLToPath(new URL("..", import.meta.url)), stdio: ["pipe", "pipe", "inherit"] },
    );
  const child = start();
  t.after(() => {
    child.stdin.end();
    child.kill();
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let count = 0;
  const uid = (): string => "01900000-0000-7000-8000-" + String(++count).padStart(12, "0");
  const read = async (): Promise<z.infer<typeof frame>> =>
    frame.parse(JSON.parse(z.string().parse((await lines.next()).value)));
  const events: z.infer<typeof frame>[] = [];
  async function rpc(method: string, params: object = {}): Promise<z.infer<typeof frame>> {
    const id = uid();
    child.stdin.write(JSON.stringify({ type: "request", id, method, params }) + "\n");
    for (;;) {
      const f = await read();
      if (f.id === id) return f;
      events.push(f);
    }
  }
  async function until(name: string): Promise<z.infer<typeof frame>> {
    for (;;) {
      const i = events.findIndex((f) => f.method === "session/" + name);
      if (i >= 0) return frame.parse(events.splice(i, 1)[0]);
      events.push(await read());
    }
  }
  return { child, read, events, rpc, until, uid };
}
test("conversation reset waits for init, precedes its delivery and deduplicates transcript IDs", async (t) => {
  const { rpc, uid, events, until } = connect(t);
  const sessionId = uid();
  assert.ok((await rpc("session/open", { kind: "create", sessionId, cwd: "/work" })).ok);
  assert.ok(
    (
      await rpc("session/prompt", {
        sessionId,
        messageUuid: uid(),
        contentBlocks: [{ type: "text", text: "reset transcript" }],
      })
    ).ok,
  );
  await until("result");
  const transcript = "01900000-0000-7000-8000-000000000099";
  assert.deepEqual(
    events.flatMap(({ method, params }) => {
      if (method === "session/init_observed") return [params?.session_id];
      if (method === "session/task_event") return ["task"];
      if (method === "session/conversation_reset") return [params];
      return [];
    }),
    [
      sessionId,
      "task",
      "",
      { sessionId, newSessionId: transcript, trigger: "clear" },
      transcript,
      transcript,
    ],
  );
  assert.ok((await rpc("session/close", { sessionId })).ok);
});

test("an unspecified reset and a later unannounced transcript change use distinct triggers", async (t) => {
  const { rpc, uid, events, until } = connect(t);
  const sessionId = uid();
  assert.ok((await rpc("session/open", { kind: "resume", sessionId, cwd: "/work" })).ok);
  assert.ok(
    (
      await rpc("session/prompt", {
        sessionId,
        messageUuid: uid(),
        contentBlocks: [{ type: "text", text: "restart transcript" }],
      })
    ).ok,
  );
  await until("result");
  assert.deepEqual(
    events.filter((e) => e.method === "session/conversation_reset").map((e) => e.params),
    [
      {
        sessionId,
        newSessionId: "01900000-0000-7000-8000-000000000099",
        trigger: "conversation_reset",
      },
      { sessionId, newSessionId: sessionId, trigger: "session_init" },
    ],
  );
});

test("real bridge, ordered replay, steering, asks, drift and fork custody", async (t) => {
  const { child, read, events, rpc, until, uid } = connect(t);
  child.stdin.write("bad\n");
  assert.equal((await read()).error?.code, "invalid_frame");
  assert.ok((await rpc("initialize")).ok);
  const sessionId = uid(),
    s = { sessionId },
    cwd = "/work";
  for (const dir of ["/unsafe", "/early"])
    assert.equal(
      (await rpc("session/open", { ...s, cwd: dir, kind: "load" })).error?.code,
      "unauthorized_full_access",
    );
  for (const kind of ["create", "resume"]) {
    assert.ok((await rpc("session/open", { ...s, cwd, kind })).ok);
    assert.ok((await rpc("session/close", s)).ok);
  }
  assert.ok((await rpc("session/open", { ...s, cwd, kind: "load" })).ok);
  assert.ok(events.some((f) => f.method === "session/replay"));
  const input = (text: string): object => ({
    ...s,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text }],
  });
  const steer = async (): Promise<unknown> =>
    (await rpc("session/steer", input("now"))).result?.outcome;
  assert.equal(await steer(), "needsPrompt");
  for (const [text, method] of [
    ["ask", "approval_request"],
    ["question", "question_request"],
  ] as const) {
    await rpc("session/prompt", input(text));
    const requestId = (await until(method)).params?.requestId;
    assert.equal(await steer(), "waitsForAnswer");
    assert.equal(
      (
        await rpc("session/approval_response", {
          requestId,
          decision: { behavior: "allow", updatedInput: {} },
        })
      ).result?.delivered,
      true,
    );
    assert.match(String((await until("result")).params?.result), /allow/);
  }
  await rpc("session/prompt", { ...input("compact"), isCompaction: true });
  await until("compact");
  await until("result");
  for (const [kind, value] of Object.entries({
    mode: "plan",
    model: "sonnet",
    fast: "on",
    effort: "high",
  })) {
    const result = (await rpc("session/set_setting", { ...s, kind, value })).result;
    assert.equal(result?.value, kind === "model" ? "claude-sonnet-5-6" : value);
  }
  for (const question of ["ok", "fail"]) {
    assert.equal(
      (
        await rpc("session/side_question", {
          parentSessionId: sessionId,
          cwd,
          question,
          timeoutMs: 5000,
        })
      ).result?.isError,
      question === "fail",
    );
    assert.equal(
      (await until("ephemeral_fork_created")).params?.sessionId,
      (await until("ephemeral_fork_deleted")).params?.sessionId,
    );
  }
  assert.ok((await rpc("session/fork", { parentSessionId: sessionId, cwd })).ok);
  for (const method of ["delete", "rename", "rewind", "interrupt", "close"])
    assert.ok(
      (
        await rpc("session/" + method, {
          ...s,
          cwd,
          title: "title",
          userMessageId: uid(),
          dryRun: true,
        })
      ).ok,
    );
});

for (const [cwd, setting] of [
  ["/no-default", "absent"],
  ["/work", "default"],
] as const) {
  test(`load without a saved mode requests auto when defaultMode is ${setting}`, async (t) => {
    const { rpc, uid } = connect(t);
    const opened = await rpc("session/open", { kind: "load", sessionId: uid(), cwd });
    assert.equal(opened.result?.permissionMode, "auto");
  });
}

test("a fork loaded without a recorded mode opens in auto", async (t) => {
  const { rpc, uid } = connect(t);
  const cwd = "/work";
  const parentSessionId = uid();
  const fork = await rpc("session/fork", { parentSessionId, cwd });
  const sessionId = z.string().min(1).parse(fork.result?.sessionId);
  assert.notEqual(sessionId, parentSessionId);
  const opened = await rpc("session/open", { kind: "load", sessionId, cwd });
  assert.equal(opened.result?.sessionId, sessionId);
  assert.equal(opened.result?.permissionMode, "auto");
});

test("implicit auto refuses full access from settings or SDK confirmation", async (t) => {
  const { rpc, uid } = connect(t);
  for (const cwd of ["/unsafe", "/project-unsafe", "/unsafe-confirmation"]) {
    const opened = await rpc("session/open", {
      kind: "load",
      sessionId: uid(),
      cwd,
      allowDangerouslySkipPermissions: true,
    });
    assert.equal(opened.error?.code, "unauthorized_full_access", cwd);
  }
});

test("an explicit full-access request still needs approval at open", async (t) => {
  const { rpc, uid } = connect(t);
  const opened = await rpc("session/open", {
    kind: "load",
    sessionId: uid(),
    cwd: "/work",
    permissionMode: "bypassPermissions",
  });
  assert.equal(opened.error?.code, "unauthorized_full_access");
});

test("only implicit auto can restore with a different safe confirmation", async (t) => {
  const { rpc, uid } = connect(t);
  const params = { kind: "resume", cwd: "/auto-unavailable" };
  const implicit = await rpc("session/open", { ...params, sessionId: uid() });
  assert.equal(implicit.result?.permissionMode, "acceptEdits");
  const explicit = await rpc("session/open", {
    ...params,
    sessionId: uid(),
    permissionMode: "auto",
  });
  assert.equal(explicit.error?.code, "not_restored");
});

test("explicit safe mode overrides unsafe defaults, privilege needs a separate grant", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  const open = { sessionId, cwd: "/unsafe", kind: "resume", permissionMode: "plan" };
  assert.ok((await rpc("session/open", open)).ok);
  const attempt = await rpc("session/set_setting", {
    sessionId,
    kind: "mode",
    value: "bypassPermissions",
  });
  assert.equal(attempt.error?.code, "unauthorized_full_access");
  await rpc("session/close", { sessionId });
  assert.ok(
    (
      await rpc("session/open", {
        ...open,
        cwd: "/work",
        permissionMode: "bypassPermissions",
        allowDangerouslySkipPermissions: true,
      })
    ).ok,
  );
  assert.ok(
    (
      await rpc("session/prompt", {
        sessionId,
        messageUuid: uid(),
        contentBlocks: [{ type: "text", text: "ok" }],
      })
    ).ok,
  );
  assert.equal((await until("init_observed")).params?.permissionMode, "bypassPermissions");
  assert.equal((await until("result")).params?.result, "done");
});
test("live unauthorized access closes the query for both notification paths", async (t) => {
  const { uid, rpc, until } = connect(t);
  for (const text of ["unsafe-init", "unsafe-status"]) {
    const sessionId = uid();
    assert.ok((await rpc("session/open", { sessionId, cwd: "/work", kind: "resume" })).ok);
    const input = { sessionId, messageUuid: uid(), contentBlocks: [{ type: "text", text }] };
    assert.ok((await rpc("session/prompt", input)).ok);
    assert.equal((await until("unauthorized_full_access")).params?.sessionId, sessionId);
    assert.equal((await rpc("session/prompt", input)).error?.code, "not_open");
  }
});
test("invalid blocks are rejected before submission", async (t) => {
  const { uid, rpc } = connect(t);
  const response = await rpc("session/prompt", {
    sessionId: uid(),
    messageUuid: uid(),
    contentBlocks: [{ type: "text" }],
  });
  assert.equal(response.error?.code, "invalid_frame");
});

test("interrupt withdraws an ask and a late approval cannot answer it", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  await rpc("session/open", { sessionId, cwd: "/work", kind: "create" });
  await rpc("session/prompt", {
    sessionId,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text: "ask" }],
  });
  const requestId = (await until("approval_request")).params?.requestId;
  await rpc("session/interrupt", { sessionId, cancelQueued: true });
  assert.equal((await until("ask_withdrawn")).params?.requestId, requestId);
  assert.equal(
    (await rpc("session/approval_response", { requestId, decision: { behavior: "allow" } })).result
      ?.delivered,
    false,
  );
  assert.match(String((await until("result")).params?.result), /deny/);
});

test("missing machine policy and failed settings resolution refuse before opening", async (t) => {
  const { uid, rpc } = connect(t);
  for (const cwd of ["/policy-failed", "/settings-threw"]) {
    const sessionId = uid();
    const response = await rpc("session/open", { kind: "load", sessionId, cwd });
    assert.equal(response.error?.code, "settings_unavailable");
    assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
  }
});
test("authoritative idle retires outstanding input and makes the next prompt possible", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid(),
    messageUuid = uid();
  assert.ok((await rpc("session/open", { kind: "resume", sessionId, cwd: "/work" })).ok);
  const input = { sessionId, messageUuid, contentBlocks: [{ type: "text", text: "orphan" }] };
  assert.ok((await rpc("session/prompt", input)).ok);
  for (const state of ["running", "requires_action", "idle"]) {
    const event = await until("state_changed");
    assert.equal(event.params?.state, state);
    if (state === "idle") assert.deepEqual(event.params?.orphanedMessageUuids, [messageUuid]);
  }
  assert.equal(
    (await rpc("session/steer", { ...input, messageUuid: uid() })).result?.outcome,
    "needsPrompt",
  );
  assert.ok(
    (
      await rpc("session/prompt", {
        sessionId,
        messageUuid: uid(),
        contentBlocks: [{ type: "text", text: "next" }],
      })
    ).ok,
  );
  assert.equal((await until("result")).params?.result, "done");
});
test("effort default clears the override and init reconciles the effective value", async (t) => {
  const { uid, rpc, until } = connect(t);
  const sessionId = uid();
  const opened = await rpc("session/open", {
    kind: "resume",
    sessionId,
    cwd: "/work",
    model: "sonnet",
    effort: "low",
  });
  assert.equal(opened.result?.model, "sonnet");
  assert.equal(opened.result?.effort, "low");
  const reset = await rpc("session/set_setting", { sessionId, kind: "effort", value: "default" });
  assert.equal(reset.result?.value, "default");
  assert.equal(reset.result?.applied, true);
  await rpc("session/prompt", {
    sessionId,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text: "next" }],
  });
  assert.equal((await until("init_observed")).params?.effort, "high");
});

test("reload confirms the offered base model before reading the plan answer", async (t) => {
  const { rpc, uid } = connect(t);
  for (const [kind, cwd, model] of [
    ["load", "/before-plan", "haiku"],
    ["load", "/work", "haiku"],
    ["resume", "/already-plan", "claude-haiku-5-5"],
  ] as const) {
    const sessionId = uid();
    const opened = await rpc("session/open", {
      sessionId,
      kind,
      cwd,
      permissionMode: "plan",
      model,
      effort: "low",
    });
    assert.equal(opened.ok, true, JSON.stringify(opened.error));
    assert.equal(opened.result?.model, "claude-sonnet-5-6");
    assert.equal(opened.result?.permissionMode, "plan");
    assert.equal(opened.result?.effort, "low");
    assert.ok((await rpc("session/close", { sessionId })).ok);
  }
});
test("plan overrides never excuse an unoffered or rejected model, or silent default-mode failure", async (t) => {
  const { rpc, uid } = connect(t);
  for (const [cwd, permissionMode, model] of [
    ["/work", "plan", "nonexistent-model"],
    ["/reject-model", "plan", "haiku"],
    ["/ignore-model", "default", "haiku"],
    ["/work", "default", "invalid"],
  ] as const) {
    const sessionId = uid();
    const response = await rpc("session/open", {
      sessionId,
      kind: "load",
      cwd,
      model,
      permissionMode,
    });
    assert.equal(response.error?.code, "not_restored", cwd);
    assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
  }
});
test("unsafe confirmation during plan restore closes the session", async (t) => {
  const { rpc, uid } = connect(t);
  const sessionId = uid();
  const response = await rpc("session/open", {
    sessionId,
    kind: "load",
    cwd: "/unsafe-confirmation",
    model: "haiku",
    permissionMode: "plan",
  });
  assert.equal(response.error?.code, "unauthorized_full_access");
  assert.equal((await rpc("session/close", { sessionId })).error?.code, "not_open");
});

test("a late background result cannot finish a new foreground prompt", async (t) => {
  const { rpc, uid, until } = connect(t);
  const sessionId = uid();
  const input = (text: string): object => ({
    sessionId,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text }],
  });
  assert.ok((await rpc("session/open", { kind: "create", sessionId, cwd: "/background" })).ok);
  const held = await rpc("session/prompt", input("hold"));
  assert.deepEqual((await until("result")).params?.origin, { kind: "task-notification" });
  const steering = await rpc("session/steer", input("continue"));
  assert.equal(steering.result?.outcome, "enqueued");
  assert.deepEqual((await until("result")).params?.user_message_uuids, [
    held.result?.messageUuid,
    steering.result?.messageUuid,
  ]);
});

test("steer waits for the foreground tool and the first result credits both inputs", async (t) => {
  const { rpc, uid, until } = connect(t);
  const sessionId = uid();
  const input = (text: string): object => ({
    sessionId,
    messageUuid: uid(),
    contentBlocks: [{ type: "text", text }],
  });
  assert.ok((await rpc("session/open", { kind: "create", sessionId, cwd: "/work" })).ok);
  const held = await rpc("session/prompt", input("hold"));
  await until("partial");
  const steering = await rpc("session/steer", input("continue"));
  assert.equal(steering.result?.outcome, "enqueued");
  const tool = await until("user");
  assert.deepEqual(tool.params?.message, {
    content: [
      {
        type: "tool_result",
        tool_use_id: held.result?.messageUuid,
        is_error: false,
        content: "phase-one",
      },
    ],
  });
  const first = (await until("result")).params;
  assert.equal(first?.stop_reason, "end_turn");
  assert.deepEqual(first?.user_message_uuids, [
    held.result?.messageUuid,
    steering.result?.messageUuid,
  ]);
  assert.deepEqual(first?.modelUsage, { sonnet: {} });
  assert.equal(
    z.object({ model: z.string() }).parse((await until("assistant")).params?.message).model,
    "sonnet",
  );
});
