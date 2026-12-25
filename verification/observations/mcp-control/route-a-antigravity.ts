// Route A's Antigravity half: what a plan declares, which journeys it may run and what the debug
// Host is started with. The Host enrolls the signed-in profile and builds the agent's arguments;
// antigravity-launcher.ts keeps the ACP capture. route-a.ts owns the Host, evidence and cleanup.
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { isAbsolute, join, sep } from "node:path";
import { z } from "zod";
import { canonicalPath } from "../../filesystem-paths.ts";
import { EFFORT_AFTER_LOAD } from "./admission/concurrent-steer-agent-declaration.ts";
import type { ControlPlan } from "./admission/control-plan.ts";
import { isScriptedAgent, launcherSource } from "./antigravity-launcher.ts";

const absolutePath = z.string().refine(isAbsolute, "absolute path required");

export const antigravityPlanSchema = z.strictObject({
  executable: absolutePath,
  /** A home directory that `agy login` already signed in. The Host asks its status, no more. */
  profileHome: absolutePath,
  selection: z.strictObject({
    model: z.string().regex(/^gemini-/, "an Antigravity model ID"),
    effort: z
      .string()
      .min(1)
      .refine(
        (effort) => effort !== EFFORT_AFTER_LOAD,
        `the agent itself returns to ${EFFORT_AFTER_LOAD} effort on load, so it proves nothing`,
      ),
  }),
  mode: z.enum(["auto", "default", "accept-edits", "plan"]).default("auto"),
});
type AntigravityPlan = z.infer<typeof antigravityPlanSchema>;

export const antigravityJourneySchemas = [
  z.strictObject({ kind: z.literal("settingsReloadSeed") }),
  z.strictObject({
    kind: z.literal("settingsReloadReopen"),
    record: absolutePath,
    /** Then close and load the same Session on this Host, and prompt it once more. */
    closeAndLoad: z.literal(true).optional(),
  }),
  z.strictObject({ kind: z.enum(["concurrentSteer", "idleSteer", "routerMcpReach"]) }),
] as const;
const JOURNEYS: ReadonlySet<string> = new Set([
  "settingsReloadSeed",
  "settingsReloadReopen",
  "concurrentSteer",
  "idleSteer",
  "routerMcpReach",
]);

const CLAUDE_TOO: ReadonlySet<string> = new Set(["settingsReloadSeed", "settingsReloadReopen"]);

/** Why this provider cannot run this journey; null when it can. */
export function antigravityJourneyProblem(
  journey: string,
  antigravity: boolean,
  claudeWithEffort: boolean,
): string | null {
  if (claudeWithEffort && !antigravity && CLAUDE_TOO.has(journey)) return null;
  if (JOURNEYS.has(journey))
    return antigravity ? null : `${journey} is commissioned for Antigravity`;
  return antigravity && journey !== "preflight"
    ? `${journey} is commissioned for Claude or Cursor, not Antigravity`
    : null;
}

export function antigravityPromptBudget(journey: string): number {
  return journey === "concurrentSteer" ? 2 : 1;
}

export function antigravitySelection(
  plan: AntigravityPlan,
): Extract<ControlPlan["peer"], { kind: "provider" }>["selection"] {
  return {
    ...plan.selection,
    selectOnCreate: true,
    selectOnRestore: true,
    requiredOptions: {},
  };
}

/** One launch of the debug Host with Antigravity, checked but not yet written. */
export interface AntigravityLaunch {
  readonly agent: string;
  /** A scripted agent rehearses the route and is never evidence about Antigravity. */
  readonly agentKind: "native" | "scripted";
  readonly profileHome: string;
  readonly launcher: string;
  readonly source: string;
  readonly captureFile: string;
  /** The Host's own `HOME`. The Router points agy's settings at it, so it must not be the owner's. */
  readonly hostHome: string;
  readonly reopen: boolean;
}

/**
 * The launcher sits beside the run directory, which the Host itself must create. A reopened Host
 * refuses another executable path, so the path follows from the run directory and the seed's file
 * must still be byte-identical.
 */
export function checkAntigravityLaunch(
  plan: AntigravityPlan,
  runDirectory: string,
  gate: string,
  reopen: boolean,
): AntigravityLaunch {
  const directory = `${runDirectory}-agy`;
  requireProfileHome(plan.profileHome, [
    canonicalPath(join(homedir(), ".codex-router")),
    runDirectory,
    directory,
  ]);
  const agent = realpathSync(plan.executable);
  const launcher = join(directory, "agy.mts");
  const captureFile = join(directory, "capture");
  const source = launcherSource({ agent, gate, captureFile });
  if (!reopen && existsSync(directory))
    throw new Error("a fresh run found another run's Antigravity launcher");
  if (reopen && (!existsSync(launcher) || readFileSync(launcher, "utf8") !== source))
    throw new Error("the reopened Host needs the seed's own Antigravity launcher");
  return {
    agent,
    agentKind: isScriptedAgent(agent) ? "scripted" : "native",
    profileHome: plan.profileHome,
    launcher,
    source,
    captureFile,
    hostHome: join(directory, "home"),
    reopen,
  };
}

/** The debug Host's own rules for a profile, so a wrong plan stops before anything starts. */
function requireProfileHome(home: string, excluded: readonly string[]): void {
  if (excluded.some((root) => home === root || home.startsWith(root + sep)))
    throw new Error("the Antigravity profile home is inside a Router or run directory");
  const status = existsSync(home) ? lstatSync(home) : undefined;
  if (
    status?.isDirectory() !== true ||
    realpathSync(home) !== home ||
    status.uid !== process.getuid?.() ||
    (status.mode & 0o7777) !== 0o700
  )
    throw new Error("the Antigravity profile home must be a canonical owner-private directory");
}

/** Writes the launcher for a fresh run, points it at this lifetime's capture, and names it. */
export function antigravityHostArguments(launch: AntigravityLaunch, capture: string): string[] {
  if (!launch.reopen) {
    mkdirSync(join(launch.launcher, ".."), { mode: 0o700 });
    writeFileSync(launch.launcher, launch.source, { flag: "wx", mode: 0o700 });
    // agy joins the profile's data folder to this one as a relative path, so it has to exist.
    mkdirSync(join(launch.hostHome, ".gemini"), { recursive: true, mode: 0o700 });
  }
  writeFileSync(launch.captureFile, capture, { mode: 0o600 });
  return [
    "--antigravity-acp-executable",
    launch.launcher,
    "--antigravity-profile-home",
    launch.profileHome,
  ];
}
