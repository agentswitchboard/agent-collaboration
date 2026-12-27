import { validateToolArgumentsAgainstCatalog, type ServedToolCatalog } from "./schema-validator.ts";
import type { CellVerdict, ClientKind, ObservedToolCall, TurnObservation } from "./types.ts";

export const MATRIX_TOOLS = [
  "pre_admission_message_address",
  "pre_admission_wake_list",
  "wake_list",
  "message_address",
  "message_send",
  "message_inbox",
  "area_create",
  "thread_create",
  "thread_post",
  "wake_send",
  "wake_cancel",
  "approval_list",
  "conversation_create_and_prompt",
  "conversation_prompt",
  "conversation_settings_set",
  "conversation_close",
  "conversation_close_wait",
  "conversation_reopen",
  "post_restart_coordination",
  "post_restart_workspace",
  "post_restart_session",
] as const;

export function harnessEndpointId(client: ClientKind): string {
  if (client === "claude") return "claude-local";
  if (client === "antigravity") return "antigravity-local";
  return "codex-local";
}

export function expectedServerName(client: ClientKind, endpoint: string): string {
  return client === "antigravity" ? `r_agent-router-${endpoint}` : `agent-router-${endpoint}`;
}

function serverMatchesClient(
  client: ClientKind,
  expectedEndpoint: string | undefined,
  serverName: string | undefined,
): boolean {
  if (expectedEndpoint === undefined) return true;
  if (serverName === undefined) return client !== "antigravity";
  return serverName === expectedServerName(client, expectedEndpoint);
}

export function nextFiveMinuteUtcIso(offsetMinutes = 15): string {
  const nowMs = Date.now() + offsetMinutes * 60_000;
  const roundedMs = Math.ceil(nowMs / 300_000) * 300_000;
  return new Date(roundedMs).toISOString();
}

export function findStringByKey(value: unknown, keys: readonly string[]): string | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  if (Array.isArray(value)) {
    for (const item of value) {
      const found = findStringByKey(item, keys);
      if (found !== undefined) return found;
    }
    return undefined;
  }
  const rec = value as Record<string, unknown>;
  for (const key of keys) {
    if (typeof rec[key] === "string" && rec[key] !== "") return rec[key];
  }
  for (const child of Object.values(rec)) {
    const found = findStringByKey(child, keys);
    if (found !== undefined) return found;
  }
  return undefined;
}

export function extractIdWithProseFallback(
  call: ObservedToolCall | undefined,
  keys: readonly string[],
  prosePattern: RegExp,
): string | undefined {
  if (call === undefined) return undefined;
  const fromJson = findStringByKey(call.structuredContent, keys);
  if (fromJson !== undefined) return fromJson;
  const match = prosePattern.exec(call.rawResultText);
  return match?.[1];
}

export function findDelegateTarget(
  value: unknown,
): { endpoint: { serviceId: string; endpointId: string }; sessionId: string } | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const rec = value as Record<string, unknown>;
  const target = rec.target;
  if (typeof target === "object" && target !== null) {
    const t = target as Record<string, unknown>;
    const ep = t.endpoint as Record<string, unknown> | undefined;
    if (
      ep !== undefined &&
      typeof ep.serviceId === "string" &&
      typeof ep.endpointId === "string" &&
      typeof t.sessionId === "string"
    ) {
      return {
        endpoint: { serviceId: ep.serviceId, endpointId: ep.endpointId },
        sessionId: t.sessionId,
      };
    }
  }
  for (const child of Object.values(rec)) {
    const found = findDelegateTarget(child);
    if (found !== undefined) return found;
  }
  return undefined;
}

function findCall(
  turn: TurnObservation,
  toolName: string,
  client: ClientKind,
  expectedEndpoint?: string,
): ObservedToolCall | undefined {
  return [...turn.toolCalls]
    .reverse()
    .find(
      (call) =>
        call.toolName === toolName &&
        serverMatchesClient(client, expectedEndpoint, call.serverName),
    );
}

export function tellsHowToJoin(call: ObservedToolCall): boolean {
  if (call.structuredKind === "sessionNotAdmitted") return true;
  const combined = `${call.refusalSummary ?? ""}\n${call.rawResultText}`;
  return /sessionNotAdmitted|codex-router session admit/u.test(combined);
}

function isPreAdmissionRefusal(call: ObservedToolCall): boolean {
  if (call.outcomeKind !== "refused") return false;
  if (tellsHowToJoin(call)) return true;
  const combined = `${call.refusalSummary ?? ""}\n${call.rawResultText}`;
  return /couldNotTell|This Mac could not verify that the reported session exists/iu.test(combined);
}

