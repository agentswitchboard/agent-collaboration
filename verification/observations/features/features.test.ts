import assert from "node:assert/strict";
import { test } from "node:test";
import { findString } from "./board.ts";
import { CheckList, renderReport, reportPassed, type CheckRow } from "./report.ts";
import { lastJsonLine, reasonsIn, refusalFrom } from "./router-cli.ts";
import {
  findSession,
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

void test("a refusal says every reason the Router gave, and names the session it left behind", () => {
  const session = { endpoint: { serviceId: "s", endpointId: "codex-local" }, sessionId: "1" };
  const stdout = [
    JSON.stringify({ kind: "started", operationId: "x" }),
    JSON.stringify({
      error: {
        kind: "afterCreate",
        target: session,
        message: "created",
        source: { message: "why" },
      },
    }),
  ].join("\n");
  const refusal = refusalFrom(stdout, "");
  assert.equal(refusal.message, "created; why");
  assert.deepEqual(findSession(refusal.answer), session);
  assert.equal(refusalFrom("", "no socket").message, "no socket");
  assert.equal(refusalFrom("", "").message, "the command failed without a word");
  assert.deepEqual(reasonsIn({ a: { reason: "one" }, b: [{ message: "two" }] }), ["one", "two"]);
  assert.equal(lastJsonLine("words only"), undefined);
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
