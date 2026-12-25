import assert from "node:assert/strict";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { appendFileSync, readFileSync } from "node:fs";
import { createConnection } from "node:net";
import { join } from "node:path";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { field, textField } from "../../../../verification/exact-json.ts";
import { z } from "../../../../verification/node_modules/zod/index.js";

const [root, profile] = z
  .tuple([z.string().min(1), z.enum(["custom", "other"])])
  .parse(process.argv.slice(2));
const agent = new AcpExchange();
const question = z
  .object({
    id: z.number(),
    method: z.literal("cursor/ask_question"),
    params: z.object({ sessionId: z.string(), toolCallId: z.string() }).passthrough(),
  })
  .passthrough()
  .parse(JSON.parse(readFileSync(new URL("./custom-acp-question.json", import.meta.url), "utf8")));
const sessionId = profile === "custom" ? question.params.sessionId : "second-custom";
let model = "default";
let effort = "low";
function record(text: string): void {
  appendFileSync(join(root, profile + ".log"), text + "\n");
}
function catalogue(): Record<string, unknown> {
  return {
    modes: {
      currentModeId: "ask",
      availableModes: [
        { id: "ask", name: "Ask" },
        { id: "trust", name: "Trust" },
      ],
    },
    configOptions: [
      {
        id: "model",
        name: "Model",
        category: "model",
        type: "select",
        currentValue: model,
        options: ["default", "other"].map((value) => ({ value, name: value })),
      },
      {
        id: "thought_level",
        name: "Effort",
        category: "thought_level",
        type: "select",
        currentValue: effort,
        options: ["low", "high"].map((value) => ({ value, name: value })),
      },
    ],
  };
}
const sessionServer = z.object({
  name: z.literal("router-session"),
  type: z.literal("http"),
  url: z.url(),
  headers: z.array(z.object({ name: z.string(), value: z.string() })),
});
let server: z.infer<typeof sessionServer> | undefined;
const bridgeServer = z.object({
  name: z.literal("router-session"),
  command: z.string(),
  args: z.array(z.string()),
});
let bridge: z.infer<typeof bridgeServer> | undefined;

async function callBridge(): Promise<void> {
  assert.ok(bridge);
  const io = createConnection(bridge.command);
  const lines = createInterface({ input: io })[Symbol.asyncIterator]();
  io.write(JSON.stringify(bridge.args) + "\n");
  io.write(
    JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2025-11-25",
        capabilities: {},
        clientInfo: { name: "custom", version: "1" },
      },
    }) + "\n",
  );
  const read = async (): Promise<unknown> =>
    JSON.parse(z.string().parse((await lines.next()).value));
  assert.equal(field(await read(), "id"), 1);
  io.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  io.write(
    JSON.stringify({
      jsonrpc: "2.0",
      id: 2,
      method: "tools/call",
      params: { name: "endpoints_list", arguments: {} },
    }) + "\n",
  );
  const reply = await read();
  assert.equal(field(reply, "result", "isError"), false);
  record("bridge endpoints_list ok");
  io.end();
}
async function callRouterTool(): Promise<void> {
  assert.ok(server);
  const auth = server.headers.find((header) => header.name.toLowerCase() === "authorization");
  assert.ok(auth);
  const response = await fetch(server.url, {
    method: "POST",
    redirect: "error",
    headers: {
      Authorization: auth.value,
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      "MCP-Protocol-Version": "2025-11-25",
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: { name: "endpoints_list", arguments: {} },
    }),
  });
  assert.equal(response.status, 200);
  const text = await response.text();
  const data = text.split("\n").find((line) => line.startsWith("data: {"));
  const reply = z
    .object({ result: z.object({ isError: z.literal(false) }) })
    .parse(JSON.parse(data?.slice(6) ?? text));
  if (!reply.result.isError) record("tools/call endpoints_list ok");
}
record("start " + model + " " + effort);
await agent.initialize(profile, {
  agentCapabilities: {
    loadSession: true,
    mcpCapabilities: { http: profile === "custom" },
    sessionCapabilities: { resume: {}, close: {} },
  },
});
for (;;) {
  const request = await agent.readRequest();
  if (request === undefined) break;
  const method = z.string().parse(request.method);
  record(method);
  if (method === "session/new") {
    {
      const servers = z.array(z.unknown()).parse(field(request, "params", "mcpServers"));
      const session = servers.find((item) => field(item, "name") === "router-session");
      if (profile === "other") {
        bridge = bridgeServer.parse(session);
        assert.ok(bridge.args.includes("--re2-schema-patterns"));
        record("re2");
      } else server = sessionServer.parse(session);
    }
    agent.respond(request, { sessionId, ...catalogue() });
    continue;
  }
  assert.equal(textField(request, "params", "sessionId"), sessionId);
  if (method === "session/load" || method === "session/resume") {
    agent.respond(request, catalogue());
  } else if (method === "session/set_config_option") {
    const key = textField(request, "params", "configId");
    const value = textField(request, "params", "value");
    record(key + " " + value);
    if (key === "model") model = value;
    else if (key === "thought_level") effort = value;
    else throw new Error("unexpected config option");
    agent.respond(request, catalogue());
  } else if (method === "session/set_mode") {
    const mode = textField(request, "params", "modeId");
    record("set-mode " + mode);
    agent.update({ sessionUpdate: "current_mode_update", currentModeId: mode }, sessionId);
    agent.respond(request, {});
  } else if (method === "session/prompt") {
    const toolCallId = question.params.toolCallId;
    if (profile === "other") {
      const content = field(request, "params", "prompt");
      if (textField(z.array(z.unknown()).parse(content)[0], "text") === "/shrink") {
        record("compact /shrink");
        agent.endTurn(request);
        continue;
      }
      await callBridge();
      const gate = createConnection(join(root, "steer.sock"));
      await once(gate, "connect");
      const second = await agent.read("session/prompt");
      record("session/prompt");
      assert.equal(textField(second, "params", "sessionId"), sessionId);
      record("second prompt");
      const released = once(gate, "data");
      agent.endTurn(request);
      await released;
      gate.end();
      agent.update(
        { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "joined" } },
        sessionId,
      );
      agent.endTurn(second);
      continue;
    }
    await callRouterTool();
    agent.update(
      {
        sessionUpdate: "tool_call",
        toolCallId,
        title: "Run check",
        kind: "execute",
        status: "pending",
      },
      sessionId,
    );
    agent.send(question);
    const reply = await agent.read();
    assert.equal(String(reply.id), String(question.id));
    record("question " + sessionId + " " + String(field(reply, "error", "code")));
    const gate = createConnection(join(root, "held.sock"));
    await once(gate, "data");
    gate.end();
    agent.update({ sessionUpdate: "tool_call_update", toolCallId, status: "completed" }, sessionId);
    agent.update(
      { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "answer" } },
      sessionId,
    );
    agent.endTurn(request);
  } else if (method === "session/close") agent.respond(request, {});
  else throw new Error("unexpected ACP method: " + method);
}
