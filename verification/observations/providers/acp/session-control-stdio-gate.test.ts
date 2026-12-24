import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, rmdirSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { createFixtureDirectory } from "../../../test-support/fixture-directory.ts";
import {
  SessionControlStdioGate,
  wireEntrySchema,
  type Hold,
  type WireEntry,
} from "./session-control-stdio-gate.ts";

const rpc = (frame: object): string => JSON.stringify({ jsonrpc: "2.0", ...frame });

test("a genuine tool update's array content passes the gate unchanged", () => {
  const gate = new SessionControlStdioGate(
    "tools",
    () => null,
    () => {},
  );
  gate.relayLine(
    "hostToAgent",
    rpc({ id: 0, method: "initialize", params: { protocolVersion: 1 } }),
  );
  const toolUpdate = rpc({
    method: "session/update",
    params: {
      sessionId: "owned-fixture",
      update: {
        sessionUpdate: "tool_call_update",
        toolCallId: "owned-edit",
        content: [{ type: "diff", path: "/tmp/owned-fixture.txt", newText: "OK" }],
      },
    },
  });
  assert.equal(gate.relayLine("agentToHost", toolUpdate), toolUpdate);
});

test("permission receipts retain only the authorized marker and its correlated reply", () => {
  const entries: WireEntry[] = [];
  const gate = new SessionControlStdioGate(
    "permission",
    () => null,
    (entry) => entries.push(entry),
    undefined,
    undefined,
    () => ({ sessionId: "A", marker: "owned-marker.txt" }),
  );
  gate.relayLine(
    "hostToAgent",
    rpc({ id: 0, method: "initialize", params: { protocolVersion: 1 } }),
  );
  const callback = (id: number, file: string) =>
    rpc({
      id,
      method: "session/request_permission",
      params: { sessionId: "A", toolCall: { title: "Edit " + file } },
    });
  const reply = (id: number) =>
    rpc({ id, result: { outcome: { outcome: "selected", optionId: "once" } } });
  assert.equal(
    gate.relayLine("agentToHost", callback(1, "unrelated.txt")),
    callback(1, "unrelated.txt"),
  );
  assert.equal(gate.relayLine("hostToAgent", reply(1)), reply(1));
  assert.equal(
    gate.relayLine("agentToHost", callback(2, "owned-marker.txt")),
    callback(2, "owned-marker.txt"),
  );
  assert.equal(gate.relayLine("hostToAgent", reply(2)), reply(2));
  assert.deepEqual(
    entries
      .filter((row) => row.method === "session/request_permission")
      .map((row) => ({
        direction: row.direction,
        id: row.frame?.id ?? null,
        session: row.sessionId,
      })),
    [
      { direction: "agentToHost", id: null, session: "A" },
      { direction: "agentToHost", id: 2, session: "A" },
      { direction: "hostToAgent", id: 2, session: "A" },
    ],
  );
});

test("a load projection changes only the named session's advertised mode and retains both frames", () => {
  const entries: WireEntry[] = [];
  const gate = new SessionControlStdioGate(
    "projection",
    () => null,
    (entry) => entries.push(entry),
    undefined,
    () => ({ sessionId: "A", mode: "acceptEdits" }),
  );
  gate.relayLine(
    "hostToAgent",
    rpc({ id: 0, method: "initialize", params: { protocolVersion: 1 } }),
  );
  const catalog = {
    modes: { currentModeId: "auto", availableModes: [{ id: "auto" }, { id: "acceptEdits" }] },
    configOptions: [
      {
        category: "mode",
        currentValue: "auto",
        options: [{ value: "auto" }, { value: "acceptEdits" }],
      },
      { category: "model", currentValue: "haiku" },
    ],
    other: "keep-payload",
  };
  gate.relayLine("hostToAgent", rpc({ id: 1, method: "session/load", params: { sessionId: "B" } }));
  const other = rpc({ id: 1, result: catalog });
  assert.equal(gate.relayLine("agentToHost", other), other);
  gate.relayLine("hostToAgent", rpc({ id: 2, method: "session/load", params: { sessionId: "A" } }));
  const returned = gate.relayLine("agentToHost", rpc({ id: 2, result: catalog }));
  assert.ok(returned);
  const observed = entries.at(-1);
  assert.deepEqual(observed?.frame?.result, catalog);
  assert.deepEqual(observed?.forwardedFrame?.result, {
    ...catalog,
    modes: { ...catalog.modes, currentModeId: "acceptEdits" },
    configOptions: [
      { ...catalog.configOptions[0], currentValue: "acceptEdits" },
      catalog.configOptions[1],
    ],
  });
});

