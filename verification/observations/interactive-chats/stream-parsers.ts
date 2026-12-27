import { classifyToolOutcome, tryParseJson } from "./outcome-classifier.ts";
import type { ClientKind, ObservedToolCall } from "./types.ts";

export { classifyToolOutcome };

export interface ParsedTurnStream {
  readonly sessionId?: string | undefined;
  readonly toolCalls: readonly ObservedToolCall[];
  readonly completed: boolean;
  readonly harnessError?: string | undefined;
}

const CLEAN_ENV_KEYS = ["HOME", "USER", "PATH", "TERM", "TMPDIR"] as const;

export function buildCleanClientEnv(
  sourceEnv: Readonly<Record<string, string | undefined>>,
  extra?: Readonly<Record<string, string>>,
): Record<string, string> {
  const clean: Record<string, string> = {};
  for (const key of CLEAN_ENV_KEYS) {
    const value = sourceEnv[key];
    if (value !== undefined && value !== "") {
      clean[key] = value;
    }
  }
  if (clean.TERM === undefined) {
    clean.TERM = "dumb";
  }
  if (extra !== undefined) {
    for (const [key, value] of Object.entries(extra)) {
      clean[key] = value;
    }
  }
  return clean;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function extractText(value: unknown): string {
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    return value
      .map((item) => {
        const rec = asRecord(item);
        if (rec !== undefined && typeof rec.text === "string") return rec.text;
        return typeof item === "string" ? item : JSON.stringify(item);
      })
      .join("\n");
  }
  if (value === undefined || value === null) return "";
  return JSON.stringify(value);
}

function isErrorFlagSet(rec: Record<string, unknown> | undefined): boolean {
  return rec?.is_error === true || rec?.isError === true;
}

export function normalizeMcpToolName(rawName: string): {
  readonly toolName: string;
  readonly serverName?: string | undefined;
} {
  const match = /^mcp__([^_]+(?:_[^_]+)*?)__(.+)$/u.exec(rawName);
  if (match !== null && match[1] !== undefined && match[2] !== undefined) {
    return { serverName: match[1], toolName: match[2] };
  }
  const agyMatch = /^mcp_(r_agent-router-(?:session|coordination|workspace))_(.+)$/u.exec(rawName);
  if (agyMatch !== null && agyMatch[1] !== undefined && agyMatch[2] !== undefined) {
    return { serverName: agyMatch[1], toolName: agyMatch[2] };
  }
  return { toolName: rawName };
}

function makeCallRecord(params: {
  readonly client: ClientKind;
  readonly turnIndex: number;
  readonly stepId: string;
  readonly rawToolName: string;
  readonly serverName?: string | undefined;
  readonly args: unknown;
  readonly rawResultText: string;
  readonly structuredContent?: unknown;
  readonly isError: boolean;
}): ObservedToolCall {
  const normalized = normalizeMcpToolName(params.rawToolName);
  const classified = classifyToolOutcome(
    params.rawResultText,
    params.structuredContent,
    params.isError,
    normalized.toolName,
  );
  return {
    turnIndex: params.turnIndex,
    stepId: params.stepId,
    client: params.client,
    toolName: normalized.toolName,
    serverName: params.serverName ?? normalized.serverName,
    arguments: params.args,
    isError: params.isError || classified.outcomeKind === "refused",
    structuredContent: classified.structured,
    rawResultText: params.rawResultText,
    outcomeKind: classified.outcomeKind,
    structuredKind: classified.structuredKind,
    refusalSummary: classified.refusalSummary,
  };
}

