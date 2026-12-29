import assert from "node:assert/strict";
import { test } from "node:test";
import {
  boardPost,
  isolationRow,
  liveChecks,
  commandRefusal,
  promptOnce,
  requireEcho,
  runSteps,
} from "./preview-live-check.ts";

const from = { endpoint: { serviceId: "mac-a", endpointId: "claude-local" }, sessionId: "caller" };
const target = {
  endpoint: { serviceId: "mac-a", endpointId: "antigravity-local" },
  sessionId: "new-chat",
};
const close = [
  "conversation",
  "close",
  "--target",
  JSON.stringify(target),
  "--from",
  JSON.stringify(from),
];

function completed(text: string, stopReason = "endTurn") {
  return {
    kind: "completed",
    target,
    settlement: { stopReason, detail: { output: { text } } },
  };
}

test("only a completed assistant answer can prove an echo", () => {
  requireEcho(completed("nonce", "completed"), "nonce");
  requireEcho({ prompt: completed("nonce") }, "nonce");
  assert.throws(() => requireEcho({ ...completed("wrong"), message: "nonce" }, "nonce"));
  assert.throws(() => requireEcho({ ...completed("nonce"), kind: "pending" }, "nonce"));
  assert.throws(() => requireEcho(completed("nonce", "cancelled"), "nonce"));
});

test("first Antigravity turn carries effort and closes the wrapped target", () => {
  const calls: string[][] = [];
  promptOnce(
    (args) => {
      calls.push(args);
      const text = args[args.indexOf("--text") + 1] ?? "";
      return { prompt: completed(text.replace("Reply with ONLY: ", "")) };
    },
    "/work",
    from,
    "antigravity",
    "gemini-4-hydrogen",
    true,
  );
  const message = calls[0]?.at(-3);
  assert.match(message ?? "", /^Reply with ONLY: PREVIEW-ANTIGRAVITY-[\da-f-]+$/u);
  assert.deepEqual(calls, [
    [
      "conversation",
      "prompt",
      "--new",
      "--endpoint",
      "antigravity-local",
      "--mode",
      "auto",
      "--model",
      "gemini-4-hydrogen",
      "--effort",
      "low",
      "--access",
      "workspace-write",
      "--cwd",
      "/work",
      "--from",
      JSON.stringify(from),
      "--text",
      message,
      "--timeout-seconds",
      "80",
    ],
    close,
  ]);
});

test("a failed direct answer still closes its session", () => {
  const calls: string[][] = [];
  const ask = (args: string[]) => {
    calls.push(args);
    return completed("wrong");
  };
  const run = () => promptOnce(ask, "/work", from, "antigravity", "gemini-4-hydrogen");
  assert.throws(run, /nonce/u);
  assert.equal(calls[0]?.includes("--effort"), false);
  assert.deepEqual(calls[1], close);
});

test("a refusal reports its reason and still closes a created session", () => {
  const calls: string[][] = [];
  const ask = (args: string[]) => {
    calls.push(args);
    if (args[1] === "prompt") {
      const answer = { prompt: { target, reason: "model unavailable" } };
      throw commandRefusal(args, 2, JSON.stringify(answer), "irrelevant stderr");
    }
  };
  assert.throws(
    () => promptOnce(ask, "/work", from, "antigravity", "gemini-4-hydrogen"),
    /conversation prompt exited 2: model unavailable/u,
  );
  assert.deepEqual(calls[1], close);
  const args = ["thread", "post"];
  assert.equal(commandRefusal(args, 2, "", "x".repeat(300)).message.length, 240);
  assert.doesNotMatch(commandRefusal(args, 2, "", "Bearer private").message, /private/u);
});

test("a separate caller posts without joining and the creator reads it", async () => {
  const calls: string[][] = [];
  let body: string | undefined;
  await boardPost(
    (args) => {
      calls.push(["A", ...args]);
      return args[1] === "create" ? { threadId: "thread" } : { posts: [{ body }] };
    },
    (args) => {
      calls.push(["B", ...args]);
      body = args.at(-2);
    },
    "workspace",
    "area",
  );
  assert.equal(calls.length, 3);
  assert.deepEqual(calls[0]?.slice(0, 3), ["A", "thread", "create"]);
  assert.deepEqual(calls[1], [
    "B",
    "thread",
    "post",
    "--workspace-id",
    "workspace",
    "--body",
    body,
    "thread",
  ]);
  assert.deepEqual(calls[2], [
    "A",
    "post",
    "list",
    "--workspace-id",
    "workspace",
    "--thread-id",
    "thread",
    "--limit",
    "20",
  ]);
});

test("a failed turn and an absent sign-in never suppress later checks", async () => {
  const rows = await runSteps([
    {
      check: "claude-live-prompt",
      run: () => {
        throw new Error("wrong answer");
      },
    },
    { check: "cursor-live-prompt", skip: "no test sign-in configured", run: () => assert.fail() },
    { check: "isolation-zero-19742", run: () => "inspected" },
  ]);
  assert.deepEqual(
    rows.map((row) => row.status),
    ["failed", "notRun", "passed"],
  );
  assert.equal(rows[0]?.observed, "wrong answer");
});

test("post-walk isolation inspects both ports even when the first has a connection", async () => {
  const processes = [{ role: "app", pid: 123, startedAt: "start", command: "app" }];
  for (const busy of [0, 19741, 19742]) {
    const ports: number[] = [];
    const row = await isolationRow({ processes }, undefined, {
      descendantsOf: () => [],
      livingRecords: (records) => [...records],
      connectionsTo: (port, pids) => {
        ports.push(port);
        assert.deepEqual(pids, [123]);
        return port === busy ? ["connection"] : [];
      },
    });
    assert.deepEqual(ports, [19741, 19742]);
    assert.equal(row.check, "isolation-zero-19742");
    assert.equal(row.status, busy ? "failed" : "passed");
    assert.equal(
      row.observed,
      busy
        ? `connections to 19741: ${Number(busy === 19741)}, 19742: ${Number(busy === 19742)} after turns and app walk`
        : "zero connections to 19741/19742 from 1 processes after turns and app walk",
    );
  }
});

test("live checks can defer isolation until after the app walk", async () => {
  for (const options of [{}, { includeIsolation: false }]) {
    await liveChecks(
      {
        addresses: { macs: [{ accounts: { kind: "none" } }, { accounts: { kind: "none" } }] },
      } as import("./preview-schemas.ts").ReadyState,
      options,
      async (steps) => {
        assert.equal(
          steps.some((step) => step.check === "isolation-zero-19742"),
          options.includeIsolation !== false,
        );
        return [];
      },
    );
  }
});
