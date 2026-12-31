import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import { approvalCommandPrompt, checkApprovals } from "./approvals.ts";
import { targetSchema } from "./target.ts";
import {
  type ApprovalOfferView,
  findAllowOnceAndDecline,
  isRouterMcpToolOffer,
  matchesScopedRouterToolOffer,
  offerSearchText,
  readApprovalOffer,
  readQuestionOffer,
  findQuestionChoice,
  withRouterToolApprovals,
} from "./approval-watcher.ts";
import { checkSessions, isRemoteProgramUnavailable } from "./sessions.ts";
import { findString } from "./board.ts";
import { CheckList, renderReport, reportPassed, type CheckRow } from "./report.ts";
import { RouterCli, RouterRefusal } from "./router-cli.ts";
import {
  askAgain,
  closeSession,
  closeSessionArguments,
  finishedTurn,
  startAndAsk,
  startOnOtherMac,
  startWithoutMessage,
  messageBody,
  nextFiveMinuteMark,
  toolCallsFromEvents,
  type ToolCall,
} from "./session-work.ts";
import { firstTryProblem } from "./tools.ts";
import { collectStrings } from "./upgrade.ts";

const row = (status: CheckRow["status"]): CheckRow => ({
  feature: "tools",
  subject: "Claude",
  check: "its message arrives",
  status,
  observed: "",
});
const call = (text: string, status = "completed"): ToolCall => ({ id: text, text, status });

void test("a run passes only when it checked something and every check passed", () => {
  assert.equal(reportPassed([row("passed"), row("passed")]), true);
  assert.equal(reportPassed([row("passed"), row("notRun")]), false);
  assert.equal(reportPassed([row("passed"), row("failed")]), false);
  assert.equal(reportPassed([]), false);
});

void test("a failed check keeps its reason and the checks behind it are reported as not run", async () => {
  const list = new CheckList("sessions", "Codex");
  const value = await list.run("it starts", () => Promise.reject(new Error("refused | here")));
  assert.equal(value, undefined);
  list.notRun(["it can be closed"], "no session");
  assert.deepEqual(
    list.rows.map(({ check, status, observed }) => [check, status, observed]),
    [
      ["it starts", "failed", "refused | here"],
      ["it can be closed", "notRun", "no session"],
    ],
  );
  const text = renderReport({
    target: "preview",
    routerVersion: "1",
    startedAt: "a",
    endedAt: "b",
    rows: list.rows,
  });
  assert.match(text, /0 passed, 1 failed, 1 not run/u);
  assert.match(text, /refused \\\| here/u);
});

void test("the first tool counts only when one call sent the message", () => {
  assert.equal(
    firstTryProblem([
      call("ToolSearch"),
      call("File /plugin/message_send.json"),
      call("MCP Tool message_send"),
    ]),
    undefined,
  );
  assert.match(
    firstTryProblem([
      call("mcp__agent-router-coordination__message_send"),
      call("mcp__router-coordination__message_send"),
    ]) ?? "",
    /agent-router-coordination.*; mcp__router/u,
  );
  assert.match(firstTryProblem([call("a__message_send", "failed")]) ?? "", /failed/u);
  assert.match(
    firstTryProblem([call("agent-collaboration message send --to x --body y")]) ?? "",
    /message send/u,
  );
  assert.match(
    firstTryProblem([call("agent-collaboration message send --help")]) ?? "",
    /no call/u,
  );
});

void test("a tool call is counted once, with the state it ended in", () => {
  const event = (status: string): string =>
    JSON.stringify({
      event: { event: { item: { itemId: "1", kind: { kind: "toolCall", status }, text: "t" } } },
    });
  assert.deepEqual(
    toolCallsFromEvents(`${event("inProgress")}\n${event("completed")}\n{"kind":"toolCall","cut`),
    [{ id: "1", text: "t", status: "completed" }],
  );
});

void test("a message is compared by its whole text in either form of the answer", () => {
  assert.equal(messageBody({ body: { kind: "direct", body: " mark " } }), "mark");
  assert.equal(messageBody({ text: "mark" }), "mark");
  assert.equal(messageBody({}), undefined);
});

void test("the next five-minute mark leaves at least a minute", () => {
  const at = (time: string): string =>
    nextFiveMinuteMark(Date.parse(`2026-01-01T10:${time}Z`))
      .toISOString()
      .slice(11, 16);
  assert.equal(at("01:00"), "10:05");
  assert.equal(at("04:00"), "10:05");
  assert.equal(at("04:01"), "10:10");
});

void test("ids are found wherever an answer keeps them", () => {
  const answer = { page: [{ target: { sessionId: "a" } }, { sessionId: "b", other: null }] };
  assert.deepEqual([...collectStrings(answer, "sessionId")], ["a", "b"]);
  assert.equal(findString(answer, "sessionId"), "a");
  assert.equal(findString(answer, "threadId"), undefined);
});

