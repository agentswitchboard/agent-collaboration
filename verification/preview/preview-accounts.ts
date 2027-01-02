import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { stringify } from "smol-toml";
import { z } from "zod";
import type { CallerHarness, Target } from "../observations/features/target.ts";
import {
  accountsSentinelName,
  type Addresses,
  type MacAccounts,
  type MacName,
} from "./preview-schemas.ts";

const routerServers = ["session", "coordination", "workspace"] as const;
/** Production folders of the owner. A preview root is never one, in one or around one. */
const protectedFolders = [".codex-router", ".codex-router-debug", ".codex"];
/** `/router-root/agent-communication/control.sock` below it must fit a Unix socket. */
const lastingRootLimit = 48;

const jsonObject = z.record(z.string(), z.unknown());
type JsonObject = z.infer<typeof jsonObject>;

/** The account's home from the password database, whatever `HOME` says. */
export function realOwnerHome(): string {
  return realpathSync(userInfo().homedir);
}

/** Check each component before resolving it, including dangling links. */
export function checkedPreviewPath(target: string, root: string = sep): string {
  if (target.split(sep).includes("..")) throw new Error(`${target} contains a parent traversal`);
  const boundary = resolve(root);
  const path = resolve(target);
  const suffix = relative(boundary, path);
  if (suffix === ".." || suffix.startsWith(".." + sep))
    throw new Error(`${target} escapes ${root}`);
  let ancestor = boundary;
  const parts = suffix.split(sep).filter(Boolean);
  for (const part of ["", ...parts]) {
    const candidate = join(ancestor, part);
    const entry = lstatSync(candidate, { throwIfNoEntry: false });
    if (!entry) break;
    if (entry.isSymbolicLink()) throw new Error(`${candidate} is a symbolic link`);
    ancestor = candidate;
  }
  return join(realpathSync(ancestor), relative(ancestor, path));
}

function requireNoSymlinkEscape(root: string, target: string): void {
  const path = checkedPreviewPath(target, root);
  const boundary = realpathSync(root);
  if (path !== boundary && !path.startsWith(boundary === sep ? sep : boundary + sep))
    throw new Error(`${target} escapes ${root}`);
}

function makePrivateFolder(boundaryRoot: string, folder: string): string {
  requireNoSymlinkEscape(boundaryRoot, folder);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  chmodSync(folder, 0o700);
  return folder;
}

function writePrivate(boundaryRoot: string, file: string, text: string): void {
  makeParent(boundaryRoot, file);
  writeFileSync(file, text, { mode: 0o600 });
}

function makeParent(boundaryRoot: string, file: string): void {
  requireNoSymlinkEscape(boundaryRoot, file);
  mkdirSync(dirname(file), { recursive: true, mode: 0o700 });
}

function isPermissionError(error: unknown): boolean {
  return (
    error instanceof Error && "code" in error && (error.code === "EPERM" || error.code === "EACCES")
  );
}

function resolvedPlace(requested: string, hops = 0): string {
  if (hops > 40) throw new Error(`${requested} has too many symbolic links`);
  let existing = resolve(requested);
  const missing: string[] = [];
  while (!existsSync(existing)) {
    const entry = lstatSync(existing, { throwIfNoEntry: false });
    if (entry?.isSymbolicLink()) {
      const parent = resolvedPlace(dirname(existing), hops + 1);
      const target = resolve(parent, readlinkSync(existing));
      return resolvedPlace(join(target, ...missing), hops + 1);
    }
    const parent = dirname(existing);
    if (parent === existing) break;
    missing.unshift(basename(existing));
    existing = parent;
  }
  return join(realpathSync.native(existing), ...missing);
}

const staticEphemeralRoots = [
  "/tmp",
  "/private/tmp",
  "/var/tmp",
  "/private/var/tmp",
  "/System/Volumes/Data/private/tmp",
  "/System/Volumes/Data/private/var/tmp",
] as const;

