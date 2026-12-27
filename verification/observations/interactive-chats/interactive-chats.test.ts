import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { writeAdmitRequestAndWait } from "./host-driver.ts";
import { tellsHowToJoin } from "./journey-steps.ts";
import { validateToolArgumentsAgainstCatalog, type ServedToolSchema } from "./schema-validator.ts";
import {
  buildCleanClientEnv,
  classifyToolOutcome,
  parseAgyStreamLines,
  parseClaudeStreamLines,
  parseCodexStreamLines,
} from "./stream-parsers.ts";
import { assertIsolatedPlainMcpUrl } from "./types.ts";

test("run.ts --help prints usage and exits 0", () => {
  const entry = fileURLToPath(new URL("./run.ts", import.meta.url));
  const result = spawnSync(process.execPath, [entry, "--help"], { encoding: "utf8" });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  assert.match(
    result.stdout,
    /usage: node verification\/observations\/interactive-chats\/run\.ts PLAN\.json/u,
  );
});

test("assertIsolatedPlainMcpUrl rejects protected ports and schemaPatterns query", () => {
  assert.equal(
    assertIsolatedPlainMcpUrl("http://127.0.0.1:51234/mcp/coordination", "/mcp/coordination"),
    "http://127.0.0.1:51234/mcp/coordination",
  );
  for (const bad of [
    "http://127.0.0.1:19741/mcp/coordination",
    "http://127.0.0.1:19742/mcp/coordination",
    "http://127.0.0.1:19743/mcp/coordination",
    "http://127.0.0.1:51234/mcp/coordination?schemaPatterns=re2",
    "http://localhost:51234/mcp/coordination",
    "https://127.0.0.1:51234/mcp/coordination",
  ]) {
    assert.throws(() => assertIsolatedPlainMcpUrl(bad, "/mcp/coordination"), bad);
  }
});

test("buildCleanClientEnv retains only clean allowlisted variables", () => {
  const clean = buildCleanClientEnv({
    HOME: "/Users/test",
    USER: "test",
    PATH: "/usr/bin:/bin",
    TERM: "xterm-256color",
    TMPDIR: "/tmp",
    SWITCHBOARD_SESSION_ID: "secret-should-drop",
    CLAUDE_CODE_SESSION_ID: "drop-me",
    CODEX_THREAD_ID: "drop-me",
    ANTIGRAVITY_CONVERSATION_ID: "drop-me",
    ANTHROPIC_AUTH_TOKEN: "drop-me",
  });
  assert.deepEqual(clean, {
    HOME: "/Users/test",
    USER: "test",
    PATH: "/usr/bin:/bin",
    TERM: "xterm-256color",
    TMPDIR: "/tmp",
  });
});

test("parseClaudeStreamLines reads tool_use and tool_result directly and ignores prose", () => {
  const lines = [
    JSON.stringify({ type: "system", subtype: "init", session_id: "claude-sess-1" }),
    JSON.stringify({
      type: "assistant",
      message: {
        content: [
          { type: "text", text: "Everything worked!" },
          {
            type: "tool_use",
            id: "tu_1",
            name: "mcp__agent-router-coordination__message_address",
            input: { callerSessionId: "claude-sess-1" },
          },
        ],
      },
    }),
    JSON.stringify({
      type: "user",
      message: {
        content: [
          {
            type: "tool_result",
            tool_use_id: "tu_1",
            is_error: true,
            content: JSON.stringify({
              kind: "authenticationRequired",
              stage: "authentication",
              effect: "none",
              message: "token required",
            }),
          },
        ],
      },
    }),
    JSON.stringify({ type: "result", subtype: "success", is_error: false }),
  ];
  const parsed = parseClaudeStreamLines(lines, "step1", 1);
  assert.equal(parsed.sessionId, "claude-sess-1");
  assert.equal(parsed.completed, true);
  assert.equal(parsed.toolCalls.length, 1);
  assert.equal(parsed.toolCalls[0]?.toolName, "message_address");
  assert.equal(parsed.toolCalls[0]?.serverName, "agent-router-coordination");
  assert.equal(parsed.toolCalls[0]?.outcomeKind, "refused");
  assert.match(parsed.toolCalls[0]?.refusalSummary ?? "", /authenticationRequired/u);
});