const program = { name: "Cursor", endpoint: "cursor-local", auto: {} };
const session = {
  endpoint: { serviceId: "service", endpointId: program.endpoint },
  sessionId: "session",
};
const caller = {
  address: { machineId: "here", sessionId: "caller" },
  serviceId: "local-service",
  routerVersion: "test",
};
function stubCli(
  handler: (args: readonly string[]) => unknown,
  target: Partial<RouterCli["target"]> = {},
): RouterCli {
  return {
    target: {
      name: "test",
      cli: "/unused",
      folder: "/fixture",
      workspaceId: "workspace",
      areaId: "area",
      programs: [program],
      otherMac: { machineId: "there", label: "remote", folder: "/remote" },
      ...target,
    },
    call: async (args): Promise<unknown> => handler(args),
    caller: () => Promise.resolve(caller),
    text: () => Promise.reject(new Error("unexpected text command")),
  };
}

void test("only an explicit caller clears inherited harness identities in the child", async (t) => {
  const inherited = {
    ANTIGRAVITY_CONVERSATION_ID: "ambient",
    ANTIGRAVITY_ROOT_CONVERSATION_ID: "root",
    ANTIGRAVITY_TRAJECTORY_ID: "trajectory",
    CLAUDE_CODE_SESSION_ID: "claude",
    CODEX_THREAD_ID: "codex",
    CURSOR_CONVERSATION_ID: "cursor",
    SWITCHBOARD_SESSION_ID: "outer",
  };
  const original = process.env;
  t.after(() => {
    process.env = original;
  });
  process.env = { ...original, ...inherited };
  const target = stubCli(() => undefined, { cli: process.execPath }).target;
  const read = ["-p", `JSON.stringify(process.env, ${JSON.stringify(Object.keys(inherited))})`];
  const explicit = new RouterCli({ ...target, callerSessionId: "preview" });
  assert.deepEqual(JSON.parse(await explicit.text(read)), { SWITCHBOARD_SESSION_ID: "preview" });
  assert.deepEqual(JSON.parse(await new RouterCli(target).text(read)), inherited);
});

void test("local and remote conversations use the admitted caller on the local Router", async () => {
  for (const callerEndpointId of ["claude-local", undefined]) {
    const cli = new RouterCli(
      stubCli(() => undefined, { callerSessionId: "caller", callerEndpointId }).target,
    );
    const calls: (readonly string[])[] = [];
    cli.call = async (args): Promise<unknown> => {
      if (args[0] === "whoami") {
        assert.ok(callerEndpointId);
        return {
          serviceVersion: "test",
          result: { record: { serviceId: "local-service", dmAddress: caller.address } },
        };
      }
      calls.push(args);
      if (args[1] === "prompt") return completedCodexTurn("session", "ok");
      return { kind: "created", target: session };
    };
    await startAndAsk(cli, program, {}, "workspace-write", "hello");
    await startWithoutMessage(cli, program, {}, "workspace-write");
    await askAgain(cli, session, "again");
    await closeSession(cli, session);
    await startOnOtherMac(cli, program, "there", "/remote");
    await closeSession(cli, session, "there");
    assert.equal(calls.length, 6);
    for (const args of calls) {
      const index = args.indexOf("--from");
      if (callerEndpointId === undefined) assert.equal(index, -1);
      else {
        assert.ok(index > 0, args.join(" "));
        assert.deepEqual(JSON.parse(args[index + 1] ?? ""), {
          endpoint: { serviceId: "local-service", endpointId: "claude-local" },
          sessionId: "caller",
        });
      }
    }
  }
});

void test("local close takes a session reference and remote close takes a machine and session id", () => {
  assert.deepEqual(closeSessionArguments(session), [
    "conversation",
    "close",
    "--target",
    JSON.stringify(session),
  ]);
  assert.deepEqual(closeSessionArguments(session, "there"), [
    "conversation",
    "close",
    "--target-machine-id",
    "there",
    "--target",
    "session",
  ]);
});

void test("unfinished and unexpected turns name the operation, reason or kind", () => {
  assert.throws(() => finishedTurn({ kind: "pending", operationId: "op-1", target: session }), {
    message: "the turn did not finish in time (pending, operation op-1)",
  });
  assert.throws(() => finishedTurn({ prompt: { kind: "pending", operationId: "op-2" } }), {
    message: "the turn did not finish in time (pending, operation op-2)",
  });
  assert.throws(() => finishedTurn({ kind: "running" }), {
    message: "the turn did not finish in time (running)",
  });
  assert.throws(() => finishedTurn({ prompt: { kind: "lost" } }), {
    message: "unexpected turn answer: lost",
  });
  assert.throws(() => finishedTurn({ error: { reason: "offline" } }), {
    message: "unexpected turn answer: offline",
  });
  assert.throws(() => finishedTurn(null), { message: "unexpected turn answer: unknown answer" });
});