function tryResolveDefaultRoot(candidate: string): string | undefined {
  try {
    return resolvedPlace(candidate);
  } catch (error) {
    if (isPermissionError(error)) return undefined;
    throw error;
  }
}

export function defaultEphemeralRoots(): readonly string[] {
  const candidates = [...staticEphemeralRoots, tmpdir()];
  const resolved = candidates.flatMap((candidate) => {
    const canonical = tryResolveDefaultRoot(candidate);
    return canonical === undefined ? [resolve(candidate)] : [canonical, resolve(candidate)];
  });
  return [...new Set(resolved)];
}

function isSameOrInside(place: string, root: string): boolean {
  if (process.platform === "darwin") {
    const lowerPlace = place.toLowerCase();
    const lowerRoot = root.toLowerCase();
    return lowerPlace === lowerRoot || lowerPlace.startsWith(`${lowerRoot}${sep}`);
  }
  return place === root || place.startsWith(`${root}${sep}`);
}

/** Refuses ephemeral temporary storage (such as /tmp, /var/tmp or $TMPDIR), also through a link. */
export function requireDurablePlace(
  requested: string,
  ephemeralRoots: readonly string[] = defaultEphemeralRoots(),
): string {
  const roots = ephemeralRoots.map(
    (candidate) => tryResolveDefaultRoot(candidate) ?? resolve(candidate),
  );
  const rejectIfEphemeral = (candidatePath: string): void => {
    for (const root of roots) {
      if (isSameOrInside(candidatePath, root))
        throw new Error(
          `${requested} lies in ephemeral temporary storage (${root}); use a durable directory outside /tmp (for example under ~/.cache/sb-prev/)`,
        );
    }
  };
  let place: string;
  try {
    place = resolvedPlace(requested);
  } catch (error) {
    if (isPermissionError(error)) rejectIfEphemeral(resolve(requested));
    throw error;
  }
  rejectIfEphemeral(place);
  return place;
}

/** Refuses the owner's own Routers and logins, also through a link. */
export function requireSeparatePlace(requested: string, ownerHome = realOwnerHome()): string {
  const place = resolvedPlace(requested);
  for (const name of protectedFolders) {
    const owned = resolvedPlace(join(ownerHome, name));
    if (place === owned || place.startsWith(owned + sep) || (owned + sep).startsWith(place + sep))
      throw new Error(`${requested} is, contains or lies in ${owned}`);
  }
  return place;
}

export function requireOutsideRepositories(place: string): void {
  for (let folder = place; ; folder = dirname(folder)) {
    if (existsSync(join(folder, ".git")))
      throw new Error(`${place} lies in the Git checkout ${folder}`);
    if (dirname(folder) === folder) return;
  }
}

interface ProviderSettings {
  readonly enabled: boolean;
  readonly executable: string | null;
  readonly arguments: readonly string[];
  readonly cacheWarm: {
    readonly enabled: false;
    readonly everyMinutes: number;
    readonly forHours: number;
  };
}

/** `settings.jsonc`: the programs on or off, no turns of the Router's own, no owner folders. */
export function routerSettings(
  enabled: boolean,
  folder?: string,
  proxyNode?: string,
  antigravity = false,
): string {
  const program = (args: readonly string[]): ProviderSettings => ({
    enabled,
    executable: null,
    arguments: args,
    cacheWarm: { enabled: false, everyMinutes: 55, forHours: 8 },
  });
  const providers = {
    version: 1,
    providers: {
      claude: {
        ...program([]),
        enabled: enabled || !!proxyNode,
        executable: proxyNode ?? null,
        sdkPath: proxyNode
          ? fileURLToPath(import.meta.resolve("@anthropic-ai/claude-agent-sdk"))
          : undefined,
      },
      cursor: program(["acp", "--model", "grok-4.7-low"]),
      antigravity: { ...program(["acp"]), enabled: enabled || antigravity },
    },
    workRoots: folder === undefined ? [] : [folder],
  };
  return `// A preview Mac. Test accounts only.\n${JSON.stringify({ providers }, null, 2)}\n`;
}

