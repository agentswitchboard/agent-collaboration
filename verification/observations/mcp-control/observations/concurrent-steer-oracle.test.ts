// The recorded agy steer (second prompt during `sleep 8`, first reply 2 ms later, tool completed
// 7 s after that), written as the events and frames the Router and the ACP gate report. Each
// other test changes one fact into a wrong behaviour. No agent runs here.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { WireEntry } from "../../providers/acp/session-control-stdio-gate.ts";
import {
  decideConcurrentSteer,
  type ConcurrentSteer,
  type ConcurrentSteerVerdict,
} from "./concurrent-steer-oracle.ts";
import type { NumberedEvent } from "./observation-ledger.ts";

const STEER: ConcurrentSteer = {
  sessionId: "antigravity-session",
  originalToken: "original-token",
  steerToken: "steer-token",
  command: "sleep 8",
  originalMarkers: ["ORIG-01", "ORIG-02", "ORIG-03"],
  steerMarker: "STEER-7Q",
};
type Event = NumberedEvent["event"];

const started: Event = { kind: "turnStarted", turnId: "turn-1", inputId: "input-1" };
const accepted: Event = { kind: "inputAccepted", turnId: "turn-1", inputId: "input-2" };
const tool = (status: string): Event => ({
  kind: "itemUpdated",
  item: {
    itemId: "tool-1",
    kind: { kind: "toolCall", tool_kind: "execute", status },
    text: "sleep 8",
  },
});
const says = (text: string): Event => ({
  kind: "itemUpdated",
  item: { itemId: "answer", kind: { kind: "agentMessage" }, text },
});
const ended = (turnId = "turn-1"): Event => ({
  kind: "turnEnded",
  turnId,
  outcome: { kind: "ended", stop_reason: "endTurn", local_cause: null },
});
const WHOLE = "ORIG-01\nORIG-02\nORIG-03\n";
const JOINED: readonly Event[] = [
  started,
  tool("pending"),
  tool("inProgress"),
  accepted,
  tool("completed"),
  says(WHOLE),
  says(`${WHOLE}STEER-7Q`),
  ended(),
];

type Step = readonly ["to" | "from", string, string | number, string?];
const PROMPTS: readonly Step[] = [
  ["to", "session/prompt", 5, "original-token"],
  ["to", "session/prompt", 6, "steer-token"],
  ["from", "session/prompt", 5],
  ["from", "session/prompt", 6],
];
const wire = (steps: readonly Step[]): WireEntry[] =>
  steps.map(([side, method, id, text], sequence) => ({
    connection: "agy",
    sequence,
    monotonicMs: sequence,
    direction: side === "to" ? "hostToAgent" : "agentToHost",
    disposition: "forwarded",
    method,
    sessionId: STEER.sessionId,
    frame: {
      jsonrpc: "2.0",
      id,
      ...(side === "to"
        ? { method, params: { prompt: [{ text }] } }
        : { result: { stopReason: "end_turn" } }),
    },
  }));

function decide(events: readonly Event[], steps = PROMPTS): ConcurrentSteerVerdict {
  return decideConcurrentSteer(
    STEER,
    events.map((event, index) => ({ sequence: BigInt(index + 1), event })),
    wire(steps),
  );
}

test("one turn that finishes its tool, its whole answer and then the steer has joined it", () => {
  assert.deepEqual(decide(JOINED), {
    kind: "joined",
    turnId: "turn-1",
    acceptedAt: 4n,
    toolCompletedAt: 5n,
    firstRequestAnsweredEarly: true,
  });
});

test("an agent that answers the first request last still joined the same turn", () => {
  const [original, steer, firstReply, steerReply] = PROMPTS;
  assert.ok(original && steer && firstReply && steerReply);
  const verdict = decide(JOINED, [original, steer, steerReply, firstReply]);
  assert.equal(verdict.kind === "joined" && verdict.firstRequestAnsweredEarly, false);
});

