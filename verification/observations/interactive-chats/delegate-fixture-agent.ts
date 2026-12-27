// Isolated ACP fixture agent for interactive-chats verification.
// Advertises Cursor permission modes, load/resume/close, and HTTP MCP capability so
// the Host injects the delegate's real Hop 1 bearer token on session/new. Tokens stay
// strictly in memory and are never written to disk or stdout.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { field } from "../../exact-json.ts";
import { AcpExchange } from "../../fixtures/acp-exchange.ts";
import { requireArgument } from "../../fixtures/acp-stdio.ts";
import { selectOption } from "../../fixtures/provider-settings-options.ts";

interface InjectedMcpServer {
  readonly name: string;
  readonly url: string;
  readonly authorization: string;
}

interface ProbeCallSummary {
  readonly endpoint: string;
  readonly tool: string;
  readonly httpStatus: number;
  readonly isError: boolean;
  readonly kind: string | null;
  readonly stage: string | null;
  readonly effect: string | null;
}

interface DelegateReceipt {
  readonly sessions: { sessionId: string; cwd: unknown; injectedServerNames: string[] }[];
  readonly modeRequests: { sessionId: unknown; value: unknown }[];
  readonly prompts: { sessionId: string; text: string }[];
  readonly closes: string[];
  readonly restores: { method: string; sessionId: string }[];
  readonly impersonationProbes: {
    sessionId: string;
    targetParentSessionId: string;
    calls: ProbeCallSummary[];
  }[];
}

const receiptPath = requireArgument(2);
const modes = ["agent", "plan", "ask"] as const;
const currentMode = new Map<string, string>();
const sessionServers = new Map<string, readonly InjectedMcpServer[]>();

function loadExistingReceipt(): DelegateReceipt {
  if (!existsSync(receiptPath)) {
    return {
      sessions: [],
      modeRequests: [],
      prompts: [],
      closes: [],
      restores: [],
      impersonationProbes: [],
    };
  }
  try {
    const parsed = JSON.parse(readFileSync(receiptPath, "utf8")) as Partial<DelegateReceipt>;
    return {
      sessions: Array.isArray(parsed.sessions) ? parsed.sessions : [],
      modeRequests: Array.isArray(parsed.modeRequests) ? parsed.modeRequests : [],
      prompts: Array.isArray(parsed.prompts) ? parsed.prompts : [],
      closes: Array.isArray(parsed.closes) ? parsed.closes : [],
      restores: Array.isArray(parsed.restores) ? parsed.restores : [],
      impersonationProbes: Array.isArray(parsed.impersonationProbes)
        ? parsed.impersonationProbes
        : [],
    };
  } catch {
    return {
      sessions: [],
      modeRequests: [],
      prompts: [],
      closes: [],
      restores: [],
      impersonationProbes: [],
    };
  }
}

const observed: DelegateReceipt = loadExistingReceipt();

function saveReceipt(): void {
  writeFileSync(receiptPath, `${JSON.stringify(observed, null, 2)}\n`);
}

function modeOption(sessionId: string): Record<string, unknown> {
  return selectOption({
    id: "mode",
    current: currentMode.get(sessionId) ?? "ask",
    values: modes,
  });
}

function extractInjectedServers(params: unknown): InjectedMcpServer[] {
  if (typeof params !== "object" || params === null) return [];
  const raw = (params as Record<string, unknown>).mcpServers;
  if (!Array.isArray(raw)) return [];
  const servers: InjectedMcpServer[] = [];
  for (const item of raw) {
    if (typeof item !== "object" || item === null) continue;
    const rec = item as Record<string, unknown>;
    const name = typeof rec.name === "string" ? rec.name : "";
    const url = typeof rec.url === "string" ? rec.url : "";
    const headers = Array.isArray(rec.headers) ? rec.headers : [];
    const authHeader = headers.find((header): header is { name: string; value: string } => {
      if (typeof header !== "object" || header === null) return false;
      const h = header as Record<string, unknown>;
      return (
        typeof h.name === "string" &&
        h.name.toLowerCase() === "authorization" &&
        typeof h.value === "string"
      );
    });
    if (name !== "" && url !== "" && authHeader !== undefined) {
      servers.push({ name, url, authorization: authHeader.value });
    }
  }
  return servers;
}

function promptText(params: unknown): string {
  const prompt = field(params, "prompt");
  if (!Array.isArray(prompt)) return "";
  return prompt
    .map((block) =>
      typeof block === "object" &&
      block !== null &&
      typeof (block as { text?: unknown }).text === "string"
        ? (block as { text: string }).text
        : "",
    )
    .join("\n")
    .trim();
}

