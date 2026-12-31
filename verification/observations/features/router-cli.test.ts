import assert from "node:assert/strict";
import { test } from "node:test";
import { lastJsonLine, reasonsIn, refusalFrom } from "./router-cli.ts";
import { findSession } from "./session-work.ts";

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
