import assert from "node:assert/strict";
import { mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { createFileFixtureDirectory } from "../../../test-support/fixture-directory.ts";
import {
  answeringModelProblems,
  readTranscriptOffer,
  transcriptProblems,
} from "./claude-transcript-check.ts";

const root = realpathSync(createFileFixtureDirectory("claude-transcripts"));
after(() => rmSync(root, { recursive: true, force: true }));
let folders = 0;
/** One transcript, in the shape Claude 2.1.358 writes, inside a project folder. */
function transcript(...attachments: readonly object[]): string {
  const folder = join(root, `case-${++folders}`);
  mkdirSync(join(folder, "-run-agent-workspace"), { recursive: true });
  const lines = [{ type: "user" }, ...attachments.map((attachment) => ({ attachment }))];
  writeFileSync(
    join(folder, "-run-agent-workspace", "session.jsonl"),
    `${lines.map((line) => JSON.stringify(line)).join("\n")}\n`,
  );
  return folder;
}
const offered = (...addedNames: readonly string[]) => ({
  type: "deferred_tools_delta",
  addedNames: ["WebFetch", ...addedNames],
  pendingMcpServers: [],
  needsAuthMcpServers: [],
  failedMcpServers: [],
});
const DEBUG_TOOL = "mcp__router-session__endpoints_list";
const problemsOf = (folder: string): string[] =>
  transcriptProblems(readTranscriptOffer(folder), root);

test("a Claude that saw only the debug Router passes", () => {
  const folder = transcript(offered(DEBUG_TOOL), {
    type: "instructions",
    files: [{ path: join(root, "agent-workspace/CLAUDE.md") }],
  });
  assert.deepEqual(problemsOf(folder), []);
});

for (const [label, attachments, reason] of [
  [
    "a production tool beside the debug Router's",
    [offered(DEBUG_TOOL, "mcp__agent-router-session__session_rename")],
    /offered the production Router: agent-router-session/,
  ],
  [
    "a production server that had not answered yet",
    [{ ...offered(DEBUG_TOOL), pendingMcpServers: ["agent-router-workspace"] }],
    /offered the production Router: agent-router-workspace/,
  ],
  [
    "a production server that could not be reached",
    [{ ...offered(DEBUG_TOOL), failedMcpServers: [{ name: "agent-router-session" }] }],
    /offered the production Router: agent-router-session/,
  ],
  [
    "production tools given without a search step",
    [offered(DEBUG_TOOL), { type: "prompt_snapshot", tools: ["mcp__agent-router-session__x"] }],
    /offered the production Router: agent-router-session/,
  ],
  [
    "another of the owner's tool servers",
    [offered(DEBUG_TOOL, "mcp__Tavily__tavily_search")],
    /not the debug Router's: Tavily/,
  ],
  ["a hook", [offered(DEBUG_TOOL), { type: "hook_success", hookEvent: "Stop" }], /ran hooks: 1/],
  [
    "the owner's instructions",
    [offered(DEBUG_TOOL), { type: "instructions", files: [{ path: "/owner/.claude/CLAUDE.md" }] }],
    /instruction file from outside the run/,
  ],
  ["no debug Router tools", [offered()], /shows no debug Router tools/],
] as const)
  test(`a transcript that shows ${label} fails`, () => {
    const problems = problemsOf(transcript(...attachments));
    assert.equal(problems.length, 1);
    assert.match(problems.join(), reason);
  });

test("a missing or empty transcript folder fails instead of passing unread", () => {
  assert.match(problemsOf(join(root, "absent")).join(), /shows no debug Router tools/);
});

test("a subagent's transcript is read too", () => {
  const folder = transcript(offered(DEBUG_TOOL));
  mkdirSync(join(folder, "-run-agent-workspace/session/subagents"), { recursive: true });
  writeFileSync(
    join(folder, "-run-agent-workspace/session/subagents/agent.jsonl"),
    `${JSON.stringify({ attachment: offered("mcp__agent-router-session__x") })}\n`,
  );
  assert.match(problemsOf(folder).join(), /production Router/);
});

test("a Haiku Session answered by another model is caught, and a cancelled turn is not", () => {
  const folder = transcript(offered(DEBUG_TOOL));
  const answers = (...models: readonly string[]) =>
    writeFileSync(
      join(folder, "-run-agent-workspace", "answers.jsonl"),
      models
        .map((model) => `${JSON.stringify({ type: "assistant", message: { model } })}\n`)
        .join(""),
    );
  answers("claude-haiku-5-5", "<synthetic>");
  assert.deepEqual(answeringModelProblems(readTranscriptOffer(folder), "claude-haiku-"), []);
  answers("claude-haiku-5-5", "claude-sonnet-5-6");
  assert.match(
    answeringModelProblems(readTranscriptOffer(folder), "claude-haiku-").join(),
    /answered by claude-sonnet-5-6/,
  );
});

test("a session token is counted and never returned", () => {
  const folder = transcript(offered(DEBUG_TOOL), { type: "other", text: "sb_mcp_example" });
  const offer = readTranscriptOffer(folder);
  assert.equal(offer.holdingSessionToken, 1);
  assert.doesNotMatch(JSON.stringify(offer), /sb_mcp_/);
});