test("releasing a prompt forwards only its original terminal reply, exactly once", () => {
  const entries: WireEntry[] = [];
  const gate = new SessionControlStdioGate(
    "held",
    () => ({
      method: "session/prompt",
      sessionId: "A",
      promptToken: "selected",
      releaseReply: true,
    }),
    (entry) => entries.push(entry),
  );
  gate.forward("hostToAgent", rpc({ id: 0, method: "initialize", params: { protocolVersion: 1 } }));
  gate.forward(
    "hostToAgent",
    rpc({
      id: 1,
      method: "session/prompt",
      params: {
        sessionId: "A",
        prompt: [{ text: "selected" }],
      },
    }),
  );
  assert.equal(
    gate.forward(
      "agentToHost",
      rpc({
        method: "session/update",
        params: {
          sessionId: "A",
          update: { sessionUpdate: "user_message_chunk" },
        },
      }),
    ),
    true,
  );
  const terminal = rpc({ id: 1, result: { stopReason: "end_turn" } });
  assert.equal(gate.forward("agentToHost", terminal), false);
  assert.equal(gate.releaseReply(), terminal);
  assert.equal(gate.releaseReply(), undefined);
  assert.deepEqual(
    entries
      .filter((entry) => entry.direction === "agentToHost" && entry.frame?.id === 1)
      .map((entry) => entry.disposition),
    ["withheld", "forwarded"],
  );
});

test("Node preload holds only the selected real stdout frame and leaves the import probe intact", (context) => {
  const directory = createFixtureDirectory("session-control-gate");
  const hold = join(directory, "hold.json");
  const wire = join(directory, "wire.jsonl");
  const environment = { ...process.env, CODEX_ROUTER_SESSION_CONTROL_GATE: directory };
  const preload = new URL("session-control-stdio-gate.ts", import.meta.url).href;
  context.after(() => {
    for (const path of [hold, wire]) {
      try {
        unlinkSync(path);
      } catch (error) {
        if (!(error instanceof Error && "code" in error && error.code === "ENOENT")) throw error;
      }
    }
    rmdirSync(directory);
  });
  {
    const probe = spawnSync(process.execPath, ["--import", preload, "-e", "console.log('probe')"], {
      env: environment,
      encoding: "utf8",
      timeout: 5000,
    });
    assert.equal(probe.status, 0, probe.stderr);
    assert.equal(probe.stdout, "probe\n");
    assert.throws(() => readFileSync(wire), { code: "ENOENT" });
    writeFileSync(hold, JSON.stringify({ method: "session/close", sessionId: "A" }), {
      mode: 0o600,
    });
    const frames = [
      rpc({ id: 0, method: "initialize", params: { protocolVersion: 1 } }),
      rpc({ id: 1, method: "session/close", params: { sessionId: "A" } }),
      rpc({ id: 2, method: "session/prompt", params: { sessionId: "B" } }),
    ];
    const peer = spawnSync(
      process.execPath,
      [
        "--import",
        preload,
        "--input-type=module",
        "-e",
        "import {createInterface} from 'node:readline'; " +
          "for await (const line of createInterface({input:process.stdin})) {" +
          "const {id}=JSON.parse(line); console.log(JSON.stringify({jsonrpc:'2.0',id,result:{}}));}",
      ],
      { env: environment, encoding: "utf8", input: frames.join("\n") + "\n", timeout: 5000 },
    );
    assert.equal(peer.status, 0, peer.stderr);
    assert.equal(
      peer.stdout,
      rpc({ id: 0, result: {} }) + "\n" + rpc({ id: 2, result: {} }) + "\n",
    );
    const entries = readFileSync(wire, "utf8")
      .trimEnd()
      .split("\n")
      .map((line) => wireEntrySchema.parse(JSON.parse(line)));
    assert.deepEqual(
      entries.filter((entry) => entry.disposition === "withheld").map((entry) => entry.frame?.id),
      [1],
    );
  }
});

