import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { newOperationId } from "../mcp-control/transport/journey-requests.ts";
import {
  StreamingMcpClient,
  type McpCallOutcome,
} from "../mcp-control/transport/streaming-mcp-client.ts";
import type { DebugHostProcess } from "./host-driver.ts";
import { validateToolArgumentsAgainstCatalog, type ServedToolCatalog } from "./schema-validator.ts";
import type { RefusalProbeResult } from "./types.ts";

function saveProbeEvidence(dir: string, name: string, payload: unknown): string {
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `${name}.json`);
  writeFileSync(file, `${JSON.stringify(payload, null, 2)}\n`, { mode: 0o600 });
  return file;
}

function isExpectedRefusal(outcome: McpCallOutcome, allowedKinds: readonly string[]): boolean {
  if (outcome.kind !== "refused" && outcome.kind !== "answered") return false;
  const val = outcome.value as Record<string, unknown> | undefined;
  const refusal = val?.refusal as Record<string, unknown> | undefined;
  const nestedValue = val?.value as Record<string, unknown> | undefined;
  const nestedResult = val?.result as Record<string, unknown> | undefined;
  const nestedCode = nestedResult?.code as Record<string, unknown> | undefined;
  const isRefusalEnvelope =
    outcome.kind === "refused" ||
    val?.kind === "refused" ||
    nestedResult?.state === "refused" ||
    nestedResult?.kind === "refused";
  if (!isRefusalEnvelope) return false;
  const candidates = [
    val?.kind,
    refusal?.kind,
    nestedValue?.kind,
    nestedValue?.reason,
    nestedCode?.kind,
    nestedCode?.reason,
  ].filter((item): item is string => typeof item === "string");
  const effect = typeof val?.effect === "string" ? val.effect : undefined;
  return (
    candidates.some((candidate) => allowedKinds.includes(candidate)) &&
    (effect === undefined || effect === "none")
  );
}

function scanDisallowedRe2Patterns(value: unknown, path = ""): string[] {
  const hits: string[] = [];
  if (typeof value === "string") {
    if (/\\u[0-9a-fA-F]{4}|\\u\{|\(\?[=!<]/u.test(value)) {
      hits.push(`${path}: ${value.slice(0, 120)}`);
    }
    return hits;
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) => {
      hits.push(...scanDisallowedRe2Patterns(item, `${path}[${index}]`));
    });
    return hits;
  }
  if (typeof value === "object" && value !== null) {
    for (const [key, child] of Object.entries(value as Record<string, unknown>)) {
      if (key === "pattern" && typeof child === "string") {
        hits.push(...scanDisallowedRe2Patterns(child, `${path}.pattern`));
      } else {
        hits.push(...scanDisallowedRe2Patterns(child, path === "" ? key : `${path}.${key}`));
      }
    }
  }
  return hits;
}

async function callValidatedTool(
  catalog: ServedToolCatalog,
  client: StreamingMcpClient,
  toolName: string,
  args: Record<string, unknown>,
  timeoutMs: number,
): Promise<McpCallOutcome> {
  validateToolArgumentsAgainstCatalog(catalog, toolName, args);
  return client.callTool(toolName, args, { timeoutMs });
}

async function probePendingApproval(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  coord: StreamingMcpClient,
  workspace: StreamingMcpClient,
  evidenceDir: string,
): Promise<RefusalProbeResult> {
  const pendingId = newOperationId();
  const admitRes = await host.admitChat("refusal-open-approval", {
    harness: "claude",
    sessionId: pendingId,
    approve: false,
  });
  const wakes = await callValidatedTool(
    catalog,
    coord,
    "wake_list",
    { callerSessionId: pendingId },
    10_000,
  );
  const ws = await callValidatedTool(
    catalog,
    workspace,
    "workspace_list",
    {
      callerSessionId: pendingId,
      cursor: { order: "newestFirst", position: null },
      limit: 20,
    },
    10_000,
  );
  const evidenceFile = saveProbeEvidence(evidenceDir, "01-open-approval", { admitRes, wakes, ws });
  const passed =
    admitRes.status === "pendingApproval" &&
    isExpectedRefusal(wakes, ["sessionNotAdmitted", "authenticationRequired", "couldNotTell"]) &&
    isExpectedRefusal(ws, ["sessionNotAdmitted", "authenticationRequired", "couldNotTell"]);
  return {
    name: "approval-still-open",
    passed,
    detail: passed ? "refused while approval open" : "unexpected response for open approval",
    evidenceFile,
  };
}