/** The Router's root and the home are neighbours: an agent in the home stays out of the root. */
export interface LastingRoot {
  readonly root: string;
  readonly routerRoot: string;
  readonly home: string;
}

function lastingRootAt(root: string): LastingRoot {
  return { root, routerRoot: join(root, "router-root"), home: join(root, "preview-home") };
}

/** Makes one lasting account root. It holds no login until a person signs in to it. */
export function initializeRoot(requested: string, ownerHome = realOwnerHome()): LastingRoot {
  const root = requireSeparatePlace(requested, ownerHome);
  requireOutsideRepositories(root);
  if (root.length > lastingRootLimit)
    throw new Error(`${root} is longer than ${lastingRootLimit} characters: its sockets need room`);
  if (existsSync(root)) throw new Error(`${root} already exists; it was not changed`);
  const made = lastingRootAt(makePrivateFolder(sep, root));
  makePrivateFolder(root, made.home);
  makePrivateFolder(root, made.routerRoot);
  writePrivate(root, join(made.routerRoot, "settings.jsonc"), routerSettings(true));
  // The Host looks for the mark in its own root, this command in the outer one. The outer one
  // comes last, so a half-made root is never taken for one.
  writePrivate(root, join(made.routerRoot, accountsSentinelName), "");
  writePrivate(root, join(root, accountsSentinelName), "");
  return made;
}

export function openLastingRoot(requested: string): LastingRoot {
  requireNoSymlinkEscape(sep, requested);
  const root = requireSeparatePlace(requested);
  const lasting = lastingRootAt(root);
  for (const folder of [root, lasting.routerRoot, lasting.home]) {
    requireNoSymlinkEscape(root, folder);
    const entry = lstatSync(folder, { throwIfNoEntry: false });
    if (!entry && folder !== root) continue;
    if (!entry?.isDirectory() || entry.uid !== userInfo().uid || (entry.mode & 0o7777) !== 0o700)
      throw new Error(`${folder} must be your own 0700 folder`);
  }
  if (!lstatSync(join(root, accountsSentinelName), { throwIfNoEntry: false })?.isFile())
    throw new Error(`${root} was not made by "preview init-root"`);
  return lasting;
}

/** How a person signs in once, inside the root's own home. */
export function signInInstructions(made: LastingRoot, routerDir: string): string {
  const router = join(routerDir, "target/debug/codex-router");
  const { root, routerRoot, home } = made;
  const isolated = `env HOME=${home} CLAUDE_CONFIG_DIR=${home}/.claude AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`;
  const account = (provider: string): string =>
    `  ${isolated} ${router} account login --provider ${provider} --label preview --router-root ${routerRoot} --allow-plaintext-file-secrets`;
  return [
    `made ${root}`,
    "Sign in with test accounts, once. Nothing is copied from another Router or home:",
    account("claude"),
    account("openai"),
    `  ${isolated} agy`,
    `  ${isolated} agent login`,
    `Then: preview up ... --mac-a-root ${root}   (or --mac-b-root)`,
    "",
  ].join("\n");
}

export interface MacPlan {
  readonly name: MacName;
  readonly label: string;
  readonly accounts: MacAccounts;
  readonly routerRoot: string;
  readonly home: string;
  readonly codexHome: string;
  readonly appServerSocket: string;
  readonly folder: string;
  readonly proxyPort: number;
  readonly mcpPort: number;
  /** Every file here that can name a tool server. */
  readonly configurations: readonly string[];
}

export interface MacRequest {
  readonly name: MacName;
  readonly stateDirectory: string;
  readonly lastingRoot: string | undefined;
  readonly proxyPort: number;
  readonly mcpPort: number;
  /** The installed Codex release; only the program is linked, never the login beside it. */
  readonly codexRelease: string;
}

function readObject(home: string, file: string): JsonObject {
  requireNoSymlinkEscape(home, file);
  if (!existsSync(file)) return {};
  return jsonObject.parse(JSON.parse(readFileSync(file, "utf8")));
}