for (const [wrong, kind, reason, events, steps] of [
  [
    "the early end_turn believed: the turn ends while the tool still runs",
    "failed",
    /ended before its tool call finished/,
    [started, tool("inProgress"), accepted, ended()],
  ],
  [
    "the early end_turn believed: the rest arrives in a second turn",
    "failed",
    /2 turns ran/,
    [
      started,
      tool("inProgress"),
      accepted,
      ended(),
      { kind: "turnStarted", turnId: "turn-2", inputId: "input-2" },
      tool("completed"),
      says(`${WHOLE}STEER-7Q`),
      ended("turn-2"),
    ],
  ],
  [
    "an original answer cut short by the steer",
    "failed",
    /missing ORIG-03/,
    [
      started,
      tool("inProgress"),
      accepted,
      tool("completed"),
      says("ORIG-01\nORIG-02\nSTEER-7Q"),
      ended(),
    ],
  ],
  [
    "an original answer replaced by the steer",
    "failed",
    /missing ORIG-01/,
    [started, tool("inProgress"), accepted, tool("completed"), says("STEER-7Q"), ended()],
  ],
  [
    "a steer that changed nothing",
    "failed",
    /no effect/,
    [started, tool("inProgress"), accepted, tool("completed"), says(WHOLE), ended()],
  ],
  [
    "a steer answered in the middle of the original answer",
    "failed",
    /before the original answer was complete/,
    [
      started,
      tool("inProgress"),
      accepted,
      tool("completed"),
      says("ORIG-01\nSTEER-7Q\nORIG-02\nORIG-03"),
      ended(),
    ],
  ],
  [
    "a tool interrupted by the steer",
    "failed",
    /cut short/,
    [started, tool("inProgress"), accepted, tool("failed"), says(`${WHOLE}STEER-7Q`), ended()],
  ],
  [
    "a steer the turn never accepted",
    "failed",
    /accepted 0 steers/,
    JOINED.filter((event) => event !== accepted),
  ],
  [
    "a turn cancelled instead of steered",
    "failed",
    /cancelled the running turn/,
    JOINED,
    [...PROMPTS, ["to", "session/cancel", 7]],
  ],
  [
    "the steering extension the agent does not offer",
    "failed",
    /does not offer/,
    JOINED,
    [...PROMPTS, ["to", "_session/steering", 7]],
  ],
  [
    "a steer that never reached the agent",
    "failed",
    /1 prompts reached the agent/,
    JOINED,
    PROMPTS.filter(([, , id]) => id === 5),
  ],
  [
    "a steer sent twice",
    "failed",
    /3 prompts reached the agent/,
    JOINED,
    [...PROMPTS, ["to", "session/prompt", 7, "steer-token"]],
  ],
  [
    "a steer held back until the original was answered",
    "failed",
    /already been answered/,
    JOINED,
    [PROMPTS[0], PROMPTS[2], PROMPTS[1], PROMPTS[3]].filter((step) => step !== undefined),
  ],
  [
    "a steer that came too late to prove anything",
    "inconclusive",
    /after the tool had finished/,
    [started, tool("inProgress"), tool("completed"), accepted, says(`${WHOLE}STEER-7Q`), ended()],
  ],
  [
    "an agent that waited for an approval",
    "inconclusive",
    /asked for an approval/,
    [
      started,
      tool("pending"),
      { kind: "interactionRequested", interaction: {} },
      ...JOINED.slice(3),
    ],
  ],
] as const satisfies readonly (readonly [
  string,
  ConcurrentSteerVerdict["kind"],
  RegExp,
  readonly Event[],
  (readonly Step[])?,
])[]) {
  test(`does not accept ${wrong}`, () => {
    const verdict = decide(events, steps);
    assert.equal(verdict.kind, kind);
    assert.match("reason" in verdict ? verdict.reason : "", reason);
  });
}