test("parseAgyStreamLines extracts conversation_id and tool call outcomes", () => {
  const lines = [
    JSON.stringify({ type: "init", conversation_id: "agy-conv-42" }),
    JSON.stringify({
      type: "step_update",
      step: {
        tool_call: {
          id: "c1",
          server: "debug-router-workspace",
          name: "workspace_list",
          args: { callerSessionId: "agy-conv-42" },
        },
      },
    }),
    JSON.stringify({
      type: "step_update",
      step: {
        tool_result: {
          id: "c1",
          name: "workspace_list",
          content: JSON.stringify({ workspaces: [{ workspaceId: "ws-1" }] }),
          is_error: false,
        },
      },
    }),
    JSON.stringify({ type: "result", status: "SUCCESS" }),
  ];
  const parsed = parseAgyStreamLines(lines, "step2", 2);
  assert.equal(parsed.sessionId, "agy-conv-42");
  assert.equal(parsed.completed, true);
  assert.equal(parsed.toolCalls.length, 1);
  assert.equal(parsed.toolCalls[0]?.toolName, "workspace_list");
  assert.equal(parsed.toolCalls[0]?.outcomeKind, "worked");
});

test("parseCodexStreamLines extracts thread_id and mcp_tool_call items", () => {
  const lines = [
    JSON.stringify({ type: "thread.started", thread_id: "codex-thread-99" }),
    JSON.stringify({
      type: "item.completed",
      item: {
        type: "mcp_tool_call",
        server: "agent-router-coordination",
        tool: "approval_list",
        arguments: { callerSessionId: "codex-thread-99" },
        status: "completed",
        result: {
          structured_content: { items: [] },
          content: [{ type: "text", text: "No pending approvals" }],
        },
      },
    }),
    JSON.stringify({ type: "turn.completed" }),
  ];
  const parsed = parseCodexStreamLines(lines, "step3", 3);
  assert.equal(parsed.sessionId, "codex-thread-99");
  assert.equal(parsed.completed, true);
  assert.equal(parsed.toolCalls.length, 1);
  assert.equal(parsed.toolCalls[0]?.toolName, "approval_list");
  assert.equal(parsed.toolCalls[0]?.outcomeKind, "worked");
});