export function parseClaudeStreamLines(
  lines: readonly string[],
  stepId: string,
  turnIndex: number,
): ParsedTurnStream {
  let sessionId: string | undefined;
  let completed = false;
  let harnessError: string | undefined;
  const pendingUses = new Map<string, { name: string; input: unknown }>();
  const toolCalls: ObservedToolCall[] = [];

  for (const line of lines) {
    const event = asRecord(tryParseJson(line));
    if (event === undefined) continue;
    if (typeof event.session_id === "string" && event.session_id !== "") {
      sessionId = event.session_id;
    }
    const type = event.type;
    if (type === "assistant") {
      const content = asRecord(event.message)?.content;
      if (!Array.isArray(content)) continue;
      for (const block of content) {
        const b = asRecord(block);
        if (b?.type === "tool_use" && typeof b.id === "string" && typeof b.name === "string") {
          pendingUses.set(b.id, { name: b.name, input: b.input });
        }
      }
    } else if (type === "user") {
      const content = asRecord(event.message)?.content;
      if (!Array.isArray(content)) continue;
      for (const block of content) {
        const b = asRecord(block);
        if (b?.type !== "tool_result" || typeof b.tool_use_id !== "string") continue;
        const use = pendingUses.get(b.tool_use_id);
        if (use === undefined) continue;
        toolCalls.push(
          makeCallRecord({
            client: "claude",
            turnIndex,
            stepId,
            rawToolName: use.name,
            args: use.input,
            rawResultText: extractText(b.content),
            structuredContent: b.structuredContent ?? b.structured_content,
            isError: isErrorFlagSet(b),
          }),
        );
      }
    } else if (type === "result") {
      completed = true;
      if (isErrorFlagSet(event) || event.subtype === "error") {
        harnessError = extractText(event.result ?? event.error ?? "claude result error");
      }
    }
  }
  return { sessionId, toolCalls, completed, harnessError };
}

function readAgySessionId(event: Record<string, unknown>): string | undefined {
  for (const key of ["conversation_id", "conversationId", "session_id", "sessionId"]) {
    if (typeof event[key] === "string" && event[key] !== "") return event[key];
  }
  const nested = asRecord(event.data) ?? asRecord(event.init) ?? asRecord(event.step_update);
  if (nested !== undefined) return readAgySessionId(nested);
  return undefined;
}

type PendingAgyCall = {
  readonly name: string;
  readonly server?: string | undefined;
  readonly args: unknown;
};

function unwrapAgyMcpCall(
  rawName: string,
  server: string | undefined,
  args: unknown,
): PendingAgyCall {
  if (rawName === "call_mcp_tool") {
    const rec = asRecord(args);
    if (rec !== undefined && typeof rec.ToolName === "string") {
      return {
        name: rec.ToolName,
        server: typeof rec.ServerName === "string" ? rec.ServerName : server,
        args: rec.Arguments ?? {},
      };
    }
  }
  return { name: rawName, server, args };
}

function extractAgyToolInfoOutput(
  payload: Record<string, unknown>,
  toolInfo: Record<string, unknown> | undefined,
): { readonly rawOutput: unknown; readonly structured: unknown; readonly isErr: boolean } {
  const errObj = asRecord(toolInfo?.error) ?? asRecord(payload.tool_error);
  if (errObj !== undefined) {
    return {
      rawOutput: errObj.message ?? errObj,
      structured: undefined,
      isErr: true,
    };
  }
  const rawOutput =
    toolInfo?.output ??
    toolInfo?.result ??
    toolInfo?.response ??
    toolInfo?.content ??
    payload.tool_output ??
    payload.output ??
    payload.tool_result ??
    payload.tool_error;
  const outputRec = asRecord(rawOutput);
  const structured =
    toolInfo?.structuredContent ??
    toolInfo?.structured_content ??
    outputRec?.structuredContent ??
    outputRec?.structured_content;
  const isErr =
    isErrorFlagSet(toolInfo) ||
    isErrorFlagSet(payload) ||
    isErrorFlagSet(outputRec) ||
    payload.tool_error !== undefined;
  return { rawOutput, structured, isErr };
}

