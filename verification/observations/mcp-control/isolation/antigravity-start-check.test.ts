import assert from "node:assert/strict";
import { chmodSync, mkdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { createFileFixtureDirectory } from "../../../test-support/fixture-directory.ts";
import {
  antigravityStartProblems,
  listedServers,
  observeAntigravityStart,
} from "./antigravity-start-check.ts";

const root = realpathSync(createFileFixtureDirectory("antigravity-start"));
after(() => rmSync(root, { recursive: true, force: true }));

test("agy's own replies are read as nothing or as names", () => {
  assert.deepEqual(listedServers("No MCP servers configured.\n"), []);
  assert.deepEqual(
    listedServers(
      "NAME                  TYPE  STATUS   COMMAND/URL\n" +
        "agent-router-session  http  enabled  http://127.0.0.1:1/mcp\n",
    ),
    ["agent-router-session"],
  );
});
for (const output of ["", "NAME  TYPE\n", "Something new\n"])
  test(`an unknown reply is refused, not read as empty: ${JSON.stringify(output)}`, () => {
    assert.throws(() => listedServers(output), /unknown form/);
  });

test("the agent is asked in the Host's home, where the owner's hooks file is caught", () => {
  const agent = join(root, "agy.mjs");
  // Lists servers only when it is given another home than the run's.
  writeFileSync(
    agent,
    `#!${process.execPath}
if (process.argv.slice(2).join(" ") !== "mcp list") process.exit(2);
console.log(process.env.HOME === ${JSON.stringify(root)} && process.cwd() === process.env.HOME
  ? "No MCP servers configured." : "NAME TYPE\\nagent-router-session http");
`,
  );
  chmodSync(agent, 0o700);
  const observed = () => observeAntigravityStart(agent, { HOME: "/owner" }, root);
  assert.deepEqual(antigravityStartProblems(observed()), []);
  mkdirSync(join(root, ".gemini/config"), { recursive: true });
  writeFileSync(join(root, ".gemini/config/hooks.json"), "{}");
  assert.deepEqual(antigravityStartProblems(observed()), [
    "found settings that are not the run's: config/hooks.json",
  ]);
});