void test("providerSteered needs a real turn ending before it can return an answer", async (t) => {
  let now = 0;
  t.mock.method(runtimeClock, "monotonicNow", (): number => now);
  t.mock.method(runtimeClock, "delay", (ms: number): Promise<void> => {
    now += ms;
    return Promise.resolve();
  });
  const target = { ...session, endpoint: { ...session.endpoint, endpointId: "claude-local" } };
  const detail = { kind: "providerSteered", turnApprover: { humanId: "approver" } };
  const answer = { kind: "completed", operationId: "op", target, settlement: { target, detail } };
  assert.throws(() => finishedTurn(answer), /unexpected turn answer: completed/u);

  const cli = stubCli(() => answer);
  const snapshot = { kind: "snapshotEnd", cursor: { epoch: 7, afterSequence: 0 } };
  const input = { turnId: "turn", inputId: "steer" };
  const item = { itemId: "reply", kind: { kind: "agentMessage" }, text: "sent" };
  const outcome = { kind: "ended", stop_reason: "endTurn" };
  const events = [
    snapshot,
    { sequence: 1, event: { kind: "inputAccepted", ...input } },
    { sequence: 2, event: { kind: "itemStarted", item } },
    { sequence: 3, event: { kind: "turnEnded", turnId: "turn", outcome } },
  ];
  const page = (events: unknown[]): string =>
    JSON.stringify({ events, endReason: "deadlineReached" });
  cli.text = () => Promise.resolve(page(events));
  assert.deepEqual(await askAgain(cli, target, "send", 1), { session: target, answer: "sent" });

  cli.text = () => Promise.resolve(page([snapshot]));
  await assert.rejects(
    askAgain(cli, target, "send", 1),
    /the steered turn did not finish within 1 s/u,
  );
});

void test("failed starts close a known session and preserve the original failure", async () => {
  for (const result of [
    { kind: "pending", target: session },
    new RouterRefusal("refused", { target: session }),
    new Error("transport"),
  ]) {
    const calls: string[][] = [];
    const cli = stubCli((args) => {
      calls.push([...args]);
      if (args[1] === "close") throw new Error("cleanup failed");
      if (result instanceof Error) throw result;
      return result;
    });
    await assert.rejects(
      startAndAsk(cli, program, {}, "workspace-write", "hello"),
      result instanceof Error ? result : /did not finish/u,
    );
    assert.deepEqual(
      calls.slice(1),
      result instanceof Error && !(result instanceof RouterRefusal)
        ? []
        : [closeSessionArguments(session)],
    );
  }
});

void test("empty local creation verifies the workspace before the first prompt and always closes", async (t) => {
  const serviceDirectory = mkdtempSync(join(tmpdir(), "empty-registration-"));
  const db = new DatabaseSync(join(serviceDirectory, "session-log.sqlite"));
  t.after(() => {
    db.close();
    rmSync(serviceDirectory, { recursive: true, force: true });
  });
  db.exec("CREATE TABLE session_headers(agent_session_id TEXT, workspace_id TEXT)");
  const workspaceId = "019f0000-0000-7000-8000-00000000d101";
  for (const state of ["missing", "wrong", "duplicate", "wrong answer", "ready"]) {
    db.exec("DELETE FROM session_headers");
    const calls: string[] = [];
    const cli = stubCli(
      (args) => {
        if (args.includes("--new")) throw new Error("separate journey");
        if (args[1] === "create") {
          calls.push("create");
          assert.ok(!args.includes("--text"));
          const insert = db.prepare("INSERT INTO session_headers VALUES (?, ?)");
          if (state !== "missing")
            insert.run(
              session.sessionId,
              state === "wrong" ? "019f0000-0000-7000-8000-00000000d102" : workspaceId,
            );
          if (state === "duplicate") insert.run(session.sessionId, workspaceId);
          return { kind: "created", target: session };
        }
        if (args[1] === "prompt") {
          calls.push("prompt");
          assert.equal(args[args.indexOf("--to") + 1], JSON.stringify(session));
          const mark = args[args.indexOf("--text") + 1]?.match(/first-[0-9a-f]{8}/u)?.[0];
          assert.ok(mark);
          const text = state === "wrong answer" ? "no" : mark;
          return {
            kind: "completed",
            target: session,
            settlement: { stopReason: "completed", detail: { output: { text } } },
          };
        }
        assert.deepEqual(args, closeSessionArguments(session));
        calls.push("close");
        return {};
      },
      { serviceDirectory, workspaceId, otherMac: undefined },
    );
    const rows = await checkSessions(cli, caller);
    assert.deepEqual(
      calls,
      state === "ready" || state === "wrong answer"
        ? ["create", "prompt", "close"]
        : ["create", "close"],
      state,
    );
    assert.equal(
      rows.find((entry) => entry.check === "an empty session accepts its first message")?.status,
      state === "ready" ? "passed" : "failed",
      state,
    );
  }
});

