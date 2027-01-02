import assert from "node:assert/strict";
import { test } from "node:test";
import { callerEnvironment } from "./router-cli.ts";

void test("callerEnvironment isolates ambient session vars, maps each harness, and leaves baseEnv untouched", () => {
  const clean: NodeJS.ProcessEnv = { PATH: "/usr/bin" };
  const polluted: NodeJS.ProcessEnv = {
    PATH: "/usr/bin",
    ANTIGRAVITY_CONVERSATION_ID: "ambient-agy",
    CODEX_THREAD_ID: "ambient-codex",
    CLAUDE_CODE_SESSION_ID: "ambient-claude",
    CURSOR_CONVERSATION_ID: "ambient-cursor",
    SWITCHBOARD_SESSION_ID: "ambient-switchboard",
  };
  const pollutedSnapshot: NodeJS.ProcessEnv = { ...polluted };

  assert.deepEqual(callerEnvironment("preview-1", "claude", clean), {
    PATH: "/usr/bin",
    CLAUDE_CODE_SESSION_ID: "preview-1",
  });
  assert.deepEqual(callerEnvironment("preview-1", "claude", polluted), {
    PATH: "/usr/bin",
    CLAUDE_CODE_SESSION_ID: "preview-1",
  });
  const harnessVars = [
    ["claude", "CLAUDE_CODE_SESSION_ID"],
    ["codex", "CODEX_THREAD_ID"],
    ["cursor", "CURSOR_CONVERSATION_ID"],
    ["antigravity", "ANTIGRAVITY_CONVERSATION_ID"],
  ] as const;
  for (const [harness, envVar] of harnessVars) {
    assert.deepEqual(callerEnvironment("session-id", harness, polluted), {
      PATH: "/usr/bin",
      [envVar]: "session-id",
    });
  }
  assert.deepEqual(callerEnvironment("session-id", undefined, polluted), {
    PATH: "/usr/bin",
    SWITCHBOARD_SESSION_ID: "session-id",
  });
  assert.deepEqual(polluted, pollutedSnapshot);
  assert.equal(callerEnvironment(undefined, "claude", polluted), polluted);
  assert.equal(callerEnvironment(undefined, undefined, polluted), polluted);
});