async function callWithDelegateBearer(
  server: InjectedMcpServer,
  tool: string,
  args: Record<string, unknown>,
): Promise<ProbeCallSummary> {
  const response = await fetch(server.url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      "MCP-Protocol-Version": "2025-11-25",
      Authorization: server.authorization,
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: { name: tool, arguments: args },
    }),
  });
  const text = await response.text();
  let isError = response.status !== 200;
  let kind: string | null = null;
  let stage: string | null = null;
  let effect: string | null = null;
  try {
    const parsed = JSON.parse(text) as {
      result?: { isError?: boolean; structuredContent?: Record<string, unknown> };
    };
    isError = parsed.result?.isError === true;
    const sc = parsed.result?.structuredContent;
    if (sc !== undefined) {
      kind = typeof sc.kind === "string" ? sc.kind : null;
      stage = typeof sc.stage === "string" ? sc.stage : null;
      effect = typeof sc.effect === "string" ? sc.effect : null;
    }
  } catch {
    // Keep HTTP status classification if body is not JSON.
  }
  return { endpoint: server.name, tool, httpStatus: response.status, isError, kind, stage, effect };
}

async function runImpersonationProbe(
  sessionId: string,
  serviceId: string,
  parentEndpointId: string,
  parentSessionId: string,
): Promise<ProbeCallSummary[]> {
  const servers = sessionServers.get(sessionId) ?? [];
  const calls: ProbeCallSummary[] = [];
  const coord = servers.find((s) => s.url.endsWith("/mcp/coordination"));
  const workspace = servers.find((s) => s.url.endsWith("/mcp/workspace"));
  const session = servers.find((s) => s.url.endsWith("/mcp/session"));
  if (coord !== undefined) {
    calls.push(
      await callWithDelegateBearer(coord, "message_address", { callerSessionId: parentSessionId }),
    );
  }
  if (workspace !== undefined) {
    calls.push(
      await callWithDelegateBearer(workspace, "workspace_list", {
        callerSessionId: parentSessionId,
        cursor: { order: "newestFirst", position: null },
        limit: 20,
      }),
    );
  }
  if (session !== undefined) {
    const actor = {
      endpoint: { serviceId, endpointId: parentEndpointId },
      sessionId: parentSessionId,
    };
    calls.push(
      await callWithDelegateBearer(session, "conversation_create", {
        operationId: "019f0000-0000-7000-8000-00000000d901",
        endpoint: { serviceId, endpointId: "cursor-local" },
        createdBy: actor,
        approver: actor,
        workingDirectory: "/tmp",
        access: "write-restricted",
        mode: "plan",
      }),
    );
  }
  observed.impersonationProbes.push({
    sessionId,
    targetParentSessionId: parentSessionId,
    calls,
  });
  saveReceipt();
  return calls;
}

const agent = new AcpExchange();
await agent.initialize("interactive-chats-delegate-fixture", {
  authMethods: [{ id: "cursor_login", name: "Cursor login" }],
  agentCapabilities: {
    loadSession: true,
    mcpCapabilities: { http: true },
    sessionCapabilities: { close: {}, resume: {} },
  },
});

let counter = observed.sessions.length;
saveReceipt();

for (
  let request = await agent.readRequest();
  request !== undefined;
  request = await agent.readRequest()
) {
  if (request.method === "authenticate") {
    agent.respond(request, {});
    continue;
  }
  if (request.method === "session/new") {
    counter += 1;
    const sessionId = `delegate-${counter}`;
    const injected = extractInjectedServers(request.params);
    sessionServers.set(sessionId, injected);
    currentMode.set(sessionId, "ask");
    observed.sessions.push({
      sessionId,
      cwd: field(request.params, "cwd"),
      injectedServerNames: injected.map((s) => s.name),
    });
    saveReceipt();
    agent.respond(request, { sessionId, configOptions: [modeOption(sessionId)] });
    continue;
  }
  if (request.method === "session/load" || request.method === "session/resume") {
    const sessionId = String(field(request.params, "sessionId"));
    const injected = extractInjectedServers(request.params);
    if (injected.length > 0) sessionServers.set(sessionId, injected);
    observed.restores.push({ method: request.method, sessionId });
    saveReceipt();
    agent.respond(request, { configOptions: [modeOption(sessionId)] });
    continue;
  }
  if (request.method === "session/set_config_option" || request.method === "session/set_mode") {
    const sessionId = String(field(request.params, "sessionId"));
    const rawValue =
      request.method === "session/set_mode"
        ? field(request.params, "modeId")
        : field(request.params, "value");
    const value = String(rawValue);
    currentMode.set(sessionId, value);
    observed.modeRequests.push({ sessionId, value });
    saveReceipt();
    agent.respond(request, { configOptions: [modeOption(sessionId)] });
    continue;
  }
  if (request.method === "session/close") {
    const sessionId = String(field(request.params, "sessionId"));
    observed.closes.push(sessionId);
    saveReceipt();
    agent.respond(request, {});
    continue;
  }
  if (request.method === "session/prompt") {
    const sessionId = String(field(request.params, "sessionId"));
    const text = promptText(request.params);
    observed.prompts.push({ sessionId, text });
    saveReceipt();
    const parts = text.split(/\s+/u);
    let replyText = `delegate-ack:${sessionId}`;
    if (parts[0] === "PROBE_IMPERSONATE_PARENT" && parts[1] && parts[2] && parts[3]) {
      const calls = await runImpersonationProbe(sessionId, parts[1], parts[2], parts[3]);
      replyText = JSON.stringify({ probeCalls: calls });
    }
    agent.send({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId,
        update: {
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: replyText },
        },
      },
    });
    agent.respond(request, { stopReason: "end_turn" });
  }
}