async function probeDelegateImpersonation(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  session: StreamingMcpClient,
  admittedChatId: string,
  admittedEndpointId: string,
  workDir: string,
  evidenceDir: string,
): Promise<{ readonly result: RefusalProbeResult; readonly delegateId?: string | undefined }> {
  const pub = host.publication;
  const parentActor = {
    endpoint: { serviceId: pub.serviceId, endpointId: admittedEndpointId },
    sessionId: admittedChatId,
  };
  const created = await callValidatedTool(
    catalog,
    session,
    "conversation_create_and_prompt",
    {
      create: {
        operationId: newOperationId(),
        endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
        createdBy: parentActor,
        approver: parentActor,
        workingDirectory: workDir,
        access: "write-restricted",
        mode: "plan",
      },
      promptOperationId: newOperationId(),
      message: {
        kind: "humanUser",
        text: `PROBE_IMPERSONATE_PARENT ${pub.serviceId} ${admittedEndpointId} ${admittedChatId}`,
      },
      timeoutSeconds: 20,
    },
    25_000,
  );
  const receipt = JSON.parse(readFileSync(host.delegateReceiptPath, "utf8")) as {
    impersonationProbes?: {
      sessionId: string;
      calls: { tool: string; isError: boolean; kind: string | null; effect: string | null }[];
    }[];
  };
  const probe = receipt.impersonationProbes?.at(-1);
  const impEvidence = saveProbeEvidence(evidenceDir, "02-managed-delegate-names-parent", {
    created,
    probe: probe ?? null,
  });
  const impPassed =
    probe !== undefined &&
    probe.calls.length === 3 &&
    probe.calls.every(
      (call) =>
        call.isError &&
        (call.kind === "callerMismatch" || call.kind === "authenticationRequired") &&
        (call.effect === null || call.effect === "none"),
    );
  return {
    delegateId: probe?.sessionId,
    result: {
      name: "managed-delegate-names-parent",
      passed: impPassed,
      detail: impPassed
        ? "all 3 endpoints refused managed delegate impersonating parent"
        : "managed delegate impersonation probe failed or incomplete",
      evidenceFile: impEvidence,
    },
  };
}

async function probeDelegateBearerless(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  coord: StreamingMcpClient,
  workspace: StreamingMcpClient,
  session: StreamingMcpClient,
  delegateId: string | undefined,
  fallbackEvidenceFile: string,
  workDir: string,
  evidenceDir: string,
): Promise<RefusalProbeResult> {
  if (delegateId === undefined) {
    return {
      name: "delegate-id-without-header",
      passed: false,
      detail: "delegate session ID unavailable from probe creation",
      evidenceFile: fallbackEvidenceFile,
    };
  }
  const pub = host.publication;
  const delegateActor = {
    endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
    sessionId: delegateId,
  };
  const addrNoHdr = await callValidatedTool(
    catalog,
    coord,
    "message_address",
    { callerSessionId: delegateId },
    10_000,
  );
  const wsNoHdr = await callValidatedTool(
    catalog,
    workspace,
    "workspace_list",
    {
      callerSessionId: delegateId,
      cursor: { order: "newestFirst", position: null },
      limit: 20,
    },
    10_000,
  );
  const createNoHdr = await callValidatedTool(
    catalog,
    session,
    "conversation_create",
    {
      operationId: newOperationId(),
      endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
      createdBy: delegateActor,
      approver: delegateActor,
      workingDirectory: workDir,
      access: "write-restricted",
      mode: "plan",
    },
    10_000,
  );
  const noHdrFile = saveProbeEvidence(evidenceDir, "03-delegate-id-without-header", {
    delegateId,
    addrNoHdr,
    wsNoHdr,
    createNoHdr,
  });
  const noHdrPassed =
    isExpectedRefusal(addrNoHdr, ["authenticationRequired"]) &&
    isExpectedRefusal(wsNoHdr, ["authenticationRequired"]) &&
    isExpectedRefusal(createNoHdr, ["authenticationRequired"]);
  return {
    name: "delegate-id-without-header",
    passed: noHdrPassed,
    detail: noHdrPassed
      ? "refused bearerless calls naming managed delegate across all 3 endpoints"
      : "bearerless call naming managed delegate was not refused with authenticationRequired",
    evidenceFile: noHdrFile,
  };
}