/** Points a program's Router entries at this Mac and keeps everything else the file holds. */
function mergeServers(
  home: string,
  file: string,
  servers: JsonObject,
  extra: JsonObject = {},
): string {
  const current = readObject(home, file);
  const mcpServers = { ...jsonObject.parse(current["mcpServers"] ?? {}), ...servers };
  writePrivate(home, file, `${JSON.stringify({ ...current, ...extra, mcpServers }, null, 2)}\n`);
  return file;
}

function trustedProjects(home: string, file: string, folder: string): JsonObject {
  const projects = jsonObject.parse(readObject(home, file)["projects"] ?? {});
  return { projects: { ...projects, [folder]: { hasTrustDialogAccepted: true } } };
}

function writeToolSettings(home: string, folder: string, mcpPort: number): string[] {
  const entries = (entry: (url: string) => JsonObject): JsonObject =>
    Object.fromEntries(
      routerServers.map((name) => [
        `agent-router-${name}`,
        entry(`http://127.0.0.1:${mcpPort}/mcp/${name}`),
      ]),
    );
  const claude = entries((url) => ({ type: "http", url }));
  // The Router reads the first; Claude itself, with CLAUDE_CONFIG_DIR, reads the second.
  const claudeFiles = [join(home, ".claude.json"), join(home, ".claude", ".claude.json")];
  return [
    ...claudeFiles.map((file) =>
      mergeServers(home, file, claude, trustedProjects(home, file, folder)),
    ),
    mergeServers(
      home,
      join(home, ".cursor", "mcp.json"),
      entries((url) => ({ url })),
    ),
    mergeServers(
      home,
      join(home, ".gemini", "config", "mcp_config.json"),
      entries((serverUrl) => ({ serverUrl })),
    ),
  ];
}

function writeCodexHome(plan: Omit<MacPlan, "configurations">, codexRelease: string): string[] {
  makePrivateFolder(dirname(plan.codexHome), plan.codexHome);
  const profile = join(plan.codexHome, "codex-router-debug.config.toml");
  const config = join(plan.codexHome, "config.toml");
  const projects = { [plan.folder]: { trust_level: "trusted" } };
  writePrivate(
    plan.codexHome,
    profile,
    stringify({
      model_provider: "codex-router-debug",
      model_providers: {
        "codex-router-debug": {
          name: "OpenAI",
          base_url: `http://127.0.0.1:${plan.proxyPort}/v1`,
          wire_api: "responses",
          requires_openai_auth: true,
          supports_websockets: true,
        },
      },
      projects,
      features: { enable_request_compression: false },
    }),
  );
  writePrivate(
    plan.codexHome,
    config,
    stringify({
      projects,
      mcp_servers: {
        ...Object.fromEntries(
          routerServers.map((name) => [
            `agent-router-${name}`,
            { url: `http://127.0.0.1:${plan.mcpPort}/mcp/${name}` },
          ]),
        ),
        "preview-person-question": {
          command: process.execPath,
          args: [fileURLToPath(new URL("../fixtures/person-question-mcp.ts", import.meta.url))],
        },
      },
    }),
  );
  const current = join(plan.codexHome, "packages", "standalone", "current");
  makeParent(plan.codexHome, current);
  symlinkSync(codexRelease, current);
  return [profile, config];
}

export function installedCodexRelease(ownerHome = realOwnerHome()): string {
  const release = join(ownerHome, ".codex", "packages", "standalone", "current");
  if (!existsSync(join(release, "codex")))
    throw new Error("the Host needs the standalone Codex program, which is not installed");
  return realpathSync(release);
}

