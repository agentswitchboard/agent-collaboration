// The four Antigravity journeys, run whole against a scripted Router and agent: once behaving,
// and once for each wrong behaviour they exist to notice. No Host, agent or model runs here.
import assert from "node:assert/strict";
import { test } from "node:test";
import { ProviderStoreReadback } from "../evidence/role-readback.ts";
import { runCases } from "../run.ts";
import {
  withScriptedHosts,
  type RouterFault,
  type ScriptedHost,
} from "../test-support/concurrent-steer-stand-in.ts";
import { StreamingMcpClient } from "../transport/streaming-mcp-client.ts";
import type { CaseVerdict } from "./journey-cases.ts";

async function run(host: ScriptedHost): Promise<CaseVerdict> {
  const store = new ProviderStoreReadback(host.store);
  try {
    const [result] = await runCases(
      host.plan,
      {
        client: new StreamingMcpClient(host.url),
        evidence: host.plan.evidence,
        deadline: Date.parse(host.plan.deadline),
      },
      store,
    );
    if (result === undefined) throw new Error("the journey returned no result");
    return result.verdict;
  } finally {
    store.close();
  }
}

const prompts = (host: ScriptedHost): number =>
  host.calls.filter((name) => name === "conversation_prompt").length;
const reason = (verdict: CaseVerdict): string => ("reason" in verdict ? verdict.reason : "");

async function single(
  name: string,
  fault: RouterFault,
  check: (verdict: CaseVerdict, host: ScriptedHost) => void,
): Promise<void> {
  await withScriptedHosts(fault, async (start) => {
    const host = await start("single", name);
    check(await run(host), host);
  });
}

async function reload(
  fault: RouterFault,
  check: (verdict: CaseVerdict, reopened: ScriptedHost) => void,
): Promise<void> {
  await withScriptedHosts(fault, async (start) => {
    const seeded = await run(await start("seed", "settingsReload"));
    assert.equal(seeded.kind, "prepared", reason(seeded));
    const reopened = await start("reopen", "settingsReload");
    check(await run(reopened), reopened);
  });
}

test("a reload that puts the saved model and effort back is observed, with no caller setting", async () => {
  await reload("none", (verdict, host) => {
    assert.equal(verdict.kind, "observed", reason(verdict));
    assert.equal(prompts(host), 1);
    assert.equal(
      host.calls.some((name) => name.startsWith("conversation_settings_")),
      false,
    );
  });
});
for (const [fault, expected] of [
  ["nothingReapplied", /no model setter/],
  ["effortNotReapplied", /no thought_level setter/],
] as const)
  test(`a reload fails and sends no prompt when the Router does this: ${fault}`, async () => {
    await reload(fault, (verdict, host) => {
      assert.equal(verdict.kind, "failed");
      assert.match(reason(verdict), expected);
      assert.equal(prompts(host), 0);
    });
  });

test("a steer into a running turn is observed only as one whole turn", async () => {
  await single("concurrentSteer", "none", (verdict, host) => {
    assert.equal(verdict.kind, "observed", reason(verdict));
    assert.equal(prompts(host), 2);
  });
});
for (const [fault, kind, expected, sent] of [
  ["earlyEndBelieved", "failed", /ended before its tool call finished/, 2],
  ["answerCutShort", "failed", /missing ORIGINAL-[0-9A-F]+-05/, 2],
  ["approvalNeeded", "inconclusive", /asked for an approval/, 1],
] as const)
  test(`a steer into a running turn does not pass: ${fault}`, async () => {
    await single("concurrentSteer", fault, (verdict, host) => {
      assert.equal(verdict.kind, kind);
      assert.match(reason(verdict), expected);
      assert.equal(prompts(host), sent);
    });
  });

test("a steer into an idle Session is refused with its reason and nothing is sent", async () => {
  await single("idleSteer", "none", (verdict) =>
    assert.equal(verdict.kind, "observed", reason(verdict)),
  );
});
for (const [fault, expected] of [
  ["idleSteerSentAsPrompt", /sent session\/prompt/],
  ["idleSteerSentLater", /sent session\/prompt/],
  ["idleSteerWithoutNextMoves", /refusal does not name/],
] as const)
  test(`a steer into an idle Session does not pass: ${fault}`, async () => {
    await single("idleSteer", fault, (verdict) => {
      assert.equal(verdict.kind, "failed");
      assert.match(reason(verdict), expected);
    });
  });

test("an agent that returns the Host's epoch was reached by the Router's MCP servers", async () => {
  await single("routerMcpReach", "none", (verdict) =>
    assert.equal(verdict.kind, "observed", reason(verdict)),
  );
});
test("an agent that cannot return the Host's epoch was not shown to be reached", async () => {
  await single("routerMcpReach", "epochNotReturned", (verdict) => {
    assert.equal(verdict.kind, "failed");
    assert.match(reason(verdict), /not this Host's service epoch/);
  });
});
test("an agent without HTTP MCP is never prompted, because this Host has no other form", async () => {
  await single("routerMcpReach", "noHttpMcp", (verdict, host) => {
    assert.equal(verdict.kind, "inconclusive");
    assert.deepEqual(host.calls, []);
  });
});
