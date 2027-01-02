import {
  lstatSync,
  mkdirSync,
  readFileSync,
  renameSync,
  statSync,
  writeFileSync,
  existsSync,
} from "node:fs";
import { userInfo } from "node:os";
import { dirname, isAbsolute, join, resolve, sep } from "node:path";
import { z } from "zod";
import { requestIdentity } from "../clients/request-identity.ts";
import {
  openLastingRoot,
  realOwnerHome,
  requireDurablePlace,
  requireOutsideRepositories,
  requireSeparatePlace,
} from "./preview-accounts.ts";
import { openCentralRoot } from "./preview-central-root.ts";
import { liveProviders } from "./preview-providers.ts";
import { port } from "./preview-schemas.ts";

const path = z
  .string()
  .refine((value) => isAbsolute(value) && !value.includes("\0"), "absolute path required");
export const previewConfigSchema = z
  .strictObject({
    schemaVersion: z.literal(1),
    switchboardDir: path.optional(),
    centralRoot: path.optional(),
    tuiDir: path.optional(),
    tuiBinDir: path.optional(),
    tuiScriptsDir: path.optional(),
    codexProxyPort: port.optional(),
    codexTokenFile: path.optional(),
    claudeProxyPort: port.optional(),
    claudeTokenFile: path.optional(),
    antigravityProfileHome: path.optional(),
    macARoot: path.optional(),
    macBRoot: path.optional(),
    reuseBuilt: z.boolean().default(true),
  })
  .refine(
    (value) => (value.codexProxyPort === undefined) === (value.codexTokenFile === undefined),
    "Codex needs both port and token file",
  )
  .refine(
    (value) => (value.claudeProxyPort === undefined) === (value.claudeTokenFile === undefined),
    "Claude needs both port and token file",
  );
type Settings = z.infer<typeof previewConfigSchema>;
const paths = {
  switchboardDir: "switchboard-dir",
  centralRoot: "central-root",
  tuiDir: "tui-dir",
  tuiBinDir: "tui-bin-dir",
  tuiScriptsDir: "tui-scripts-dir",
  codexTokenFile: "codex-token-file",
  claudeTokenFile: "claude-token-file",
  antigravityProfileHome: "antigravity-profile-home",
  macARoot: "mac-a-root",
  macBRoot: "mac-b-root",
} as const;
type Options = Partial<
  Record<
    (typeof paths)[keyof typeof paths] | "claude-proxy-port" | "codex-proxy-port" | "config",
    string
  > &
    Record<"reuse-built" | "no-reuse-built" | "rebuild", boolean>
>;

export function configPath(
  option?: string,
  environment = process.env,
  home = realOwnerHome(),
): string {
  return path.parse(
    option ??
      environment["SWITCHBOARD_PREVIEW_CONFIG"] ??
      join(
        environment["XDG_CONFIG_HOME"] || join(home, ".config"),
        "switchboard-preview",
        "config.json",
      ),
  );
}

function privateEntry(file: string, folder: boolean): boolean {
  const entry = lstatSync(file, { throwIfNoEntry: false });
  if (!entry) return false;
  if (
    entry.uid !== userInfo().uid ||
    (entry.mode & 0o7777) !== (folder ? 0o700 : 0o600) ||
    !(folder ? entry.isDirectory() : entry.isFile())
  )
    throw new Error("preview settings require an owner-only 0700 directory and 0600 regular file");
  return true;
}

function settingsLocation(file: string): void {
  requireOutsideRepositories(resolve(file));
  requireOutsideRepositories(requireSeparatePlace(resolve(file)));
}

export function parseSettings(text: string): Settings {
  return previewConfigSchema.parse(JSON.parse(text));
}

export function readSettings(file: string): Settings | undefined {
  if (!privateEntry(file, false)) return undefined;
  settingsLocation(file);
  privateEntry(dirname(file), true);
  try {
    return parseSettings(readFileSync(file, "utf8"));
  } catch {
    throw new Error("invalid or unreadable preview settings at " + file);
  }
}

export function withSettings<T extends Options>(options: T, settings?: Settings): T & Options {
  const defaults: Options = {};
  if (settings) {
    for (const [key, flag] of Object.entries(paths)) {
      const value = settings[key as keyof typeof paths];
      if (value !== undefined) defaults[flag] = value;
    }
    if (settings.claudeProxyPort !== undefined)
      defaults["claude-proxy-port"] = String(settings.claudeProxyPort);
    if (settings.codexProxyPort !== undefined)
      defaults["codex-proxy-port"] = String(settings.codexProxyPort);
    defaults["reuse-built"] = settings.reuseBuilt;
  }
  const combined = { ...defaults, ...options };
  if (options.rebuild || options["no-reuse-built"]) combined["reuse-built"] = false;
  return combined;
}

export function validatedSettings(options: Options): Settings {
  const codex = options["codex-proxy-port"];
  const proxy = options["claude-proxy-port"];
  const settings = previewConfigSchema.parse({
    schemaVersion: 1,
    ...Object.fromEntries(Object.entries(paths).map(([key, flag]) => [key, options[flag]])),
    codexProxyPort: codex === undefined ? undefined : Number(codex),
    claudeProxyPort: proxy === undefined ? undefined : Number(proxy),
    reuseBuilt: withSettings(options)["reuse-built"],
  });
  for (const directory of [
    settings.switchboardDir,
    settings.tuiDir,
    settings.tuiBinDir,
    settings.tuiScriptsDir,
  ]) {
    if (directory !== undefined) {
      const resolved = requireSeparatePlace(requireDurablePlace(resolve(directory)));
      if (!statSync(resolved).isDirectory()) throw new Error(`expected a directory: ${directory}`);
    }
  }
  const roots: string[] = [];
  for (const input of [settings.centralRoot, settings.macARoot, settings.macBRoot]) {
    if (input === undefined) continue;
    const place = resolve(input);
    let root: string;
    try {
      root = requireSeparatePlace(place);
    } catch (error) {
      requireDurablePlace(place);
      throw error;
    }
    requireOutsideRepositories(root);
    requireDurablePlace(root);
    if (
      root.length > 48 ||
      roots.some(
        (other) => root === other || root.startsWith(other + sep) || other.startsWith(root + sep),
      )
    )
      throw new Error("preview roots must be separate and at most 48 characters");
    roots.push(root);
    if (input === settings.centralRoot) {
      if (existsSync(root)) openCentralRoot(root);
    } else openLastingRoot(root);
  }
  liveProviders(options);
  return settings;
}

export function saveSettings(options: Options): string {
  const file = resolve(configPath(options.config));
  settingsLocation(file);
  const settings = validatedSettings(options);
  mkdirSync(dirname(file), { recursive: true, mode: 0o700 });
  privateEntry(dirname(file), true);
  if (privateEntry(file, false)) readSettings(file);
  const next = file + "." + requestIdentity();
  writeFileSync(next, JSON.stringify(settings, null, 2) + "\n", { mode: 0o600, flag: "wx" });
  renameSync(next, file);
  return file;
}
