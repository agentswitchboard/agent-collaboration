import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { textField } from "../../../../verification/exact-json.ts";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { requireArgument } from "../../../../verification/fixtures/acp-stdio.ts";
import { selectOption } from "../../../../verification/fixtures/provider-settings-options.ts";

const receipt = requireArgument(2);
const sessionId = "claude-model-session";
let model = "default";

// Record incoming requests before answering, including any early or duplicate prompt.
const agent = new AcpExchange((request) => {
  const method = request.method;
  if (typeof method !== "string" || !method.startsWith("session/")) return;
  const fields = [method];
  if (method === "session/set_config_option") {
    fields.push(textField(request, "params", "configId"), textField(request, "params", "value"));
  }
  appendFileSync(receipt, JSON.stringify(fields) + "\n");
});

// providers/claude-acp/src/fixtures/public-model-library.ts uses the "model" select.
// The full options follow claude-agent-acp's buildModelConfigOption.
function catalogue(): Record<string, unknown> {
  return {
    configOptions: [
      selectOption({
        id: "mode",
        current: "default",
        values: ["default", "acceptEdits", "plan", "auto"],
      }),
      {
        id: "model",
        name: "Model",
        description: "AI model to use",
        category: "model",
        type: "select",
        currentValue: model,
        options: [
          { value: "default", name: "Default" },
          { value: "haiku", name: "Haiku" },
        ],
      },
    ],
  };
}

await agent.initialize("claude-model-reload", {
  agentCapabilities: { loadSession: true, sessionCapabilities: { close: {} } },
});
for (;;) {
  const request = await agent.readRequest();
  if (request === undefined) break;
  if (request.method === "session/new") {
    agent.respond(request, { sessionId, ...catalogue() });
    continue;
  }
  assert.equal(textField(request, "params", "sessionId"), sessionId);
  switch (request.method) {
    case "session/load":
      model = "default";
      agent.respond(request, catalogue());
      break;
    case "session/set_config_option": {
      const id = textField(request, "params", "configId");
      const value = textField(request, "params", "value");
      if (id === "model") {
        assert.ok(value === "default" || value === "haiku");
        model = value;
      } else {
        assert.equal(id, "mode");
        assert.equal(value, "default");
      }
      agent.respond(request, catalogue());
      break;
    }
    case "session/close":
      agent.respond(request, {});
      break;
    case "session/prompt":
      agent.update(
        { sessionUpdate: "agent_message_chunk", content: { type: "text", text: model } },
        sessionId,
      );
      agent.endTurn(request);
      break;
    default:
      throw new Error("unexpected Claude request: " + String(request.method));
  }
}
agent.close();
