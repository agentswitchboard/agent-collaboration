// Antigravity's half of the check before a run. The Router hands `agy` the Host's `~/.gemini`, not
// the profile's, so the owner's tool servers and hooks would come from there. Route A therefore
// gives that Host a home of its own, and this check reads what `agy` lists from it. `agy mcp list`
// runs no turn. Hooks have no listing, so their files are looked for by name.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

const NOTHING_CONFIGURED = "No MCP servers configured.";
const FORBIDDEN_FILES = ["config/mcp_config.json", "config/hooks.json", "config/plugins"] as const;

export interface AntigravityStart {
  readonly servers: readonly string[];
  readonly settingsFiles: readonly string[];
}

export function observeAntigravityStart(
  agent: string,
  environment: NodeJS.ProcessEnv,
  home: string,
): AntigravityStart {
  const listed = spawnSync(agent, ["mcp", "list"], {
    cwd: home,
    env: { ...environment, HOME: home },
    encoding: "utf8",
    input: "",
    timeout: 30_000,
  });
  if (listed.error !== undefined) throw listed.error;
  if (listed.status !== 0) throw new Error("Antigravity did not list its tool servers");
  return {
    servers: listedServers(listed.stdout),
    settingsFiles: FORBIDDEN_FILES.filter((file) => existsSync(join(home, ".gemini", file))),
  };
}

/** The first column of agy's table. Output in any other shape is refused, never read as empty. */
export function listedServers(output: string): string[] {
  const lines = output
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
  if (lines.length === 1 && lines[0] === NOTHING_CONFIGURED) return [];
  const [header, ...rows] = lines;
  if (header === undefined || !header.startsWith("NAME") || rows.length === 0)
    throw new Error("Antigravity listed its tool servers in an unknown form");
  return rows.map((row) => row.split(/\s+/, 1).join(""));
}

export function antigravityStartProblems(start: AntigravityStart): string[] {
  return [
    ...start.servers.map((name) => `offered a tool server from settings: ${name}`),
    ...start.settingsFiles.map((file) => `found settings that are not the run's: ${file}`),
  ];
}