/** Runs the relay as Route A does, with an agent of its own and no input. */
function relayWithoutInput(context: TestContext, agent: readonly string[]) {
  const directory = createFixtureDirectory("session-control-relay");
  context.after(() => rmdirSync(directory));
  const gate = fileURLToPath(new URL("session-control-stdio-gate.ts", import.meta.url));
  return spawnSync(process.execPath, [gate, directory, "--", ...agent], {
    encoding: "utf8",
    input: "",
    timeout: 20_000,
  });
}

test("when the relay's input ends normally it exits with the agent's own code", (context) => {
  const ended = relayWithoutInput(context, ["/bin/sh", "-c", "cat; exit 3"]);
  assert.deepEqual([ended.status, ended.stderr], [3, ""]);
});

test("when the agent cannot start the relay reports it and exits 1", (context) => {
  const failed = relayWithoutInput(context, ["/nonexistent/acp-agent"]);
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /^ACP gate relay failed: Error$/m);
  assert.doesNotMatch(failed.stderr, /TypeError/);
});

test("a restore hold withholds the exact reply and target replay while the other session completes", () => {
  const entries: WireEntry[] = [];
  let hold: Hold | null = { method: "session/load", sessionId: "A" };
  const gate = new SessionControlStdioGate(
    "connection",
    () => hold,
    (entry) => entries.push(entry),
  );
  const host = (frame: object) => gate.forward("hostToAgent", rpc(frame));
  const agent = (frame: object) => gate.forward("agentToHost", rpc(frame));
  assert.equal(host({ id: 0, method: "initialize", params: { protocolVersion: 1 } }), true);
  assert.equal(
    agent({ id: 0, result: { agentCapabilities: {}, _meta: { steering: { supported: false } } } }),
    true,
  );
  assert.equal(host({ id: 1, method: "session/load", params: { sessionId: "A" } }), true);
  assert.equal(host({ id: 2, method: "session/prompt", params: { sessionId: "B" } }), true);
  assert.equal(
    agent({ id: 1, method: "session/request_permission", params: { sessionId: "A" } }),
    true,
  );
  assert.equal(host({ id: 1, result: {} }), true);
  assert.equal(agent({ id: 2, result: { stopReason: "end_turn" } }), true);
  assert.equal(
    agent({
      method: "session/update",
      params: { sessionId: "A", update: { sessionUpdate: "user_message_chunk" } },
    }),
    false,
  );
  hold = null;
  assert.equal(agent({ id: 1, result: {} }), false);
  assert.equal(host({ id: 3, method: "session/load", params: { sessionId: "A" } }), true);
  assert.equal(agent({ id: 3, result: {} }), true);
  assert.deepEqual(
    entries
      .filter(({ disposition }) => disposition === "withheld")
      .map(({ method, sessionId }) => [method, sessionId]),
    [
      ["session/update", "A"],
      ["session/load", "A"],
    ],
  );
  assert.deepEqual(
    entries.map(({ sequence }) => sequence),
    entries.map((_, index) => index),
  );
});

test("the prompt hold is token-bound and sends the cancel notification without forwarding the terminal reply", () => {
  const entries: WireEntry[] = [];
  const gate = new SessionControlStdioGate(
    "cancel",
    () => ({
      method: "session/prompt",
      sessionId: "A",
      promptToken: "[selected]",
    }),
    (entry) => entries.push(entry),
  );
  const host = (frame: object) => gate.forward("hostToAgent", rpc(frame));
  const agent = (frame: object) => gate.forward("agentToHost", rpc(frame));
  host({
    method: "initialize",
    id: 0,
    params: { protocolVersion: 1, authorization: "discard this" },
  });
  host({
    method: "session/prompt",
    id: 1,
    params: { sessionId: "A", prompt: [{ text: "earlier" }] },
  });
  assert.equal(agent({ id: 1, result: {} }), true);
  host({
    method: "session/prompt",
    id: 2,
    params: { sessionId: "A", prompt: [{ text: "[selected]" }] },
  });
  assert.equal(host({ method: "session/cancel", params: { sessionId: "A" } }), true);
  assert.equal(agent({ id: 2, result: { stopReason: "cancelled" } }), false);
  assert.equal(JSON.stringify(entries).includes("discard this"), false);
  assert.equal(entries.find(({ method }) => method === "session/cancel")?.frame?.id, undefined);
  assert.deepEqual(
    entries.filter(({ disposition }) => disposition === "withheld").map(({ frame }) => frame?.id),
    [2],
  );
});