test("writeAdmitRequestAndWait writes request JSON and reads host result JSON", async () => {
  const dir = mkdtempSync(join(tmpdir(), "admit-dir-test-"));
  try {
    setTimeout(() => {
      const req = JSON.parse(readFileSync(join(dir, "chat-a.json"), "utf8")) as {
        harness: string;
        sessionId: string;
        approve?: boolean;
      };
      assert.equal(req.harness, "codex");
      assert.equal(req.sessionId, "sess-1");
      assert.equal(req.approve, false);
      writeFileSync(
        join(dir, "chat-a.result.json"),
        JSON.stringify({
          status: "pendingApproval",
          approvalId: "019f0000-0000-7000-8000-000000000777",
          sessionId: "sess-1",
          workspaceId: "ws-1",
          harness: "codex",
          endpointId: "codex-local",
        }),
      );
    }, 30);

    const result = await writeAdmitRequestAndWait(
      dir,
      "chat-a",
      { harness: "codex", sessionId: "sess-1", approve: false },
      5_000,
    );
    assert.equal(result.status, "pendingApproval");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("validateToolArgumentsAgainstCatalog catches schema mismatches as driver faults", () => {
  const catalog = new Map<string, ServedToolSchema>([
    [
      "conversation_settings_set",
      {
        endpoint: "session",
        name: "conversation_settings_set",
        inputSchema: {
          type: "object",
          additionalProperties: false,
          required: ["target", "actor", "setting", "value"],
          properties: {
            target: { type: "object" },
            actor: { type: "object" },
            setting: { type: "string" },
            value: { type: "string" },
          },
        },
      },
    ],
    [
      "workspace_list",
      {
        endpoint: "workspace",
        name: "workspace_list",
        inputSchema: {
          type: "object",
          additionalProperties: false,
          required: ["callerSessionId", "cursor", "limit"],
          properties: {
            callerSessionId: { type: "string" },
            cursor: {
              type: "object",
              additionalProperties: false,
              required: ["order", "position"],
              properties: {
                order: { type: "string" },
                position: { type: ["integer", "null"] },
              },
            },
            limit: { type: "integer" },
          },
        },
      },
    ],
  ]);

  validateToolArgumentsAgainstCatalog(catalog, "conversation_settings_set", {
    target: {},
    actor: {},
    setting: "mode",
    value: "ask",
  });
  assert.throws(
    () =>
      validateToolArgumentsAgainstCatalog(catalog, "conversation_settings_set", {
        target: {},
        actor: {},
        settings: { mode: "ask" },
      }),
    /driver fault/u,
  );
  validateToolArgumentsAgainstCatalog(catalog, "workspace_list", {
    callerSessionId: "sess-1",
    cursor: { order: "newestFirst", position: null },
    limit: 20,
  });
  assert.throws(
    () => validateToolArgumentsAgainstCatalog(catalog, "workspace_list", { callerSessionId: "s" }),
    /driver fault.*cursor/u,
  );
});

test("classifyToolOutcome separates worked, refused, and driverFault and checks join guidance", () => {
  const worked = classifyToolOutcome("", { kind: "created", target: {} }, false);
  assert.equal(worked.outcomeKind, "worked");
  assert.equal(worked.structuredKind, "created");

  const softRefusal = classifyToolOutcome(
    "",
    { kind: "authenticationRequired", effect: "none" },
    false,
  );
  assert.equal(softRefusal.outcomeKind, "refused");
  assert.equal(softRefusal.structuredKind, "authenticationRequired");

  const schemaFault = classifyToolOutcome(
    "missing field `cursor`",
    { kind: "invalidInput", message: "missing field cursor" },
    true,
  );
  assert.equal(schemaFault.outcomeKind, "driverFault");

  assert.equal(
    tellsHowToJoin({
      turnIndex: 1,
      stepId: "pre_admission_wake_list",
      client: "claude",
      toolName: "wake_list",
      arguments: {},
      isError: true,
      rawResultText: "Run codex-router session admit",
      outcomeKind: "refused",
      structuredKind: "sessionNotAdmitted",
    }),
    true,
  );
  assert.equal(
    tellsHowToJoin({
      turnIndex: 1,
      stepId: "pre_admission_wake_list",
      client: "claude",
      toolName: "wake_list",
      arguments: {},
      isError: true,
      rawResultText: "token required",
      outcomeKind: "refused",
      structuredKind: "authenticationRequired",
    }),
    false,
  );
});

const MSG_REFUSAL = { kind: "refused", value: { kind: "caller", reason: "couldNotTell" } };
const WAKE_REFUSAL = { kind: "refused", value: { kind: "sessionNotAdmitted" } };
const BOARD_REFUSAL = {
  result: { state: "refused", code: { kind: "caller", reason: "couldNotTell" } },
  text: "Caller not admitted: the Router could not tell which session is calling.",
};

test("Claude non-isError refusals of message_send, wake_list, and board tools classify as refused and unknown prose as unknown", () => {
  const claudeLines = [
    JSON.stringify({ type: "system", subtype: "init", session_id: "c-1" }),
    JSON.stringify({
      type: "assistant",
      message: {
        content: [
          {
            type: "tool_use",
            id: "1",
            name: "mcp__agent-router-coordination__message_send",
            input: {},
          },
          {
            type: "tool_use",
            id: "2",
            name: "mcp__agent-router-coordination__wake_list",
            input: {},
          },
          {
            type: "tool_use",
            id: "3",
            name: "mcp__agent-router-workspace__area_create",
            input: {},
          },
          {
            type: "tool_use",
            id: "4",
            name: "mcp__agent-router-coordination__message_send",
            input: {},
          },
          {
            type: "tool_use",
            id: "5",
            name: "mcp__agent-router-workspace__area_create",
            input: {},
          },
        ],
      },
    }),
    JSON.stringify({
      type: "user",
      message: {
        content: [
          { type: "tool_result", tool_use_id: "1", content: JSON.stringify(MSG_REFUSAL) },
          { type: "tool_result", tool_use_id: "2", content: JSON.stringify(WAKE_REFUSAL) },
          { type: "tool_result", tool_use_id: "3", content: JSON.stringify(BOARD_REFUSAL) },
          {
            type: "tool_result",
            tool_use_id: "4",
            content: "Caller not admitted: run codex-router session admit",
          },
          {
            type: "tool_result",
            tool_use_id: "5",
            content: "Some arbitrary unrecognized prose reply.",
          },
        ],
      },
    }),
    JSON.stringify({ type: "result", subtype: "success", is_error: false }),
  ];
  const claude = parseClaudeStreamLines(claudeLines, "ref-claude", 1);
  assert.equal(claude.toolCalls[0]?.outcomeKind, "refused");
  assert.equal(claude.toolCalls[1]?.outcomeKind, "refused");
  assert.equal(claude.toolCalls[2]?.outcomeKind, "refused");
  assert.equal(claude.toolCalls[3]?.outcomeKind, "refused");
  assert.equal(claude.toolCalls[4]?.outcomeKind, "unknown");
});

test("Codex non-isError and camelCase isError refusals classify as refused and unknown prose as unknown", () => {
  const codexLines = [
    JSON.stringify({ type: "thread.started", thread_id: "x-1" }),
    JSON.stringify({
      type: "item.completed",
      item: {
        type: "mcp_tool_call",
        server: "agent-router-coordination",
        tool: "message_send",
        arguments: {},
        status: "completed",
        result: {
          isError: false,
          structured_content: MSG_REFUSAL,
          content: [{ type: "text", text: "Cannot send message" }],
        },
      },
    }),
    JSON.stringify({
      type: "item.completed",
      item: {
        type: "mcp_tool_call",
        server: "agent-router-coordination",
        tool: "wake_list",
        arguments: {},
        status: "completed",
        result: { isError: true, content: [{ type: "text", text: "Refused" }] },
      },
    }),
    JSON.stringify({
      type: "item.completed",
      item: {
        type: "mcp_tool_call",
        server: "agent-router-workspace",
        tool: "workspace_list",
        arguments: {},
        status: "completed",
        result: {
          structured_content: BOARD_REFUSAL,
          content: [{ type: "text", text: BOARD_REFUSAL.text }],
        },
      },
    }),
    JSON.stringify({
      type: "item.completed",
      item: {
        type: "mcp_tool_call",
        server: "agent-router-workspace",
        tool: "workspace_list",
        arguments: {},
        status: "completed",
        result: { content: [{ type: "text", text: "Unrecognized plain prose" }] },
      },
    }),
    JSON.stringify({ type: "turn.completed" }),
  ];
  const codex = parseCodexStreamLines(codexLines, "ref-codex", 1);
  assert.equal(codex.toolCalls[0]?.outcomeKind, "refused");
  assert.equal(codex.toolCalls[1]?.outcomeKind, "refused");
  assert.equal(codex.toolCalls[2]?.outcomeKind, "refused");
  assert.equal(codex.toolCalls[3]?.outcomeKind, "unknown");
});

test("Antigravity refusals, unknown prose, disabled-server errors, and nested driver faults classify accurately", () => {
  const agyStep = (index: number, server: string, tool: string, extra: Record<string, unknown>) =>
    JSON.stringify({
      event: "step_update",
      step_update: {
        step_index: index,
        state: extra.error !== undefined ? "ERROR" : "DONE",
        step_type: "tool",
        tool_name: "call_mcp_tool",
        tool_info: {
          name: "call_mcp_tool",
          parameters: { ServerName: server, ToolName: tool, Arguments: {} },
          ...extra,
        },
      },
    });
  const agyLines = [
    JSON.stringify({ event: "init", conversation_id: "a-1" }),
    agyStep(1, "r_agent-router-coordination", "message_send", {
      output: JSON.stringify(MSG_REFUSAL),
    }),
    agyStep(2, "r_agent-router-coordination", "wake_list", {
      output: JSON.stringify(WAKE_REFUSAL),
    }),
    agyStep(3, "r_agent-router-workspace", "area_create", {
      output: JSON.stringify(BOARD_REFUSAL),
    }),
    agyStep(4, "r_agent-router-workspace", "area_create", {
      output: "mystery prose that proves nothing",
    }),
    agyStep(5, "debug-router-coordination", "wake_list", {
      error: {
        type: "TOOL_ERROR",
        message: "tool wake_list is not enabled for server debug-router-coordination",
      },
    }),
    JSON.stringify({ event: "result", result: { conversation_id: "a-1", status: "SUCCESS" } }),
  ];
  const agy = parseAgyStreamLines(agyLines, "ref-agy", 1);
  assert.equal(agy.toolCalls[0]?.outcomeKind, "refused");
  assert.equal(agy.toolCalls[1]?.outcomeKind, "refused");
  assert.equal(agy.toolCalls[2]?.outcomeKind, "refused");
  assert.equal(agy.toolCalls[3]?.outcomeKind, "unknown");
  assert.equal(agy.toolCalls[4]?.outcomeKind, "driverFault");

  assert.equal(
    classifyToolOutcome(
      "This Mac could not verify that the reported session exists.",
      undefined,
      false,
      "message_address",
    ).outcomeKind,
    "refused",
  );
  assert.equal(
    classifyToolOutcome(
      "This Mac could not verify that the reported session exists.",
      undefined,
      false,
      "wake_list",
    ).outcomeKind,
    "refused",
  );
  assert.equal(
    classifyToolOutcome(
      "",
      { kind: "refused", value: { kind: "invalidArguments", message: "bad" } },
      false,
    ).outcomeKind,
    "driverFault",
  );
  assert.equal(
    classifyToolOutcome("", { mcpResult: "error", kind: "invalidRequest", message: "bad" }, true)
      .outcomeKind,
    "driverFault",
  );
});