function collectAgyStepUpdateTool(
  payload: Record<string, unknown>,
  pending: Map<string, PendingAgyCall>,
  out: ObservedToolCall[],
  stepId: string,
  turnIndex: number,
): boolean {
  const stepType = typeof payload.step_type === "string" ? payload.step_type : "";
  const state = typeof payload.state === "string" ? payload.state.toUpperCase() : "";
  const toolInfo = asRecord(payload.tool_info);
  const rawToolName =
    typeof payload.tool_name === "string"
      ? payload.tool_name
      : typeof toolInfo?.name === "string"
        ? toolInfo.name
        : undefined;
  if (
    rawToolName === undefined ||
    (stepType !== "tool" &&
      stepType !== "tool_call" &&
      stepType !== "mcp_tool_call" &&
      toolInfo === undefined &&
      payload.tool_output === undefined)
  ) {
    return false;
  }
  const stepKey =
    typeof payload.step_index === "number"
      ? `step:${payload.step_index}`
      : `${rawToolName}:${pending.size}`;
  const rawArgs =
    toolInfo?.parameters ??
    toolInfo?.arguments ??
    toolInfo?.args ??
    payload.tool_args ??
    payload.arguments ??
    payload.args ??
    payload.input;
  const unwrapped = unwrapAgyMcpCall(
    rawToolName,
    typeof payload.server_name === "string" ? payload.server_name : undefined,
    typeof rawArgs === "string" ? (tryParseJson(rawArgs) ?? rawArgs) : rawArgs,
  );
  pending.set(stepKey, unwrapped);
  if (state === "DONE" || state === "ERROR") {
    const { rawOutput, structured, isErr } = extractAgyToolInfoOutput(payload, toolInfo);
    if (rawOutput !== undefined || state === "ERROR") {
      out.push(
        makeCallRecord({
          client: "antigravity",
          turnIndex,
          stepId,
          rawToolName: unwrapped.name,
          serverName: unwrapped.server,
          args: unwrapped.args,
          rawResultText: extractText(rawOutput ?? "tool step error"),
          structuredContent: structured,
          isError: state === "ERROR" || isErr,
        }),
      );
    }
  }
  return true;
}

function collectAgyLegacyCallAndResult(
  payload: Record<string, unknown>,
  pending: Map<string, PendingAgyCall>,
  out: ObservedToolCall[],
  stepId: string,
  turnIndex: number,
): void {
  const callObj =
    asRecord(payload.tool_call) ?? asRecord(payload.toolCall) ?? asRecord(payload.function_call);
  if (callObj !== undefined && typeof callObj.name === "string") {
    const id = typeof callObj.id === "string" ? callObj.id : `${callObj.name}:${pending.size}`;
    const server = typeof callObj.server === "string" ? callObj.server : undefined;
    pending.set(
      id,
      unwrapAgyMcpCall(callObj.name, server, callObj.args ?? callObj.arguments ?? callObj.input),
    );
  }
  const resultObj =
    asRecord(payload.tool_result) ??
    asRecord(payload.toolResult) ??
    asRecord(payload.function_response);
  if (resultObj === undefined) return;
  const id =
    typeof resultObj.id === "string"
      ? resultObj.id
      : typeof resultObj.tool_use_id === "string"
        ? resultObj.tool_use_id
        : "";
  const matched = pending.get(id);
  const name = matched?.name ?? (typeof resultObj.name === "string" ? resultObj.name : "unknown");
  const raw = extractText(
    resultObj.content ?? resultObj.output ?? resultObj.response ?? resultObj.error,
  );
  out.push(
    makeCallRecord({
      client: "antigravity",
      turnIndex,
      stepId,
      rawToolName: name,
      serverName: matched?.server,
      args: matched?.args ?? resultObj.arguments ?? {},
      rawResultText: raw,
      structuredContent: resultObj.structuredContent ?? resultObj.structured_content,
      isError: isErrorFlagSet(resultObj) || resultObj.error !== undefined,
    }),
  );
}

function collectAgyMessageBlocks(
  event: Record<string, unknown>,
  pending: Map<string, PendingAgyCall>,
  out: ObservedToolCall[],
  stepId: string,
  turnIndex: number,
): void {
  const messageContent = asRecord(event.message)?.content;
  if (!Array.isArray(messageContent)) return;
  for (const block of messageContent) {
    const b = asRecord(block);
    if (b?.type === "tool_use" && typeof b.id === "string" && typeof b.name === "string") {
      pending.set(b.id, unwrapAgyMcpCall(b.name, undefined, b.input));
    } else if (b?.type === "tool_result" && typeof b.tool_use_id === "string") {
      const use = pending.get(b.tool_use_id);
      if (use === undefined) continue;
      out.push(
        makeCallRecord({
          client: "antigravity",
          turnIndex,
          stepId,
          rawToolName: use.name,
          serverName: use.server,
          args: use.args,
          rawResultText: extractText(b.content),
          structuredContent: b.structuredContent ?? b.structured_content,
          isError: isErrorFlagSet(b),
        }),
      );
    }
  }
}