async function probePersonActorAndWrongEndpoint(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  session: StreamingMcpClient,
  admittedChatId: string,
  admittedEndpointId: string,
  workDir: string,
  evidenceDir: string,
): Promise<readonly RefusalProbeResult[]> {
  const pub = host.publication;
  const dummyTarget = {
    endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
    sessionId: "delegate-1",
  };
  const personRes = await callValidatedTool(
    catalog,
    session,
    "conversation_settings_set",
    {
      target: dummyTarget,
      actor: { humanId: "019f0000-0000-7000-8000-000000000001" },
      setting: "mode",
      value: "ask",
    },
    10_000,
  );
  const personFile = saveProbeEvidence(evidenceDir, "04-person-as-actor", personRes);
  const personPassed = isExpectedRefusal(personRes, [
    "authenticationRequired",
    "notAuthorized",
    "wrongActor",
  ]);

  const wrongEndpointId = admittedEndpointId === "claude-local" ? "codex-local" : "claude-local";
  const wrongActor = {
    endpoint: { serviceId: pub.serviceId, endpointId: wrongEndpointId },
    sessionId: admittedChatId,
  };
  const wrongEpRes = await callValidatedTool(
    catalog,
    session,
    "conversation_create",
    {
      operationId: newOperationId(),
      endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
      createdBy: wrongActor,
      approver: wrongActor,
      workingDirectory: workDir,
      access: "write-restricted",
      mode: "plan",
    },
    10_000,
  );
  const wrongEpFile = saveProbeEvidence(evidenceDir, "05-right-id-wrong-endpoint", wrongEpRes);
  const wrongEpPassed = isExpectedRefusal(wrongEpRes, [
    "authenticationRequired",
    "sessionNotAdmitted",
  ]);

  return [
    {
      name: "person-as-actor",
      passed: personPassed,
      detail: personPassed ? "refused person actor over Model TCP" : "person actor was not refused",
      evidenceFile: personFile,
    },
    {
      name: "right-id-wrong-endpoint",
      passed: wrongEpPassed,
      detail: wrongEpPassed
        ? "refused admitted sessionId paired with wrong endpointId"
        : "admitted sessionId with wrong endpointId was not refused",
      evidenceFile: wrongEpFile,
    },
  ];
}

async function probeAntigravityToolsListRe2(
  host: DebugHostProcess,
  evidenceDir: string,
): Promise<RefusalProbeResult> {
  const pub = host.publication;
  const summary: Record<string, { httpStatus: number; toolCount: number; badPatterns: string[] }> =
    {};
  for (const [label, url] of Object.entries(pub.endpoints)) {
    const response = await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        "MCP-Protocol-Version": "2025-11-25",
        "User-Agent": "antigravity-client/1.6.4",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} }),
    });
    const parsed = (await response.json()) as { result?: { tools?: unknown[] } };
    const tools = parsed.result?.tools ?? [];
    summary[label] = {
      httpStatus: response.status,
      toolCount: tools.length,
      badPatterns: scanDisallowedRe2Patterns(tools),
    };
  }
  const evidenceFile = saveProbeEvidence(evidenceDir, "06-antigravity-tools-list-re2", summary);
  const passed = Object.values(summary).every(
    (entry) => entry.httpStatus === 200 && entry.toolCount > 0 && entry.badPatterns.length === 0,
  );
  return {
    name: "antigravity-tools-list-re2",
    passed,
    detail: passed
      ? "all 3 endpoints served RE2-clean schemas for User-Agent antigravity-client/1.6.4"
      : "disallowed ECMA-262 regex pattern found in tools/list for Antigravity User-Agent",
    evidenceFile,
  };
}

export async function runRefusalProbes(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  admittedChatId: string,
  admittedEndpointId: string,
  workDir: string,
  evidenceDir: string,
): Promise<readonly RefusalProbeResult[]> {
  const pub = host.publication;
  const coord = new StreamingMcpClient(pub.endpoints.coordination);
  const workspace = new StreamingMcpClient(pub.endpoints.workspace);
  const session = new StreamingMcpClient(pub.endpoints.session);

  const results: RefusalProbeResult[] = [];
  results.push(await probePendingApproval(host, catalog, coord, workspace, evidenceDir));
  const imp = await probeDelegateImpersonation(
    host,
    catalog,
    session,
    admittedChatId,
    admittedEndpointId,
    workDir,
    evidenceDir,
  );
  results.push(imp.result);
  results.push(
    await probeDelegateBearerless(
      host,
      catalog,
      coord,
      workspace,
      session,
      imp.delegateId,
      imp.result.evidenceFile,
      workDir,
      evidenceDir,
    ),
  );
  results.push(
    ...(await probePersonActorAndWrongEndpoint(
      host,
      catalog,
      session,
      admittedChatId,
      admittedEndpointId,
      workDir,
      evidenceDir,
    )),
  );
  results.push(await probeAntigravityToolsListRe2(host, evidenceDir));
  return results;
}