/** Makes one Mac's folders. Only a lasting root's files are kept from an earlier run. */
export function prepareMac(request: MacRequest): MacPlan {
  const { name, stateDirectory, lastingRoot } = request;
  const lasting = lastingRoot === undefined ? undefined : openLastingRoot(lastingRoot);
  const own = (part: string): string =>
    makePrivateFolder(stateDirectory, join(stateDirectory, `${name}-${part}`));
  const plan = {
    name,
    label: name === "mac-a" ? "Preview Mac A" : "Preview Mac B",
    accounts:
      lasting === undefined
        ? ({ kind: "none" } as const)
        : ({ kind: "lasting", root: lasting.root } as const),
    routerRoot: lasting?.routerRoot ?? own("root"),
    home: makePrivateFolder(
      lasting?.root ?? stateDirectory,
      lasting?.home ?? join(stateDirectory, `${name}-home`),
    ),
    codexHome: own("codex"),
    appServerSocket: join(own("app"), "app.sock"),
    folder: own("work"),
    proxyPort: request.proxyPort,
    mcpPort: request.mcpPort,
  };
  const settings = join(plan.routerRoot, "settings.jsonc");
  requireNoSymlinkEscape(plan.routerRoot, settings);
  if (lasting === undefined) writePrivate(plan.routerRoot, settings, routerSettings(false));
  const configurations = [
    settings,
    ...writeToolSettings(plan.home, plan.folder, plan.mcpPort),
    ...writeCodexHome(plan, request.codexRelease),
  ];
  requireNoProductionPorts(configurations);
  return { ...plan, configurations };
}

/** A generated or kept configuration that names a production port stops the run. */
export function requireNoProductionPorts(files: readonly string[]): void {
  for (const file of files) {
    const found = /(?<!\d)1974[123](?!\d)/u.exec(readFileSync(file, "utf8"));
    if (found) throw new Error(`${file} names the production port ${found[0]}`);
  }
}

/** The variables a preview process gets. The caller's own tokens and session names are left out. */
export function macEnvironment(plan: Pick<MacPlan, "home" | "codexHome">): NodeJS.ProcessEnv {
  const passed = ["PATH", "TMPDIR", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL"];
  return {
    ...Object.fromEntries(
      passed.flatMap((name) => {
        const value = process.env[name];
        return value === undefined ? [] : [[name, value]];
      }),
    ),
    HOME: plan.home,
    XDG_CONFIG_HOME: join(plan.home, ".config"),
    XDG_DATA_HOME: join(plan.home, ".local", "share"),
    CLAUDE_CONFIG_DIR: join(plan.home, ".claude"),
    CODEX_HOME: plan.codexHome,
    // Antigravity keeps its tokens in this home and leaves the login Keychain alone.
    AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1",
  };
}

/** The four programs as a person would start them for a check, on their cheapest models. */
const programs: Target["programs"] = [
  {
    name: "Claude",
    endpoint: "claude-local",
    auto: { mode: "auto", model: "haiku" },
    asking: { mode: "default", model: "haiku" },
  },
  {
    name: "Codex",
    endpoint: "codex-local",
    auto: { mode: "auto", model: "gpt-6-luna", effort: "low" },
    questionTool: {
      server: "preview-person-question",
      tool: "ask_person_choice",
      choice: "cobalt",
    },
  },
  {
    name: "Cursor",
    endpoint: "cursor-local",
    auto: { mode: "auto" },
    asking: { mode: "agent" },
  },
  {
    name: "Antigravity",
    endpoint: "antigravity-local",
    auto: { mode: "auto", model: "gemini-4-hydrogen" },
    asking: { mode: "default", model: "gemini-4-hydrogen" },
  },
];

/** Harness admitted for Preview's synthetic caller session. */
export const previewCallerHarness = "claude" as const satisfies CallerHarness;

/** The target that `verification/observations/features/run.ts` reads. */
export function featureTarget(addresses: Addresses, cli: string): Target {
  const [macA, macB] = addresses.macs;
  return {
    name: "preview",
    cli,
    serviceDirectory: macA.serviceDirectory,
    callerSessionId: addresses.callerSessionId,
    callerHarness: previewCallerHarness,
    workspaceId: addresses.workspaceId,
    areaId: addresses.areaId,
    folder: macA.folder,
    programs,
    otherMac: { machineId: macB.machineId, label: macB.label, folder: macB.folder },
  };
}