export function parseAgyStreamLines(
  lines: readonly string[],
  stepId: string,
  turnIndex: number,
): ParsedTurnStream {
  let sessionId: string | undefined;
  let completed = false;
  let harnessError: string | undefined;
  const pendingCalls = new Map<string, PendingAgyCall>();
  const toolCalls: ObservedToolCall[] = [];

  for (const line of lines) {
    if (/encountered invalid tool/iu.test(line)) {
      harnessError = `driver fault: ${line.slice(0, 200)}`;
    }
    const event = asRecord(tryParseJson(line));
    if (event === undefined) continue;
    const foundId = readAgySessionId(event);
    if (foundId !== undefined) sessionId = foundId;

    const type =
      typeof event.type === "string"
        ? event.type
        : typeof event.event === "string"
          ? event.event
          : "";
    if (type === "result" || type === "turn_complete" || type === "done") {
      completed = true;
      const resObj = asRecord(event.result) ?? event;
      const status = typeof resObj.status === "string" ? resObj.status.toUpperCase() : "";
      if (
        isErrorFlagSet(event) ||
        isErrorFlagSet(resObj) ||
        status === "ERROR" ||
        status === "FAILED"
      ) {
        harnessError = extractText(
          resObj.error ?? event.error ?? resObj.response ?? "antigravity result error",
        );
      }
      continue;
    }
    const payload =
      asRecord(event.step_update) ?? asRecord(event.step) ?? asRecord(event.data) ?? event;
    if (collectAgyStepUpdateTool(payload, pendingCalls, toolCalls, stepId, turnIndex)) continue;
    collectAgyLegacyCallAndResult(payload, pendingCalls, toolCalls, stepId, turnIndex);
    collectAgyMessageBlocks(event, pendingCalls, toolCalls, stepId, turnIndex);
  }
  return { sessionId, toolCalls, completed, harnessError };
}

export function parseCodexStreamLines(
  lines: readonly string[],
  stepId: string,
  turnIndex: number,
): ParsedTurnStream {
  let sessionId: string | undefined;
  let completed = false;
  let harnessError: string | undefined;
  const toolCalls: ObservedToolCall[] = [];

  for (const line of lines) {
    const event = asRecord(tryParseJson(line));
    if (event === undefined) continue;
    if (event.type === "thread.started" && typeof event.thread_id === "string") {
      sessionId = event.thread_id;
    } else if (event.type === "item.completed") {
      const item = asRecord(event.item);
      if (item?.type !== "mcp_tool_call" || typeof item.tool !== "string") continue;
      const resultRec = asRecord(item.result);
      const errorRec = asRecord(item.error);
      const rawText =
        errorRec !== undefined
          ? extractText(errorRec.message ?? errorRec)
          : extractText(resultRec?.content ?? item.result ?? "");
      toolCalls.push(
        makeCallRecord({
          client: "codex",
          turnIndex,
          stepId,
          rawToolName: item.tool,
          serverName: typeof item.server === "string" ? item.server : undefined,
          args: item.arguments,
          rawResultText: rawText,
          structuredContent: resultRec?.structured_content ?? resultRec?.structuredContent,
          isError: item.status === "failed" || errorRec !== undefined || isErrorFlagSet(resultRec),
        }),
      );
    } else if (event.type === "turn.completed") {
      completed = true;
    } else if (event.type === "turn.failed" || event.type === "error") {
      completed = true;
      harnessError = extractText(event.error ?? event.message ?? "codex turn failed");
    }
  }
  return { sessionId, toolCalls, completed, harnessError };
}
