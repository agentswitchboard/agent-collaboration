import assert from "node:assert/strict";
import { test } from "node:test";
import { steerInitializeParams } from "./held-turn-controls.ts";

test("ACP steer initialization keeps the parent SessionRef inside its session tag", () => {
  const session = {
    endpoint: { serviceId: "019f0000-0000-7000-8000-000000000101", endpointId: "cursor-local" },
    sessionId: "route-a-parent",
  };
  assert.deepEqual(steerInitializeParams({ kind: "session", session }), {
    protocolVersion: 1,
    clientCapabilities: {},
    _meta: {
      router: { actor: { kind: "session", session } },
      sessionProfile: { version: 1, elements: [] },
    },
  });
});

test("ACP steer initialization omits the human lookup source from the tagged identity", () => {
  const params = steerInitializeParams({ kind: "human", humanId: "owner", source: "ownerLookup" });
  assert.deepEqual(params, {
    protocolVersion: 1,
    clientCapabilities: {},
    _meta: {
      router: { actor: { kind: "human", humanId: "owner" } },
      sessionProfile: { version: 1, elements: [] },
    },
  });
});