void test("only an unavailable remote program skips all three remote checks", async () => {
  const unavailable =
    "Cursor is not ready on that Mac: not installed, switched off, or not signed in";
  assert.equal(isRemoteProgramUnavailable(new Error(unavailable)), true);
  assert.equal(isRemoteProgramUnavailable(new Error("refused")), false);
  for (const reason of [unavailable, "refused"]) {
    const cli = stubCli((args) => {
      throw new RouterRefusal(args[1] === "create" ? reason : "local", {});
    });
    const rows = (await checkSessions(cli, caller)).filter(
      (entry) => entry.subject === "Cursor, remote",
    );
    const skipped = reason === unavailable;
    assert.deepEqual(
      rows.map(({ check, status, observed }) => [check, status, observed]),
      [
        ["it starts", skipped ? "notRun" : "failed", reason],
        ["a message to it is answered", "notRun", skipped ? reason : "no session"],
        ["it can be closed", "notRun", skipped ? reason : "no session"],
      ],
    );
    assert.equal(reportPassed(rows), false);
  }
});

void test("checkSessions closes the answering remote session on its own machine", async () => {
  const closes: string[][] = [];
  let mark: string | undefined;
  const cli = stubCli((args) => {
    if (args[1] === "create" && args.includes("--target-machine-id")) {
      return { kind: "created", target: session };
    }
    if (args[0] === "approval") return { value: { items: [] } };
    if (args[1] === "send") {
      mark = args.at(-1)?.match(/other-mac-[0-9a-f]+/u)?.[0];
      assert.ok(mark);
      return {};
    }
    if (args[1] === "inbox" && mark) {
      return { value: { messages: [{ sender: { value: session }, text: mark }] } };
    }
    if (args[1] === "close") {
      closes.push([...args]);
      return {};
    }
    throw new Error("local start unavailable");
  });
  const remote = (await checkSessions(cli, caller)).filter(
    (row) => row.subject === "Cursor, remote",
  );
  assert.deepEqual(
    remote.map(({ status }) => status),
    ["passed", "passed", "passed"],
  );
  assert.deepEqual(closes, [
    ["conversation", "close", "--target-machine-id", "there", "--target", session.sessionId],
  ]);
});

const options = [
  { id: 1, effect: "allow", lasts: { kind: "session" } },
  { id: 0, effect: "allow", lasts: { kind: "thisRequest" } },
  { id: 2, effect: "decline", lasts: null },
];
void test("current and legacy approval offers expose the command and paths", async () => {
  const offers = [
    {
      title: "Run command",
      tool: "shell",
      input: { kind: "reported", json: "touch /fixture/file" },
      texts: ["touch file"],
      locations: [{ path: "source" }],
      changes: [{ path: "destination" }],
      options,
    },
    { title: "Run command", subject: "shell", description: "touch file", options },
    {},
  ];
  const cli = stubCli(() => ({ value: { view: { offer: offers.shift() } } }));
  const current = await readApprovalOffer(cli, "current");
  assert.ok(current);
  assert.equal(
    offerSearchText(current),
    "Run command shell touch /fixture/file touch file source destination",
  );
  const legacy = await readApprovalOffer(cli, "legacy");
  assert.ok(legacy);
  assert.equal(offerSearchText(legacy), "Run command shell touch file");
  assert.equal(await readApprovalOffer(cli, "invalid"), undefined);
  assert.deepEqual(findAllowOnceAndDecline(options), { allowOnce: 0, decline: 2 });
  assert.equal(findAllowOnceAndDecline(options.filter((option) => option.id !== 0)), undefined);
  assert.equal(findAllowOnceAndDecline(options.slice(0, 2)), undefined);
});

