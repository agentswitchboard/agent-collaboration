import { equal } from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { AcpExchange } from "../../../../../verification/fixtures/acp-exchange.ts";
import { wireJson } from "../../../../../verification/fixtures/acp-stdio.ts";

interface FixtureConfig {
  readonly receipt: string;
  readonly refuse: boolean;
}

// Only the verdict is recorded. Never save a request or a copy of the ACP worker environment.
export async function runFixture(config: FixtureConfig): Promise<void> {
  if (process.argv[2] === "login" && process.argv[3] === "--status") {
    process.stderr.write("not signed in\n");
    process.exitCode = 1;
    return;
  }
  equal(process.argv[2], "acp");
  equal("GEMINI_API_KEY" in process.env, false);
  equal("GOOGLE_API_KEY" in process.env, false);
  equal(Object.values(process.env).includes("fixture-api-key"), false);
  equal(process.argv.includes("fixture-api-key"), false);

  const agent = new AcpExchange();
  const initialize = await agent.read("initialize");
  equal(wireJson(initialize).includes("fixture-api-key"), false);
  agent.respond(initialize, {
    protocolVersion: 1,
    agentCapabilities: {},
    authMethods: ["oauth-personal", "gemini-api-key", "agent-platform"].map(
      (id: string): { id: string; name: string } => ({ id, name: id }),
    ),
  });
  const request = await agent.read("authenticate");
  const expected = { methodId: "gemini-api-key", _meta: { apiKey: "fixture-api-key" } };
  equal(isDeepStrictEqual(request.params, expected), true);
  writeFileSync(config.receipt, "authenticated request received");
  if (config.refuse) {
    agent.send({
      jsonrpc: "2.0",
      id: request.id,
      error: { code: -32602, message: "denied fixture-api-key" },
    });
  } else {
    agent.respond(request, {});
  }
  await agent.drain();
}
