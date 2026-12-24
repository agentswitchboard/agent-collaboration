// Shows that the Claude checks catch the setup Route A had before it was isolated.
// node prove-claude-isolation.ts CLAUDE EVIDENCE OLD_TRANSCRIPTS [ISOLATED_TRANSCRIPTS]
// It starts the installed Claude and runs no turn. The three production names stand on a dead port,
// so nothing contacts production. Transcripts are read in place and never copied.
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { saveRecord } from "../../runtime/runtime-plan.ts";
import { claudeStartProblems, observeClaudeStart } from "./claude-start-check.ts";
import { readTranscriptOffer, transcriptProblems } from "./claude-transcript-check.ts";
import { inheritedStarterNames, isolatedEnvironment } from "./starter-environment.ts";

const PRODUCTION_SERVERS = ["session", "coordination", "workspace"] as const;

function plantOldSettings(folder: string): void {
  const hook = { hooks: [{ type: "command", command: "true" }] };
  writeFileSync(join(folder, "settings.json"), JSON.stringify({ hooks: { SessionStart: [hook] } }));
  const servers = PRODUCTION_SERVERS.map((name) => [
    `agent-router-${name}`,
    { type: "http", url: `http://127.0.0.1:1/mcp/${name}` },
  ]);
  writeFileSync(
    join(folder, ".claude.json"),
    JSON.stringify({ mcpServers: Object.fromEntries(servers) }),
  );
}

async function startOnce(claude: string, root: string, setup: "old" | "new") {
  const settings = join(root, setup);
  mkdirSync(settings, { mode: 0o700 });
  if (setup === "old") plantOldSettings(settings);
  const driver = { CLAUDE_CONFIG_DIR: settings };
  // The old driver passed its whole environment on. Only its names are looked at here: starting
  // Claude with them would hand it the starter's own session.
  const inherited =
    setup === "old"
      ? inheritedStarterNames({ ...process.env, ...driver }, driver)
      : inheritedStarterNames(isolatedEnvironment(process.env, driver), driver);
  const start = await observeClaudeStart({
    claude,
    environment: isolatedEnvironment(process.env, driver),
    workingDirectory: root,
  });
  return { setup, inherited, ...start, problems: claudeStartProblems(start) };
}

async function main(arguments_: readonly string[]): Promise<number> {
  const [claude, evidence, oldTranscripts, isolatedTranscripts] = arguments_;
  if (claude === undefined || evidence === undefined || oldTranscripts === undefined) {
    process.stderr.write(
      "usage: prove-claude-isolation.ts CLAUDE EVIDENCE OLD_TRANSCRIPTS [ISOLATED_TRANSCRIPTS]\n",
    );
    return 2;
  }
  const root = realpathSync(mkdtempSync("/private/tmp/claude-isolation-"));
  const [old, isolated] = await Promise.all([
    startOnce(claude, root, "old"),
    startOnce(claude, root, "new"),
  ]);
  const readIn = (folder: string) => {
    const offer = readTranscriptOffer(folder);
    return { folder, ...offer, problems: transcriptProblems(offer, root) };
  };
  const before = { old, new: isolated };
  const after = {
    old: readIn(oldTranscripts),
    ...(isolatedTranscripts === undefined ? {} : { new: readIn(isolatedTranscripts) }),
  };
  const caught =
    old.problems.length === PRODUCTION_SERVERS.length + 1 &&
    isolated.problems.length === 0 &&
    isolated.inherited.length === 0 &&
    after.old.problems.some((problem) => problem.includes("production")) &&
    after.old.hooks > 0 &&
    (after.new === undefined || after.new.problems.length === 0);
  saveRecord(join(evidence, "claude-isolation-proof.json"), { caught, before, after });
  process.stdout.write(`${caught ? "the checks tell the two setups apart" : "NOT PROVEN"}\n`);
  return caught ? 0 : 1;
}

if (import.meta.main) process.exitCode = await main(process.argv.slice(2));