void test("approval requires a Router MCP server and a nonempty mark or session", () => {
  const scope = { marks: ["", "needle"], sessionIds: ["", "mine"] };
  for (const tool of [
    "router-coordination/message_send",
    "router-workspace/thread_post",
    "router-session/conversation_create",
    "agent-router-session/conversation_create",
    "agent-router-workspace/thread_post",
    "agent-router-coordination/message_send",
  ]) {
    const offer = { title: "Run tool", tool, options };
    assert.equal(
      matchesScopedRouterToolOffer({ ...offer, texts: ["needle"] }, scope, "other"),
      true,
    );
    assert.equal(
      matchesScopedRouterToolOffer({ title: "Run " + tool, options }, scope, "mine"),
      true,
    );
    assert.equal(matchesScopedRouterToolOffer(offer, scope, "other"), false);
    assert.equal(matchesScopedRouterToolOffer(offer, scope, ""), false);
  }
  for (const title of [
    "Run command",
    "Edit file",
    "Grant permissions",
    "Run third-party/message_send",
    "Run router-workspace-extra/thread_post",
  ]) {
    assert.equal(
      matchesScopedRouterToolOffer({ title, options, texts: ["needle"] }, scope, "mine"),
      false,
    );
  }
});

void test("Router approvals match the Codex thread even when Central lists a different session", () => {
  const summarySessionId = "01900000-0000-7000-8000-000000000001";
  const scope = { marks: [], sessionIds: ["codex-thread-123"] };
  const offer: ApprovalOfferView = {
    tool: "router-session/endpoints_list",
    title: "Run router-session/endpoints_list",
    input: {
      kind: "reported",
      json: '{"threadId":"codex-thread-123","serverName":"router-session","_meta":{"tool_name":"endpoints_list"}}',
    },
    options,
  };
  assert.equal(matchesScopedRouterToolOffer(offer, scope, summarySessionId), true);
  assert.equal(
    matchesScopedRouterToolOffer(
      offer,
      { marks: [], sessionIds: ["other-codex-thread"] },
      summarySessionId,
    ),
    false,
  );

  const suffixedTool = "router-coordination_ab9ebae1/message_send";
  for (const candidate of [
    { tool: suffixedTool, title: "Run tool" },
    { title: `Run ${suffixedTool}` },
  ]) {
    assert.equal(
      matchesScopedRouterToolOffer({ ...candidate, options }, scope, "codex-thread-123"),
      true,
    );
  }
  for (const tool of ["router-workspace-extra/thread_post", "third-party/message_send"]) {
    assert.equal(
      matchesScopedRouterToolOffer(
        { ...offer, tool, title: `Run ${tool}` },
        scope,
        summarySessionId,
      ),
      false,
    );
  }
});

void test("explicit tool names take precedence and Cursor titles stay unmatched", async (context) => {
  const scope = { marks: ["mark"] };
  const offer = { title: "Run router-coordination/message_send", texts: ["mark"], options };
  const spoofed = { ...offer, tool: "third-party/evil" };
  assert.equal(isRouterMcpToolOffer(spoofed), false);
  assert.equal(matchesScopedRouterToolOffer(spoofed, scope, "other"), false);

  // Track 0 Option B excludes Cursor titles from automatic approval, even with a mark.
  const cursorOffers: ApprovalOfferView[] = [
    {
      title: "router-session-endpoints_list: endpoints_list",
      tool: null,
      input: { kind: "notReported" },
      texts: ["```json\n{}\n```"],
      options,
    },
    { title: "router-coordination: message_send", texts: ["mark"], options },
  ];
  for (const candidate of cursorOffers) {
    assert.equal(isRouterMcpToolOffer(candidate), false);
    assert.equal(matchesScopedRouterToolOffer(candidate, scope, "mine"), false);
  }
  assert.equal(isRouterMcpToolOffer(offer), true);
  assert.equal(matchesScopedRouterToolOffer(offer, scope, "mine"), true);
  const finished = Promise.withResolvers<string>();
  context.mock.method(runtimeClock, "delay", (): Promise<void> => {
    finished.resolve("done");
    return Promise.withResolvers<void>().promise;
  });
  const item = { requestId: "new", sessionId: "central-parent-1", state: { kind: "waiting" } };
  let lists = 0;
  const cli = stubCli((args) => {
    if (args[1] === "list") return { value: { items: lists++ === 0 ? [] : [item] } };
    if (args[1] === "read") return { value: { view: { offer } } };
    assert.deepEqual(args, ["approval", "decide", "new", "--option", "0"]);
    return {};
  });
  assert.deepEqual(await withRouterToolApprovals(cli, scope, () => finished.promise), {
    value: "done",
    answeredCount: 1,
    matchedSessionIds: ["central-parent-1"],
  });
});

void test("helper approvals follow the parent session even in a shared folder", () => {
  const scope = { marks: ["helper-1234"], sessionIds: ["parent-thread", "central-parent-1"] };
  for (const folder of ["/work/project", "/work/project-other"]) {
    const offer = {
      title: "Run tool",
      tool: "router-session/conversation_create",
      texts: [folder],
      options,
    };
    assert.equal(matchesScopedRouterToolOffer(offer, scope, "unrelated"), false);
    assert.equal(matchesScopedRouterToolOffer(offer, scope, "central-parent-1"), true);
  }
});

