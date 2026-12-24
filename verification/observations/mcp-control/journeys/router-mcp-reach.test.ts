// Which event histories show that the Router's MCP servers reached the agent, and which only look
// like it. The epoch stands for a value the agent can learn only from the Router's tool.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { NumberedEvent } from "../observations/observation-ledger.ts";
import { decideRouterMcpReach } from "./router-mcp-reach.ts";

type Event = NumberedEvent["event"];
const EPOCH = "22222222-2222-4222-8222-222222222222";
const started = (turnId = "turn-1"): Event => ({
  kind: "turnStarted",
  turnId,
  inputId: `input-${turnId}`,
});
const ended = (turnId = "turn-1"): Event => ({
  kind: "turnEnded",
  turnId,
  outcome: { kind: "ended", stop_reason: "endTurn", local_cause: null },
});
const tool = (text: string, status = "completed", toolKind = "execute"): Event => ({
  kind: "itemUpdated",
  item: { itemId: text, kind: { kind: "toolCall", tool_kind: toolKind, status }, text },
});
const says = (text: string): Event => ({
  kind: "itemUpdated",
  item: { itemId: "answer", kind: { kind: "agentMessage" }, text },
});
const decide = (events: readonly Event[]) =>
  decideRouterMcpReach(
    events.map((event, index) => ({ sequence: BigInt(index + 1), event })),
    EPOCH,
  );
const call = tool("Run mcp_router-session_endpoints_list");

for (const title of ["Run mcp_router-session_endpoints_list", "MCP Tool endpoints_list"])
  test(`a completed call titled "${title}" and the epoch in the answer is reached`, () => {
    assert.equal(decide([started(), tool(title), says(EPOCH), ended()]).kind, "reached");
  });
for (const [label, events, kind, reason] of [
  ["the epoch without a call", [started(), says(EPOCH), ended()], "failed", /completed no/],
  [
    "a call that failed",
    [started(), tool("endpoints_list", "failed"), says(EPOCH), ended()],
    "failed",
    /completed no/,
  ],
  [
    "a call without the epoch",
    [started(), call, says("done"), ended()],
    "failed",
    /not this Host's service epoch/,
  ],
  [
    "another Host's epoch",
    [started(), call, says("33333333-3333-4333-8333-333333333333"), ended()],
    "failed",
    /not this Host's service epoch/,
  ],
  [
    "a shell command beside the call",
    [started(), tool("cat service.json"), call, says(EPOCH), ended()],
    "inconclusive",
    /kind execute/,
  ],
  [
    "a file read beside the call",
    [started(), tool("service.json", "completed", "read"), call, says(EPOCH), ended()],
    "inconclusive",
    /kind read/,
  ],
  [
    "an approval request",
    [started(), { kind: "interactionRequested", interaction: {} }, call, says(EPOCH), ended()],
    "inconclusive",
    /approval/,
  ],
  [
    "a second turn",
    [started(), call, says(EPOCH), ended(), started("turn-2"), ended("turn-2")],
    "failed",
    /2 turns ran/,
  ],
] as const)
  test(`the Router's MCP servers are not shown to be reached by ${label}`, () => {
    const verdict = decide(events as readonly Event[]);
    assert.equal(verdict.kind, kind);
    assert.match("reason" in verdict ? verdict.reason : "", reason);
  });
