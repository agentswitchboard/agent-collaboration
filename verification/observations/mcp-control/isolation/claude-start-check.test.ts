import assert from "node:assert/strict";
import { chmodSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { createFileFixtureDirectory } from "../../../test-support/fixture-directory.ts";
import { claudeStartProblems, observeClaudeStart } from "./claude-start-check.ts";

const root = realpathSync(createFileFixtureDirectory("claude-start"));
after(() => rmSync(root, { recursive: true, force: true }));

/** Answers the one status request as Claude 2.1.358 does; `body` runs when the request arrives. */
function scriptedClaude(name: string, body: string): string {
  const path = join(root, name);
  writeFileSync(
    path,
    `#!${process.execPath}
import { createInterface } from "node:readline";
const say = (value) => process.stdout.write(JSON.stringify(value) + "\\n");
const answer = (mcpServers) => say({ type: "control_response", response: {
  subtype: "success", request_id: request.request_id, response: { mcpServers } } });
let request;
for await (const line of createInterface({ input: process.stdin })) {
  request = JSON.parse(line);
  if (request.request?.subtype !== "mcp_status") throw new Error("a turn was requested");
  ${body}
}
`,
  );
  chmodSync(path, 0o700);
  return path;
}
const observe = (claude: string) =>
  observeClaudeStart({
    claude,
    environment: { PATH: process.env["PATH"] },
    workingDirectory: root,
  });

test("an empty settings folder offers nothing and passes", async () => {
  const start = await observe(scriptedClaude("empty.mjs", "answer([]);"));
  assert.deepEqual(start, { servers: [], hooks: [] });
  assert.deepEqual(claudeStartProblems(start), []);
});

test("production is caught by name, and by port under any other name", async () => {
  const claude = scriptedClaude(
    "production.mjs",
    `answer([
      { name: "agent-router-session", urlHost: "127.0.0.1:1" },
      { name: "renamed", urlHost: "127.0.0.1:19742" },
      { name: "local-program" },
    ]);`,
  );
  assert.deepEqual(claudeStartProblems(await observe(claude)), [
    "offered the production Router: agent-router-session",
    "offered the production Router: renamed",
    "offered a tool server from settings: local-program",
  ]);
});

test("a hook is caught whether it starts before or after the answer", async () => {
  const hook = (event: string) =>
    `say({ type: "system", subtype: "hook_started", hook_event: "${event}" });`;
  const claude = scriptedClaude(
    "hooks.mjs",
    `${hook("SessionStart")} answer([]); ${hook("SessionEnd")}`,
  );
  assert.deepEqual(claudeStartProblems(await observe(claude)), [
    "ran a SessionStart hook",
    "ran a SessionEnd hook",
  ]);
});

test("a Claude that leaves without an answer decides nothing", async () => {
  const claude = scriptedClaude("silent.mjs", "process.exit(0);");
  await assert.rejects(observe(claude), /without naming its tool servers/);
});
