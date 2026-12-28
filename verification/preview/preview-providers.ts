import {
  accessSync,
  constants,
  existsSync,
  linkSync,
  readFileSync,
  realpathSync,
  renameSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { userInfo } from "node:os";
import { isAbsolute, join, resolve, sep } from "node:path";
import {
  openLastingRoot,
  realOwnerHome,
  requireNoProductionPorts,
  routerSettings,
  type MacPlan,
} from "./preview-accounts.ts";
import { port } from "./preview-schemas.ts";

export interface ProviderOptions {
  readonly "claude-proxy-port"?: string;
  readonly "claude-token-file"?: string;
  readonly "antigravity-profile-home"?: string;
}

interface ClaudeProxy {
  readonly port: number;
  readonly token: string;
}

export interface LiveProviders {
  readonly claude: ClaudeProxy | undefined;
  readonly profile: string | undefined;
}

function checkedPath(path: string, home: string): string {
  const actual = realpathSync(path);
  for (const candidate of [resolve(path), actual]) {
    if (candidate === home) throw new Error("refusing the owner home");
    for (const name of [".codex", ".codex-router"]) {
      const protectedPath = join(home, name);
      if (candidate === protectedPath || candidate.startsWith(protectedPath + sep))
        throw new Error("refusing production credentials");
    }
  }
  return actual;
}

export function liveProviders(options: ProviderOptions, home = realOwnerHome()): LiveProviders {
  const proxy = options["claude-proxy-port"];
  const file = options["claude-token-file"];
  const requested = options["antigravity-profile-home"];
  if ((proxy === undefined) !== (file === undefined))
    throw new Error("pass --claude-proxy-port and --claude-token-file together");
  let claude;
  if (proxy !== undefined && file !== undefined) {
    const value = port.parse(Number(proxy));
    const token = checkedPath(file, home);
    accessSync(token, constants.R_OK);
    if (!statSync(token).isFile()) throw new Error("expected a token file");
    claude = { port: value, token };
  }
  let profile;
  if (requested !== undefined) {
    if (!isAbsolute(requested)) throw new Error("expected an absolute Antigravity home");
    profile = checkedPath(requested, home);
    const entry = statSync(profile);
    if (!entry.isDirectory() || entry.uid !== userInfo().uid || (entry.mode & 0o7777) !== 0o700)
      throw new Error("expected a private 0700 Antigravity home");
  }
  return { claude, profile };
}

function executable(name: string, preferred: string): string {
  for (const folder of [preferred, ...(process.env["PATH"] ?? "").split(":")]) {
    if (!isAbsolute(folder)) continue;
    const file = join(folder, name);
    try {
      accessSync(file, constants.X_OK);
      if (statSync(file).isFile()) return file;
    } catch {
      continue;
    }
  }
  throw new Error(`missing executable ${name}`);
}

export function adapterScript(
  proxy: ClaudeProxy,
  home: string,
  claude: string,
  adapter: string,
): string {
  const quote = (word: string): string => `'${word.replaceAll("'", `'\\''`)}'`;
  return `#!/bin/sh
set -eu
export ANTHROPIC_BASE_URL=http://127.0.0.1:${proxy.port}/anthropic
ANTHROPIC_AUTH_TOKEN="$(/bin/cat ${quote(proxy.token)})"
test -n "$ANTHROPIC_AUTH_TOKEN"
export ANTHROPIC_AUTH_TOKEN
export CLAUDE_CONFIG_DIR=${quote(join(home, ".claude"))}
export CLAUDE_CODE_EXECUTABLE=${quote(claude)}
export ANTHROPIC_DEFAULT_HAIKU_MODEL=claude-haiku-5-5
exec ${quote(adapter)} "$@"
`;
}

export function configureProviders(
  plan: MacPlan,
  directory: string,
  providers: LiveProviders,
): MacPlan {
  if (!providers.claude && !providers.profile) return plan;
  let adapter;
  if (providers.claude) {
    const home = realOwnerHome();
    adapter = join(directory, "mac-a-claude-adapter.sh");
    const script = adapterScript(
      providers.claude,
      plan.home,
      executable("claude", join(home, ".local/bin")),
      executable("claude-agent-acp", join(home, "Library/pnpm/bin")),
    );
    writeFileSync(adapter, script, { mode: 0o700, flag: "wx" });
  }
  const settings = join(plan.routerRoot, "settings.jsonc");
  const lasting = plan.accounts.kind === "lasting";
  if (plan.accounts.kind === "lasting") {
    const backup = join(plan.routerRoot, "settings.before-preview");
    const marker = join(directory, "mac-a-settings-root");
    linkSync(settings, backup);
    try {
      writeFileSync(marker, plan.accounts.root, { mode: 0o600, flag: "wx" });
    } catch (error) {
      unlinkSync(backup);
      throw error;
    }
    unlinkSync(settings);
  }
  writeFileSync(settings, routerSettings(lasting, plan.folder, adapter, !!providers.profile), {
    mode: 0o600,
  });
  const configurations = [...plan.configurations, ...(adapter ? [adapter] : [])];
  requireNoProductionPorts(configurations);
  return { ...plan, configurations };
}

/** Restore a lasting Mac's own settings only after its Host has stopped. */
export function restoreSettings(directory: string): void {
  const marker = join(directory, "mac-a-settings-root");
  if (!existsSync(marker)) return;
  const { routerRoot } = openLastingRoot(readFileSync(marker, "utf8"));
  const backup = join(routerRoot, "settings.before-preview");
  renameSync(backup, join(routerRoot, "settings.jsonc"));
  unlinkSync(marker);
}
