// What a live run inherits from whoever started it. A test agent never gets the starter's pane,
// messages, sign-in or agent settings, so the debug Host's environment is built here and nowhere else.

/** `GROK_BUILD_` is Cursor's second set of sign-in variables. */
const STARTER_PREFIXES = [
  "AGENTSTUDIO_",
  "ORCA_",
  "CLAUDE",
  "ANTHROPIC_",
  "CODEX_",
  "CURSOR_",
  "ANTIGRAVITY_",
  "GEMINI_",
  "SWITCHBOARD_",
  "GROK_BUILD_",
] as const;

const belongsToStarter = (name: string): boolean =>
  STARTER_PREFIXES.some((prefix) => name.startsWith(prefix));

/** The starter's environment without its own variables, then what the driver sets itself. */
export function isolatedEnvironment(
  starter: NodeJS.ProcessEnv,
  driver: Readonly<Record<string, string>>,
): NodeJS.ProcessEnv {
  const kept = Object.entries(starter).filter(([name]) => !belongsToStarter(name));
  return { ...Object.fromEntries(kept), ...driver };
}

/** Names, never values, of starter variables still present that the driver did not set. */
export function inheritedStarterNames(
  environment: NodeJS.ProcessEnv,
  driver: Readonly<Record<string, string>>,
): string[] {
  return Object.keys(environment)
    .filter((name) => belongsToStarter(name) && !Object.hasOwn(driver, name))
    .sort();
}
