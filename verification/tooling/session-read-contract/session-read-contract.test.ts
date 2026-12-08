// The generated session read contract types, checked from TypeScript: `tsc` proves the
// hand-written examples below have the generated types and that the shapes the contract
// forbids do not; the runtime tests prove the same examples equal what the Rust types publish.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type {
  FollowEnd,
  InspectResponse,
  SearchResponse,
  SessionReadAddress,
} from "../../../crates/switchboard-session-payloads/contracts/session-read-contract.ts";

const contracts = new URL(
  "../../../crates/switchboard-session-payloads/contracts/",
  import.meta.url,
);

type PublishedExamples = { revision: string; examples: Array<{ name: string; value: unknown }> };

function publishedExample(root: string, name: string): unknown {
  const file = JSON.parse(
    readFileSync(new URL(`${root}.fixtures.json`, contracts), "utf8"),
  ) as PublishedExamples;
  const example = file.examples.find((row) => row.name === name);
  assert.ok(example, `${root}: no published example named ${name}`);
  return example.value;
}

const address = {
  machineId: "01890f2e-7b4c-7cc0-98c4-000000000001",
  sessionId: "native/thread",
  attachmentGeneration: 2,
} satisfies SessionReadAddress;

// Required example (a): an authorized follow end with no position offered.
const endedWithoutPosition = {
  kind: "ended",
  ending: { kind: "success", address },
  lastPosition: null,
} satisfies FollowEnd;

// Required example (b): a refusal cannot carry a position, in TypeScript as in Rust.
const refusedWithPosition: FollowEnd = {
  kind: "refused",
  // @ts-expect-error a refused follow end has no field that could name a position
  lastPosition: {
    kind: "savedHistory",
    historyId: "01890f2e-7b4c-7cc0-98c4-000000000004",
    event: "42",
  },
};

// Required example (c): an availability failure before any session lookup names the machine.
const preTargetUnavailable = {
  kind: "preTargetEnding",
  ending: {
    kind: "unavailable",
    machineId: "01890f2e-7b4c-7cc0-98c4-000000000001",
    reason: "authorityUnavailable",
  },
} satisfies InspectResponse;

// Required example (d): a machine-wide search ending carries the machine, never a session.
const searchUnavailable = {
  kind: "ending",
  ending: {
    kind: "unavailable",
    machineId: "01890f2e-7b4c-7cc0-98c4-000000000001",
    reason: "recovering",
  },
} satisfies SearchResponse;

const searchEndingWithAddress: SearchResponse = {
  kind: "ending",
  // @ts-expect-error a machine-wide ending has no session address
  ending: { kind: "success", address },
};

const replyWithPrompt: InspectResponse = {
  kind: "ok",
  address,
  // @ts-expect-error no waiting prompt is published in this contract revision
  waitingPrompts: [{}],
  body: {
    readiness: {
      kind: "savedNotLoaded",
      historyId: "01890f2e-7b4c-7cc0-98c4-000000000004",
      savedHead: "1",
    },
  },
};

test("the hand-typed examples equal the examples the Rust types publish", () => {
  assert.deepStrictEqual(
    endedWithoutPosition,
    publishedExample("FollowEnd", "ended-success-without-position"),
  );
  assert.deepStrictEqual(
    preTargetUnavailable,
    publishedExample("InspectResponse", "pre-target-unavailable"),
  );
  assert.deepStrictEqual(
    searchUnavailable,
    publishedExample("SearchResponse", "machine-unavailable"),
  );
});

test("the forbidden shapes are the refusals the Rust types publish", () => {
  const negatives = JSON.parse(
    readFileSync(new URL("FollowEnd.negatives.json", contracts), "utf8"),
  ) as { examples: Array<{ name: string; input: unknown }> };
  const refused = negatives.examples.find((row) => row.name === "refused-with-last-position");
  assert.ok(refused);
  assert.deepStrictEqual(
    Object.keys(refusedWithPosition).sort(),
    Object.keys(refused.input as object).sort(),
  );
  assert.ok("ending" in searchEndingWithAddress && "address" in searchEndingWithAddress.ending);
  assert.ok("waitingPrompts" in replyWithPrompt && replyWithPrompt.waitingPrompts.length === 1);
});

test("a position above 2^53 reads in JavaScript as the exact number Rust wrote", () => {
  const position = publishedExample(
    "FollowEnd",
    "ended-cancelled-in-memory-position-above-2-53",
  ) as { lastPosition: { event: unknown } };
  assert.equal(typeof position.lastPosition.event, "string");
  assert.equal(BigInt(position.lastPosition.event as string), 9007199254740993n);
  // As a JSON number the same value would have been rounded.
  assert.notEqual(BigInt(Number(position.lastPosition.event)), 9007199254740993n);
});
