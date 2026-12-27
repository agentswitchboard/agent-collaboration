import type { ObservedToolCall } from "./types.ts";

export interface ClassifiedOutcome {
  readonly outcomeKind: ObservedToolCall["outcomeKind"];
  readonly structuredKind?: string | undefined;
  readonly refusalSummary?: string | undefined;
  readonly structured?: unknown;
}

const DRIVER_FAULT_KINDS = new Set([
  "invalidInput",
  "invalidArguments",
  "invalidParams",
  "invalidRequest",
  "validationError",
  "schemaValidation",
]);

const REFUSAL_KINDS = new Set([
  "refused",
  "authenticationRequired",
  "notAuthorized",
  "sessionNotAdmitted",
  "callerMismatch",
  "creatorNotAllowed",
  "wrongActor",
  "centralUnavailable",
  "noCentralLink",
  "transportUnavailable",
  "unsupportedCapability",
  "unknownSession",
  "invalidAddress",
  "notFound",
  "conflict",
  "sessionClosed",
  "sessionArchived",
  "failed",
  "unavailable",
  "caller",
]);

const POSITIVE_SESSION_KINDS = new Set([
  "created",
  "prompt",
  "completed",
  "pending",
  "loaded",
  "settled",
  "closed",
  "reopened",
  "inProgress",
  "accepted",
]);

const TOOL_SUCCESS_PROSE_PATTERNS: Readonly<Record<string, RegExp>> = {
  wake_list:
    /^(?:No wakes\.$|Wakes?:|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\s+·)/u,
  message_address: /^Address:\s+/u,
  message_send:
    /^(?:In outbox\.(?:\s|$)|In outbox as request\s+[0-9a-f-]{36}|Delivered|Sent message)/u,
  message_inbox: /^(?:No (?:current )?messages\.|Inbox:|Messages?:|[0-9]+ message)/u,
  area_create: /^Created:\s*area\s+[0-9a-f-]{36}/u,
  thread_create: /^Created:\s*thread\s+[0-9a-f-]{36}/u,
  thread_post: /^(?:In outbox as request\s+[0-9a-f-]{36}|Posted|Created:\s*post)/u,
  workspace_list: /^(?:Items on this page:\s*[0-9]+|Workspaces?:|No workspaces\.)/u,
  wake_send:
    /^(?:Arranged wake\s+[0-9a-f-]{36}|Created wake\s+[0-9a-f-]{36}|Wake\s+[0-9a-f-]{36}\s+created)/u,
  wake_cancel: /^(?:Cancelled wake\s+[0-9a-f-]{36}|Wake\s+[0-9a-f-]{36}\s+cancelled)/u,
  approval_list: /^(?:No (?:pending )?approval(?: request)?s(?: on this page)?\.?|Approvals?:)/u,
};

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

export function tryParseJson(text: string): unknown {
  const trimmed = text.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return undefined;
  try {
    return JSON.parse(trimmed);
  } catch {
    return undefined;
  }
}

function looksLikeSchemaOrHarnessFault(text: string): boolean {
  return /unknown field|missing field|invalid type|failed to deserialize|invalid params|schema|encountered invalid tool|is not enabled for server|invalid tool call error|declaring permissions/iu.test(
    text,
  );
}

function looksLikeProseRefusal(text: string): boolean {
  return /^(?:Caller not admitted|This Mac could not verify that the reported session exists|Refused|Authentication required|Not authorized|Cannot |Unable to |Error:|Session .* not admitted)|codex-router session admit|authenticationRequired|sessionNotAdmitted/iu.test(
    text.trim(),
  );
}

interface ExtractedEnvelope {
  readonly kind?: string | undefined;
  readonly isRefusal: boolean;
  readonly isDriverFault: boolean;
  readonly message?: string | undefined;
}

function inspectStructuredEnvelope(rec: Record<string, unknown>): ExtractedEnvelope {
  const status = typeof rec.status === "string" ? rec.status : undefined;
  const kind = typeof rec.kind === "string" ? rec.kind : undefined;
  const mcpResult = typeof rec.mcpResult === "string" ? rec.mcpResult : undefined;
  const valueObj = asRecord(rec.value);
  const valueKind = typeof valueObj?.kind === "string" ? valueObj.kind : undefined;
  const valueReason = typeof valueObj?.reason === "string" ? valueObj.reason : undefined;
  const refusal = asRecord(rec.refusal);
  const refusalKind = typeof refusal?.kind === "string" ? refusal.kind : undefined;
  const resultObj = asRecord(rec.result);
  const resultState = typeof resultObj?.state === "string" ? resultObj.state : undefined;
  const resultKind = typeof resultObj?.kind === "string" ? resultObj.kind : undefined;
  const resultCode = asRecord(resultObj?.code);
  const resultCodeKind = typeof resultCode?.kind === "string" ? resultCode.kind : undefined;
  const resultCodeReason = typeof resultCode?.reason === "string" ? resultCode.reason : undefined;

  const candidateKinds = [kind, valueKind, refusalKind, resultCodeKind].filter(
    (item): item is string => item !== undefined,
  );
  const driverFaultKind = candidateKinds.find((item) => DRIVER_FAULT_KINDS.has(item));
  const message =
    typeof rec.message === "string"
      ? rec.message
      : typeof valueObj?.message === "string"
        ? valueObj.message
        : typeof refusal?.message === "string"
          ? refusal.message
          : typeof resultCode?.message === "string"
            ? resultCode.message
            : typeof rec.text === "string"
              ? rec.text
              : (valueReason ?? resultCodeReason);

  if (driverFaultKind !== undefined) {
    return { kind: driverFaultKind, isRefusal: false, isDriverFault: true, message };
  }

  const effectiveKind =
    kind === "refused" && valueKind !== undefined
      ? valueKind
      : (resultState === "refused" || resultKind === "refused") && resultCodeKind !== undefined
        ? resultCodeKind
        : (kind ?? refusalKind ?? resultCodeKind ?? resultKind ?? status);

  const isRefusal =
    mcpResult === "error" ||
    status === "refused" ||
    kind === "refused" ||
    resultState === "refused" ||
    resultKind === "refused" ||
    refusalKind !== undefined ||
    (kind !== undefined && REFUSAL_KINDS.has(kind)) ||
    (valueKind !== undefined && REFUSAL_KINDS.has(valueKind));

  return { kind: effectiveKind, isRefusal, isDriverFault: false, message };
}