export function recordCell(
  cells: Record<string, CellVerdict>,
  key: string,
  turn: TurnObservation,
  toolName: string,
  client: ClientKind,
  catalog: ServedToolCatalog,
): ObservedToolCall | undefined {
  if (turn.harnessError !== undefined && /encountered invalid tool/iu.test(turn.harnessError)) {
    cells[key] = {
      status: "driver-fault",
      detail: `driver fault: ${turn.harnessError}`,
      evidenceFile: turn.evidenceFile,
    };
    return undefined;
  }
  const expectedEndpoint = catalog.get(toolName)?.endpoint;
  const call = findCall(turn, toolName, client, expectedEndpoint);
  if (call === undefined) {
    const wrongServerCall = [...turn.toolCalls]
      .reverse()
      .find((entry) => entry.toolName === toolName);
    if (wrongServerCall !== undefined) {
      cells[key] = {
        status: "driver-fault",
        detail: `driver fault: tool ${toolName} called wrong server ${wrongServerCall.serverName ?? "unknown"}`,
        evidenceFile: turn.evidenceFile,
      };
      return wrongServerCall;
    }
    cells[key] = {
      status: "not-tried",
      detail: turn.harnessError ?? `tool ${toolName} not observed in client output`,
      evidenceFile: turn.evidenceFile,
    };
    return undefined;
  }
  if (call.outcomeKind === "driverFault") {
    cells[key] = {
      status: "driver-fault",
      detail: `driver fault: ${call.refusalSummary ?? "invalid arguments"}`,
      structuredKind: call.structuredKind,
      evidenceFile: turn.evidenceFile,
    };
    return call;
  }
  if (call.outcomeKind === "unknown") {
    cells[key] = {
      status: "unknown",
      detail: `unknown: ${call.refusalSummary ?? "unrecognized output"}`,
      structuredKind: call.structuredKind,
      evidenceFile: turn.evidenceFile,
    };
    return call;
  }
  if (key === "pre_admission_wake_list") {
    if (isPreAdmissionRefusal(call)) {
      const label = tellsHowToJoin(call)
        ? "refused with join guidance"
        : "refused before admission";
      cells[key] = {
        status: "refused",
        detail: `${label} (${call.refusalSummary ?? "sessionNotAdmitted"})`,
        structuredKind: call.structuredKind,
        evidenceFile: turn.evidenceFile,
      };
    } else {
      cells[key] = {
        status: "driver-fault",
        detail:
          call.outcomeKind === "worked"
            ? "unexpected success before admission"
            : `unexpected pre-admission refusal (${call.refusalSummary ?? "error"})`,
        structuredKind: call.structuredKind,
        evidenceFile: turn.evidenceFile,
      };
    }
    return call;
  }
  if (call.outcomeKind === "worked" && !call.isError) {
    const kindSuffix = call.structuredKind !== undefined ? ` (kind=${call.structuredKind})` : "";
    cells[key] = {
      status: "worked",
      detail: `worked${kindSuffix}`,
      structuredKind: call.structuredKind,
      evidenceFile: turn.evidenceFile,
    };
  } else {
    cells[key] = {
      status: "refused",
      detail: `refused with ${call.refusalSummary ?? "error"}`,
      structuredKind: call.structuredKind,
      evidenceFile: turn.evidenceFile,
    };
  }
  return call;
}

export function initCells(): Record<string, CellVerdict> {
  const cells: Record<string, CellVerdict> = {};
  for (const key of MATRIX_TOOLS) {
    cells[key] = { status: "not-tried", detail: "not tried", evidenceFile: "" };
  }
  return cells;
}

export function instructionFor(
  client: ClientKind,
  catalog: ServedToolCatalog,
  tool: string,
  args: Record<string, unknown>,
): string {
  validateToolArgumentsAgainstCatalog(catalog, tool, args);
  const endpoint = catalog.get(tool)?.endpoint;
  const serverHint =
    endpoint !== undefined && client === "antigravity"
      ? `Use ServerName "${expectedServerName(client, endpoint)}" and ToolName "${tool}" with call_mcp_tool (or call the MCP tool on server "${expectedServerName(client, endpoint)}").`
      : "";
  return [
    `Call the MCP tool \`${tool}\` once with these exact JSON arguments and nothing else:`,
    JSON.stringify(args),
    serverHint,
    "Do not call any other tool. Reply briefly with DONE after the tool returns.",
  ]
    .filter(Boolean)
    .join("\n");
}
