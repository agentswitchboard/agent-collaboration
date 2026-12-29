#!/usr/bin/env node
import { appendFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import * as z from "zod/mini";

// Stand in for Claude only. Never return the argument list or the settings.
const receipt = z.string().parse(process.env.ROUTER_STDIN_RECEIPT);
const args = process.argv.slice(2);
const auth = args.includes("auth") && args.includes("status");
appendFileSync(
  `${receipt}.starts`,
  `${JSON.stringify({
    auth,
    sessionContext: process.env.ROUTER_TEST_SESSION_CONTEXT === "yes",
    routeInArgs: args.some((arg) => arg.includes("test-route-sentinel")),
    mcpInArgs: args.some((arg) => arg.includes("test-mcp-sentinel")),
    settingsFlagInArgs: args.some((arg) => arg === "--settings" || arg.startsWith("--settings=")),
    settingsPathInArgs: args.some((arg) => arg.includes("codex-claude-settings-")),
  })}\n`,
);
if (auth) {
  process.stdout.write('{"loggedIn":false}\n');
  process.exit(0);
}
const controlRequest = z.object({
  type: z.literal("control_request"),
  request_id: z.string(),
  request: z.object({
    subtype: z.string(),
    settings: z.optional(z.looseObject({ env: z.optional(z.record(z.string(), z.string())) })),
    mcpServers: z.optional(z.record(z.string(), z.unknown())),
  }),
});
for await (const line of createInterface({ input: process.stdin })) {
  const message: unknown = JSON.parse(line);
  if (z.object({ type: z.literal("user") }).safeParse(message).success) {
    const prefix = "--session-id=";
    const outer = args.find((arg) => arg.startsWith(prefix))?.slice(prefix.length);
    if (!outer) throw new Error("missing Claude session ID");
    const transcript = "019abcde-f001-7a23-8b45-6789abcdef23";
    process.stdout.write(
      JSON.stringify({
        type: "conversation_reset",
        new_conversation_id: "019abcde-f001-7a23-8b45-6789abcdef21",
        session_id: outer,
        uuid: "019abcde-f001-7a23-8b45-6789abcdef22",
        trigger: "clear",
      }) + "\n",
    );
    process.stdout.write(
      JSON.stringify({
        type: "system",
        subtype: "init",
        session_id: transcript,
        uuid: "019abcde-f001-7a23-8b45-6789abcdef24",
      }) + "\n",
    );
    process.stdout.write(
      JSON.stringify({
        type: "result",
        subtype: "success",
        is_error: false,
        num_turns: 1,
        result: "",
        total_cost_usd: 0,
        usage: {
          input_tokens: 0,
          output_tokens: 0,
          cache_read_input_tokens: 0,
          cache_creation_input_tokens: 0,
        },
        modelUsage: {},
        session_id: transcript,
        uuid: "019abcde-f001-7a23-8b45-6789abcdef25",
      }) + "\n",
    );
    continue;
  }
  const parsed = controlRequest.safeParse(message);
  if (!parsed.success) continue;
  const { request, request_id } = parsed.data;
  const response = answerControlRequest(request);
  process.stdout.write(
    `${JSON.stringify({
      type: "control_response",
      response: { subtype: "success", request_id, response },
    })}\n`,
  );
}

function answerControlRequest(request: z.infer<typeof controlRequest>["request"]): object {
  if (request.subtype === "get_settings")
    return { effective: {}, sources: [], applied: { model: "haiku", effort: null } };
  if (request.subtype === "mcp_status") return { mcpServers: [] };
  if (request.subtype !== "initialize") return {};
  const { settings, mcpServers } = request;
  writeFileSync(
    receipt,
    JSON.stringify({
      receivedExecutableArg: args.includes("--router-stand-in-probe"),
      routeOnStdin: settings?.env?.ANTHROPIC_AUTH_TOKEN === "test-route-sentinel",
      mcpOnStdin: JSON.stringify(mcpServers ?? {}).includes("test-mcp-sentinel"),
      compactionOff: settings?.idleCompaction === false,
      callerReplacedModels:
        settings !== undefined &&
        !("availableModels" in settings) &&
        !("modelOverrides" in settings),
      ambientModelsAbsent: process.env.CLAUDE_MODEL_CONFIG === undefined,
      unsafeArgument: args.some((arg) =>
        /test-(route|mcp)-sentinel|codex-claude-settings-|^--(settings|mcp-config)(=|$)/.test(arg),
      ),
    }),
    { flag: "wx" },
  );
  return {
    commands: [],
    agents: [],
    account: { apiProvider: "firstParty" },
    output_style: "default",
    available_output_styles: ["default"],
    pid: process.pid,
    models: [{ value: "haiku", displayName: "Haiku", description: "" }],
    settings_applied: true,
    mcp_servers_applied: true,
    hooks_applied: true,
    hook_on_failure_supported: true,
  };
}