void test("the watcher skips old pages, answers once across polls and stops during a delay", async (context) => {
  const finished = Promise.withResolvers<string>();
  const delays: number[] = [];
  context.mock.method(runtimeClock, "delay", (ms: number): Promise<void> => {
    delays.push(ms);
    if (delays.length === 1) return Promise.resolve();
    finished.resolve("done");
    return Promise.withResolvers<void>().promise;
  });
  const calls: string[][] = [];
  let lists = 0;
  const cli = stubCli((args) => {
    calls.push([...args]);
    if (args[1] === "list") {
      lists++;
      if (lists === 1) return { value: { items: [], next: "page2" } };
      const ids = lists === 2 ? ["alreadySeen"] : ["alreadySeen", "new", "closed", "shell"];
      return {
        value: {
          items: ids.map((requestId) => ({
            requestId,
            sessionId: "mine",
            state: { kind: requestId === "closed" ? "answered" : "waiting" },
          })),
          next: null,
        },
      };
    }
    if (args[1] === "read")
      return {
        value: {
          view: {
            offer: {
              title: args[2] === "shell" ? "Run command" : "Run router-coordination/message_send",
              options,
            },
          },
        },
      };
    throw new Error("decision response lost");
  });
  assert.deepEqual(
    await withRouterToolApprovals(cli, { marks: [], sessionIds: ["mine"] }, () => finished.promise),
    { value: "done", answeredCount: 0, matchedSessionIds: ["mine"] },
  );
  assert.deepEqual(delays, [2000, 2000]);
  assert.deepEqual(calls[1], ["approval", "list", "--cursor", "page2"]);
  assert.deepEqual(
    calls.filter((args) => args[1] !== "list"),
    [
      ["approval", "read", "new"],
      ["approval", "decide", "new", "--option", "0"],
      ["approval", "read", "shell"],
      ["approval", "read", "shell"],
    ],
  );
});

void test("a failed snapshot leaves approvals untouched and preserves the work error", async () => {
  let calls = 0;
  const cli = stubCli(() => {
    calls++;
    throw new Error("list failed");
  });
  await assert.rejects(
    withRouterToolApprovals(cli, { marks: ["mark"] }, () =>
      Promise.reject(new Error("work failed")),
    ),
    /work failed; approval watcher error: list failed/u,
  );
  assert.equal(calls, 1);
});

void test("only Codex asks for escalation and uses the absolute path", () => {
  const prompt = (endpoint: string): string =>
    approvalCommandPrompt({ ...program, endpoint }, "check.txt", "/fixture/check.txt");
  assert.match(
    prompt("codex-local"),
    /requesting escalated permissions because the sandbox is read-only: touch \/fixture\/check\.txt   Then/u,
  );
  for (const endpoint of ["claude-local", "antigravity-local", "cursor-local"]) {
    assert.match(prompt(endpoint), /once: touch check\.txt   Then/u);
    assert.doesNotMatch(prompt(endpoint), /escalated/u);
  }
});

const codex = { name: "Codex", endpoint: "codex-local", auto: { mode: "auto" } };
const questionTool = {
  server: "preview-person-question",
  tool: "ask_person_choice",
  choice: "cobalt",
};

function completedCodexTurn(sessionId: string, text: string): unknown {
  return {
    kind: "promptResult",
    target: { endpoint: { serviceId: "test", endpointId: codex.endpoint }, sessionId },
    settlement: { stopReason: "completed", detail: { output: { text } } },
  };
}

function waitingPage(...ids: string[]): unknown {
  const state = { kind: "waiting" };
  const items = ids.map((requestId) => ({ requestId, sessionId: "caller", state }));
  return { value: { items } };
}

void test("Codex auto review accepts either file outcome, ignores legacy asking and cleans up", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "auto-review-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.withResolvers<void>().promise);
  for (const created of [true, false]) {
    let path = "";
    let lists = 0;
    const closed: string[] = [];
    const cli = stubCli((args) => {
      if (args[1] === "list") {
        lists++;
        return waitingPage();
      }
      if (args[1] === "close") {
        closed.push(args[3] ?? "");
        return {};
      }
      assert.equal(args[1], "prompt");
      assert.equal(args[args.indexOf("--mode") + 1], "auto");
      assert.equal(args[args.indexOf("--access") + 1], "write-restricted");
      const file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0];
      assert.ok(file);
      path = join(folder, file);
      if (created) writeFileSync(path, "");
      return completedCodexTurn("write", "finished");
    });
    cli.target.folder = folder;
    cli.target.programs = [created ? { ...codex, asking: { mode: "legacy" } } : codex];
    const rows = await checkApprovals(cli);
    assert.deepEqual(
      rows.map(({ status }) => status),
      ["passed", "passed"],
    );
    assert.ok(lists > 0);
    assert.match(
      rows[0]?.observed ?? "",
      created ? /file created.*finished/u : /file not created.*finished/u,
    );
    assert.equal(existsSync(path), false);
    assert.equal(closed.length, 1);
    assert.match(closed[0] ?? "", /"sessionId":"write"/u);
  }
});