function isPositiveWorkspaceResult(rec: Record<string, unknown>): boolean {
  const resultObj = asRecord(rec.result);
  if (resultObj !== undefined) {
    if (resultObj.state === "inOutbox" && typeof resultObj.requestId === "string") return true;
    if (resultObj.state === "answered") {
      const outerReply = asRecord(resultObj.reply);
      const innerReply = asRecord(outerReply?.reply);
      const innerResult = asRecord(innerReply?.result);
      if (innerResult?.kind === "done") return true;
    }
  }
  return Array.isArray(rec.workspaces);
}

function isPositiveSessionResult(rec: Record<string, unknown>): boolean {
  if (typeof rec.kind === "string" && POSITIVE_SESSION_KINDS.has(rec.kind)) return true;
  if (rec.admission === "admitted" && asRecord(rec.operation) !== undefined) return true;
  if (asRecord(rec.effectiveSettings) !== undefined) return true;
  if (asRecord(rec.output) !== undefined || asRecord(rec.settlement) !== undefined) return true;
  return asRecord(rec.conversation) !== undefined;
}

function isPositiveStructuredSuccess(rec: Record<string, unknown>): boolean {
  if (rec.kind === "returned" && rec.value !== undefined) return true;
  if (typeof rec.machineId === "string" && typeof rec.sessionId === "string") return true;
  if (isPositiveWorkspaceResult(rec)) return true;
  if (isPositiveSessionResult(rec)) return true;
  if (Array.isArray(rec.items) || Array.isArray(rec.wakes) || Array.isArray(rec.messages)) {
    return true;
  }
  return asRecord(rec.address) !== undefined;
}

function isPositiveProseSuccess(toolName: string | undefined, rawResultText: string): boolean {
  if (toolName === undefined) return false;
  const pattern = TOOL_SUCCESS_PROSE_PATTERNS[toolName];
  if (pattern === undefined) return false;
  return pattern.test(rawResultText.trim());
}

export function classifyToolOutcome(
  rawResultText: string,
  structuredContent: unknown,
  isErrorFlag: boolean,
  toolName?: string,
): ClassifiedOutcome {
  const parsed = structuredContent ?? tryParseJson(rawResultText);
  const rec = asRecord(parsed);

  if (rec !== undefined) {
    const env = inspectStructuredEnvelope(rec);
    if (env.isDriverFault) {
      const label = env.kind ?? "invalidArguments";
      const summary =
        env.message !== undefined
          ? `${label}: ${env.message}`
          : `${label}: ${rawResultText.slice(0, 160)}`;
      return {
        outcomeKind: "driverFault",
        structuredKind: env.kind,
        refusalSummary: summary,
        structured: parsed,
      };
    }
    if (isErrorFlag || env.isRefusal) {
      if (isErrorFlag && env.kind === undefined && looksLikeSchemaOrHarnessFault(rawResultText)) {
        return {
          outcomeKind: "driverFault",
          structuredKind: "schemaError",
          refusalSummary: `schemaError: ${rawResultText.slice(0, 160)}`,
          structured: parsed,
        };
      }
      const label = env.kind ?? "error";
      const summary = env.message !== undefined ? `${label}: ${env.message}` : label;
      return {
        outcomeKind: "refused",
        structuredKind: env.kind,
        refusalSummary: summary,
        structured: parsed,
      };
    }
    if (isPositiveStructuredSuccess(rec)) {
      return { outcomeKind: "worked", structuredKind: env.kind, structured: parsed };
    }
    return {
      outcomeKind: "unknown",
      structuredKind: env.kind,
      refusalSummary: `unrecognized structured response: ${rawResultText.slice(0, 160)}`,
      structured: parsed,
    };
  }

  if (looksLikeSchemaOrHarnessFault(rawResultText)) {
    return {
      outcomeKind: "driverFault",
      structuredKind: "harnessError",
      refusalSummary: `driverFault: ${rawResultText.slice(0, 160)}`,
    };
  }
  if (isErrorFlag || looksLikeProseRefusal(rawResultText)) {
    const trimmed = rawResultText.trim();
    return {
      outcomeKind: "refused",
      refusalSummary: trimmed === "" ? "error" : trimmed.slice(0, 160),
    };
  }
  if (isPositiveProseSuccess(toolName, rawResultText)) {
    return { outcomeKind: "worked" };
  }
  return {
    outcomeKind: "unknown",
    refusalSummary: `unrecognized tool output: ${rawResultText.trim().slice(0, 160)}`,
  };
}
