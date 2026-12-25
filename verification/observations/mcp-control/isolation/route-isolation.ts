// When Route A runs the isolation checks, and what it writes down. Each check saves its names and
// counts first and then fails the run, so a refused run still shows why.
import { lstatSync, mkdirSync, readdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { saveRecord } from "../../runtime/runtime-plan.ts";
import {
  antigravityStartProblems,
  observeAntigravityStart,
  type AntigravityStart,
} from "./antigravity-start-check.ts";
import { claudeStartProblems, observeClaudeStart } from "./claude-start-check.ts";
import {
  answeringModelProblems,
  readTranscriptOffer,
  transcriptProblems,
} from "./claude-transcript-check.ts";
import { inheritedStarterNames } from "./starter-environment.ts";

/**
 * Observed with Cursor 2026.12.15: tool servers and hooks come from the home folder whatever
 * CURSOR_CONFIG_DIR says, and in an empty home the program is signed out.
 */
export function refuseLiveCursor(): void {
  throw new Error(
    "live Cursor runs are refused: Cursor loads tool servers and hooks from the owner's home, and " +
      "is signed out in an empty one. A debug Cursor home with its own sign-in is needed first",
  );
}

/**
 * Beside the run directory, which the Host itself must create. The Host starts Claude once while it
 * starts, so the folder has to exist and be checked before that. A reopened run finds its Session
 * here.
 */
const claudeFolder = (runDirectory: string): string => `${runDirectory}-claude`;
export const claudeSettingsFolder = (runDirectory: string): string =>
  join(claudeFolder(runDirectory), "settings");
/** Has the same parent folders as the run's workspace, so Claude looks for project files alike. */
const claudeStartFolder = (runDirectory: string): string =>
  join(claudeFolder(runDirectory), "start");

/**
 * Every Claude plan declares Haiku. In plan mode Claude answers a Haiku Session with another model,
 * while the Session and its readback still say Haiku, so only the transcript can show it.
 */
const DECLARED_CLAUDE = "claude-haiku-";

interface DriverEnvironment {
  readonly environment: NodeJS.ProcessEnv;
  /** The variables the driver set itself. */
  readonly driver: Readonly<Record<string, string>>;
}

function requireIsolated(check: string, problems: readonly string[]): void {
  if (problems.length > 0)
    throw new Error(`isolation check ${check} failed: ${problems.join("; ")}`);
}

const inheritedProblems = (input: DriverEnvironment): string[] =>
  inheritedStarterNames(input.environment, input.driver).map(
    (name) => `the starter's variable is still set: ${name}`,
  );

export function prepareClaudeSettings(folder: string, reopen: boolean): void {
  if (!reopen) mkdirSync(folder, { mode: 0o700, recursive: true });
  const status = lstatSync(folder);
  if (
    !status.isDirectory() ||
    realpathSync(folder) !== folder ||
    status.uid !== process.getuid?.() ||
    (status.mode & 0o777) !== 0o700
  )
    throw new Error("the run's Claude settings folder is not a private directory");
  if (!reopen && readdirSync(folder).length > 0)
    throw new Error("a fresh run found used Claude settings");
}

/** Before the Host starts, because the Host starts Claude at once. */
export async function checkClaudeBeforeHost(
  input: DriverEnvironment & {
    readonly claude: string;
    readonly runDirectory: string;
    readonly reopen: boolean;
    readonly evidence: string;
  },
): Promise<void> {
  prepareClaudeSettings(claudeSettingsFolder(input.runDirectory), input.reopen);
  const workingDirectory = claudeStartFolder(input.runDirectory);
  mkdirSync(workingDirectory, { mode: 0o700, recursive: true });
  const start = await observeClaudeStart({
    claude: input.claude,
    environment: input.environment,
    workingDirectory,
  });
  const problems = [...inheritedProblems(input), ...claudeStartProblems(start)];
  saveRecord(join(input.evidence, "isolation-before.json"), { ...start, problems });
  requireIsolated("before the first prompt", problems);
}

/** Before the Host starts, because the Host starts `agy` at once. A scripted agent loads nothing. */
export function checkAntigravityBeforeHost(
  input: DriverEnvironment & {
    readonly agent: string;
    readonly agentKind: "native" | "scripted";
    readonly home: string;
    readonly evidence: string;
  },
): void {
  const start: AntigravityStart =
    input.agentKind === "native"
      ? observeAntigravityStart(input.agent, input.environment, input.home)
      : { servers: [], settingsFiles: [] };
  const problems = [...inheritedProblems(input), ...antigravityStartProblems(start)];
  saveRecord(join(input.evidence, "isolation-before.json"), {
    agentKind: input.agentKind,
    ...start,
    problems,
  });
  requireIsolated("before the first prompt", problems);
}

/**
 * After the Host stopped. A finished journey must leave a transcript to read. A preflight opens no
 * Session, and a run that failed early may not have reached one.
 */
export function checkClaudeAfterTurns(input: {
  readonly runDirectory: string;
  readonly evidence: string;
  readonly sessionExpected: boolean;
}): void {
  const offer = readTranscriptOffer(join(claudeSettingsFolder(input.runDirectory), "projects"));
  const problems =
    offer.transcripts === 0 && !input.sessionExpected
      ? []
      : [
          ...transcriptProblems(offer, input.runDirectory),
          ...answeringModelProblems(offer, DECLARED_CLAUDE),
        ];
  saveRecord(join(input.evidence, "isolation-after.json"), { ...offer, problems });
  requireIsolated("after the turns", problems);
}