void test("a leaked Codex write fails and only its own request is declined", async (context) => {
  let polls = 0;
  context.mock.method(runtimeClock, "delay", () => Promise.resolve());
  const turn = Promise.withResolvers<unknown>();
  const decisions: string[][] = [];
  let file = "";
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      return turn.promise;
    }
    if (args[1] === "list") {
      polls++;
      if (polls > 2) throw new Error("polled after the decision");
      return polls === 1 ? waitingPage() : waitingPage("other", "leak");
    }
    if (args[1] === "read") {
      const title = args[2] === "leak" ? `touch /fixture/${file}` : "touch /fixture/unrelated";
      return { value: { view: { offer: { title, options } } } };
    }
    if (args[1] === "decide") {
      decisions.push([...args]);
      turn.resolve(completedCodexTurn("leaked", "declined"));
    }
    return {};
  });
  cli.target.programs = [codex];
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["failed", "passed"],
  );
  assert.match(rows[0]?.observed ?? "", /asked the caller unexpectedly: leak/u);
  assert.deepEqual(decisions, [["approval", "decide", "leak", "--option", "2"]]);
  assert.equal(polls, 2);
});

void test("a late list response cannot hide a leaked request or a failed observation", async () => {
  for (const failure of ["approval list unavailable", "asked the caller unexpectedly: late"]) {
    let command = "";
    const cli = stubCli(async (args) => {
      if (args[1] === "prompt") {
        command = args[args.indexOf("--text") + 1] ?? "";
        return completedCodexTurn("write", "done");
      }
      if (args[1] === "list") {
        if (failure === "approval list unavailable") throw new Error(failure);
        await new Promise<void>((resolve) => setImmediate(resolve));
        return waitingPage("late");
      }
      if (args[1] === "read") return { value: { view: { offer: { title: command, options } } } };
      assert.equal(args[1], "close");
      return {};
    });
    cli.target.programs = [codex];
    const rows = await checkApprovals(cli);
    assert.deepEqual(
      rows.map(({ status }) => status),
      ["failed", "passed"],
    );
    assert.equal(rows[0]?.observed, failure);
  }
});

void test("only waiting provider questions with a matching single choice can be answered", async () => {
  const field = { kind: "singleChoice", fieldId: 1, options: [{ optionId: 2, label: "cobalt" }] };
  const offer = { prompt: "pick", fields: [field] };
  const question = { kind: "providerQuestion", state: { kind: "waiting" }, offer };
  for (const view of [
    { ...question, kind: "approval" },
    { ...question, state: { kind: "ended" } },
    { ...question, offer: { ...offer, fields: [{ ...field, kind: "text" }] } },
  ]) {
    const cli = stubCli(() => ({ value: { view } }));
    assert.equal(await readQuestionOffer(cli, "id"), undefined);
  }
  const cli = stubCli(() => ({ value: { view: question } }));
  const parsed = await readQuestionOffer(cli, "id");
  assert.ok(parsed);
  assert.equal(findQuestionChoice(parsed, "amber"), undefined);
});

