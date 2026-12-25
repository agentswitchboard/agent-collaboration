import assert from "node:assert/strict";
import { test } from "node:test";
import { inheritedStarterNames, isolatedEnvironment } from "./starter-environment.ts";

const STARTER = {
  PATH: "/bin",
  HOME: "/owner",
  AGENTSTUDIO_PANE_ID: "pane",
  ORCA_SESSION: "orca",
  CLAUDECODE: "1",
  CLAUDE_CONFIG_DIR: "/owner/.claude",
  ANTHROPIC_AUTH_TOKEN: "owner",
  CODEX_ROUTER_HOST_INHERITED_LOCK: "lock",
  CURSOR_API_KEY: "owner",
  GROK_BUILD_API_KEY: "owner",
  ANTIGRAVITY_CONVERSATION_ID: "chat",
  GEMINI_API_KEY: "owner",
  SWITCHBOARD_MCP_BEARER_TOKEN: "owner",
};

test("a live run keeps the starter's ordinary variables and none of its own", () => {
  assert.deepEqual(isolatedEnvironment(STARTER, { RUST_LOG: "warn" }), {
    PATH: "/bin",
    HOME: "/owner",
    RUST_LOG: "warn",
  });
});

test("the driver's own value replaces the starter's, and only that one is allowed", () => {
  const driver = { CLAUDE_CONFIG_DIR: "/run/claude-settings", HOME: "/run/home" };
  const environment = isolatedEnvironment(STARTER, driver);
  assert.deepEqual(environment, { PATH: "/bin", ...driver });
  assert.deepEqual(inheritedStarterNames(environment, driver), []);
});

test("the old way of passing everything on is reported by name, never by value", () => {
  const names = inheritedStarterNames({ ...STARTER, RUST_LOG: "warn" }, { RUST_LOG: "warn" });
  assert.deepEqual(names, [
    "AGENTSTUDIO_PANE_ID",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTIGRAVITY_CONVERSATION_ID",
    "CLAUDECODE",
    "CLAUDE_CONFIG_DIR",
    "CODEX_ROUTER_HOST_INHERITED_LOCK",
    "CURSOR_API_KEY",
    "GEMINI_API_KEY",
    "GROK_BUILD_API_KEY",
    "ORCA_SESSION",
    "SWITCHBOARD_MCP_BEARER_TOKEN",
  ]);
});
