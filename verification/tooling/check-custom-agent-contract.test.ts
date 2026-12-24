import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { checkCustomAgentContract } from "./check-custom-agent-contract.ts";

const router = "a".repeat(40);
const gateway = "b".repeat(40);
const switchboard = "c".repeat(40);
const pin = "d".repeat(40);
const commits = {
  router,
  gateway,
  switchboard,
  gatewayDir: "gateway",
  switchboardDir: "switchboard",
};
const source =
  "git+https://github.com/agent-collaboration/agent-collaboration?rev=" + pin + "#" + pin;
const lock = ["central-link-protocol", "fleet-identity-protocol"]
  .map((name) => '[[package]]\nname="' + name + '"\nsource="' + source + '"\n')
  .join("");
const types =
  "export type AgentProgram = { custom: { id: string; name: string } } | HarnessKind;\nexport type PersonSessionSummary = { agentProgram: AgentProgram, };";
const vector = JSON.stringify({
  kind: "centralCallReply",
  result: {
    kind: "answered",
    reply: {
      call: "listPersonSessions",
      envelope: {
        body: {
          sessions: [
            { agentProgram: { custom: { id: "my-agent", name: "My agent" } } },
            { agentProgram: "claude" },
          ],
        },
      },
    },
  },
});

test("checks both running revisions and follows the gateway lock to its Router contract", () => {
  const seen = new Set<string>();
  const result = checkCustomAgentContract(commits, (_directory, revision, path) => {
    seen.add(revision);
    if (path === "Cargo.lock") return lock;
    if (path.endsWith(".json")) return vector;
    return types;
  });
  assert.equal(result, pin);
  assert.deepEqual(seen, new Set([gateway, router, switchboard, pin]));
});

test("refuses unknown or moving revisions before reading client files", () => {
  for (const key of ["router", "gateway", "switchboard"]) {
    for (const bad of ["", "HEAD", "unknown", "abcdef0", "0".repeat(40)]) {
      assert.throws(
        () =>
          checkCustomAgentContract({ ...commits, [key]: bad }, () => {
            throw Error("unexpected read");
          }),
        /commit/,
      );
    }
  }
});

test("rejects stale clients, missing pins, closed program lists and incomplete vectors", () => {
  for (const broken of ["web", "gateway", "missing", "closed", "vector"]) {
    assert.throws(
      () =>
        checkCustomAgentContract(commits, (_dir, rev, path) => {
          if (path === "Cargo.lock") return broken === "missing" ? "package=[]" : lock;
          if (path.endsWith(".json")) return broken === "vector" ? "{}" : vector;
          if (
            broken === "closed" ||
            (broken === "web" && rev === switchboard) ||
            (broken === "gateway" && rev === pin)
          )
            return 'export type HarnessKind = "claude";';
          return types;
        }),
      /contract|pin|sessions|Invalid|expected/i,
    );
  }
});

test("the generated Router session list and phased types satisfy the deploy gate", () => {
  const exported = (path: string): string =>
    readFileSync(
      new URL("../../crates/central-link-protocol/contracts/" + path, import.meta.url),
      "utf8",
    );
  const contract = exported("central-person-link.ts");
  const reply = exported("person-session-list-reply.json");
  const read = (_dir: string, _revision: string, path: string): string =>
    path === "Cargo.lock" ? lock : path.endsWith(".json") ? reply : contract;
  assert.equal(checkCustomAgentContract(commits, read), pin);
});

test("unrelated calls may differ but every client needs the custom payload and session field", () => {
  for (const client of [pin, switchboard]) {
    const check = (clientTypes: string): string =>
      checkCustomAgentContract(commits, (_dir, revision, path) => {
        if (path === "Cargo.lock") return lock;
        if (path.endsWith(".json")) return vector;
        return revision === client
          ? clientTypes
          : types + "\nexport type UnrelatedCall = { added: string };";
      });
    assert.equal(check(types), pin);
    for (const broken of [
      types.replace("custom:", "renamed:"),
      types.replace("name: string", "title: string"),
      types.replace("agentProgram: AgentProgram", "agentProgram: HarnessKind"),
      types.replace("id: string", "id: number"),
    ])
      assert.throws(() => check(broken), /contract/);
  }
});