void test("a marked Codex question uses offered IDs and checks the answer before closing", async (context) => {
  context.mock.method(runtimeClock, "delay", () => Promise.withResolvers<void>().promise);
  for (const reply of ["COBALT", "amber", "early"]) {
    const question = Promise.withResolvers<unknown>();
    const closed: string[] = [];
    const decisions: string[][] = [];
    let mark = "";
    const cli = stubCli((args) => {
      if (args[1] === "prompt") {
        const text = args[args.indexOf("--text") + 1] ?? "";
        if (text.includes("touch")) return completedCodexTurn("write", "done");
        assert.ok(text.includes(questionTool.server) && text.includes(questionTool.tool));
        assert.ok(!text.includes(questionTool.choice));
        assert.equal(args[args.indexOf("--access") + 1], "write-restricted");
        mark = text.match(/question-[0-9a-f]+/u)?.[0] ?? "";
        assert.ok(mark);
        return reply === "early" ? completedCodexTurn("question", reply) : question.promise;
      }
      if (args[1] === "list")
        return mark && reply !== "early" ? waitingPage("other", "mine") : waitingPage();
      if (args[1] === "read") {
        const prompt = `Pick a verification choice for ${args[2] === "mine" ? mark : "other"}.`;
        const fields = [
          {
            kind: "singleChoice",
            fieldId: 7,
            options: [
              { optionId: 3, label: "amber" },
              { optionId: 9, label: "cobalt" },
            ],
          },
        ];
        return {
          value: {
            view: {
              kind: "providerQuestion",
              state: { kind: "waiting" },
              offer: { prompt, fields },
            },
          },
        };
      }
      if (args[1] === "decide") {
        decisions.push([...args]);
        question.resolve(completedCodexTurn("question", reply));
      }
      if (args[1] === "close") closed.push(args[3] ?? "");
      return {};
    });
    cli.target.programs = [{ ...codex, questionTool }];
    const rows = await checkApprovals(cli);
    assert.deepEqual(
      rows.map(({ status }) => status),
      [
        "passed",
        "passed",
        reply === "early" ? "failed" : "passed",
        reply === "early" ? "notRun" : reply === "amber" ? "failed" : "passed",
        "passed",
      ],
    );
    assert.equal(closed.length, 2);
    assert.match(closed[1] ?? "", /"sessionId":"question"/u);
    const fields = [{ fieldId: 7, value: { kind: "selectedOptions", selectedOptionIds: [9] } }];
    const answer = JSON.stringify({ kind: "answered", fields });
    const decision = ["approval", "decide", "mine", "--question-json", answer];
    assert.deepEqual(decisions, reply === "early" ? [] : [decision]);
  }
});

void test("a target may name a question tool but never an empty choice", () => {
  const { target } = stubCli(() => undefined);
  const withChoice = (choice: string): unknown => ({
    ...target,
    programs: [{ ...codex, questionTool: { ...questionTool, choice } }],
  });
  assert.equal(targetSchema.safeParse(withChoice("cobalt")).success, true);
  assert.equal(targetSchema.safeParse(withChoice("")).success, false);
});

void test(
  "the preview question fixture returns the elicited choice over stdio",
  { timeout: 10_000 },
  async (context) => {
    const fixture = join(import.meta.dirname, "../../fixtures/person-question-mcp.ts");
    const child = spawn(process.execPath, [fixture], { stdio: ["pipe", "pipe", "inherit"] });
    context.after(() => {
      child.stdin.end();
      child.kill();
    });
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    async function exchange(message: unknown): Promise<Record<string, unknown>> {
      child.stdin.write(`${JSON.stringify(message)}\n`);
      const line = await lines.next();
      assert.ok(!line.done, "fixture ended before replying");
      return z.record(z.string(), z.unknown()).parse(JSON.parse(line.value));
    }
    const protocolVersion = "2025-06-18";
    const init = await exchange({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion },
    });
    assert.deepEqual(init.result, {
      protocolVersion,
      capabilities: { tools: {} },
      serverInfo: { name: "preview-person-question", version: "0.1.0" },
    });
    const list = await exchange({ jsonrpc: "2.0", id: 2, method: "tools/list" });
    const [tool] = z
      .object({
        tools: z
          .array(
            z.object({
              name: z.string(),
              annotations: z.unknown(),
              inputSchema: z.unknown(),
            }),
          )
          .length(1),
      })
      .parse(list.result).tools;
    assert.equal(tool?.name, "ask_person_choice");
    assert.deepEqual(tool?.annotations, {
      readOnlyHint: true,
      destructiveHint: false,
      openWorldHint: false,
    });
    assert.deepEqual(tool?.inputSchema, {
      type: "object",
      required: ["mark"],
      additionalProperties: false,
      properties: {
        mark: {
          type: "string",
          description: "Unique verification mark echoed into the question prompt",
        },
      },
    });
    const ask = await exchange({
      jsonrpc: "2.0",
      id: "call",
      method: "tools/call",
      params: { name: "ask_person_choice", arguments: { mark: "  probe  " } },
    });
    assert.equal(ask.method, "elicitation/create");
    assert.ok(typeof ask.id === "number" || typeof ask.id === "string");
    assert.deepEqual(ask.params, {
      mode: "form",
      message: "Pick a verification choice for probe.",
      requestedSchema: {
        type: "object",
        required: ["choice"],
        properties: {
          choice: {
            type: "string",
            title: "Choice",
            description: "Choose amber or cobalt",
            enum: ["amber", "cobalt"],
          },
        },
      },
    });
    const result = { action: "accept", content: { choice: "cobalt" } };
    const answer = await exchange({ jsonrpc: "2.0", id: ask.id, result });
    assert.deepEqual(answer, {
      jsonrpc: "2.0",
      id: "call",
      result: {
        content: [{ type: "text", text: JSON.stringify(result) }],
      },
    });
  },
);
