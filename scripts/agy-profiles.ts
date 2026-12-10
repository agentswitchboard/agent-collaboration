import { spawn } from "node:child_process";
import { lstatSync, mkdirSync, readdirSync, realpathSync } from "node:fs";
import { constants } from "node:os";
import { isAbsolute, join, relative, resolve } from "node:path";
import process from "node:process";

const appDataName = "antigravity-cli";
const tokenName = "antigravity-oauth-token";
const profileNamePattern = /^[a-z0-9][a-z0-9_-]{0,47}$/;
const authEnvironmentPrefix = /^(AGY|GEMINI|GOOGLE|ANTIGRAVITY|GCLOUD|CLOUDSDK)_/;

type NativeAction = "login" | "acp" | "usage";
type Command = { kind: "list"; root: string | undefined } | NativeCommand;

interface NativeCommand {
  readonly kind: NativeAction;
  readonly name: string;
  readonly root: string | undefined;
  readonly executable: string;
}

interface ProfileRoot {
  readonly home: string;
  readonly directory: string;
  readonly owner: number;
}

type ChildOutcome =
  | { kind: "exited"; code: number }
  | { kind: "signaled"; signal: NodeJS.Signals }
  | { kind: "start-failed" };

class LauncherError extends Error {}

function parseCommand(argv: readonly string[]): Command {
  const [kind, ...args] = argv;
  if (kind !== "list" && kind !== "login" && kind !== "acp" && kind !== "usage") {
    throw new LauncherError("invalid command; expected list, login, acp or usage");
  }

  const name = kind === "list" ? undefined : args.shift();
  let root: string | undefined;
  let executable: string | undefined;
  for (let index = 0; index < args.length; index += 2) {
    const flag = args[index];
    const value = args[index + 1];
    if (!value || value.includes("\0") || value.startsWith("--")) {
      throw new LauncherError("invalid option or missing option value");
    }
    if (flag === "--root" && root === undefined) {
      root = value;
    } else if (flag === "--agy" && kind !== "list" && executable === undefined) {
      executable = value;
    } else {
      throw new LauncherError("unknown or duplicate option");
    }
  }

  if (kind === "list") return { kind, root };
  if (name === undefined || !profileNamePattern.test(name)) {
    throw new LauncherError("invalid profile name");
  }
  return { kind, name, root, executable: executable ?? "agy" };
}

function unsafePath(): LauncherError {
  return new LauncherError("unsafe profile path or permissions");
}

function resolveProfileRoot(requestedRoot: string | undefined): ProfileRoot {
  const owner = process.getuid?.();
  if ((process.platform !== "darwin" && process.platform !== "linux") || owner === undefined) {
    throw new LauncherError("only macOS and Linux are supported");
  }

  const home = process.env.HOME;
  if (!home || !isAbsolute(home)) throw new LauncherError("expected an absolute HOME");

  try {
    const realHome = realpathSync(home);
    if (!lstatSync(realHome).isDirectory()) throw unsafePath();
    if (requestedRoot === undefined) {
      return { home: realHome, directory: join(realHome, ".codex-router/agy-profiles"), owner };
    }
    if (requestedRoot.split("/").includes("..")) throw unsafePath();

    // Resolve only the prefix through HOME. Inspect every component below it with lstat.
    const segments = resolve(requestedRoot).slice(1).split("/");
    let prefix = "/";
    for (const [index, segment] of segments.entries()) {
      if (realpathSync(prefix) === realHome && segment) {
        return { home: realHome, directory: join(realHome, ...segments.slice(index)), owner };
      }
      prefix = join(prefix, segment);
    }
    throw unsafePath();
  } catch {
    throw unsafePath();
  }
}

function permissionBits(mode: number): number {
  return mode & 0o7777;
}

function createPrivateDirectory(directory: string): void {
  // Keep an unusual caller umask from removing the owner bits. Restore it before spawning agy.
  const previousMask = process.umask(0o077);
  try {
    mkdirSync(directory, { mode: 0o700 });
  } catch (error) {
    if (!(error instanceof Error && "code" in error && error.code === "EEXIST")) throw error;
  } finally {
    process.umask(previousMask);
  }
}

function inspectDirectory(
  root: ProfileRoot,
  directory: string,
  options: { readonly privateMode: boolean; readonly create: boolean },
): boolean {
  let metadata = lstatSync(directory, { throwIfNoEntry: false });
  if (metadata === undefined && options.create) {
    createPrivateDirectory(directory);
    metadata = lstatSync(directory);
  }
  if (metadata === undefined) return false;
  if (
    !metadata.isDirectory() ||
    metadata.uid !== root.owner ||
    (options.privateMode && permissionBits(metadata.mode) !== 0o700)
  ) {
    throw unsafePath();
  }
  return true;
}

function inspectRoot(root: ProfileRoot, create: boolean): boolean {
  let directory = root.home;
  for (const segment of relative(root.home, root.directory).split("/")) {
    directory = join(directory, segment);
    if (!inspectDirectory(root, directory, { privateMode: directory === root.directory, create })) {
      return false;
    }
  }
  return true;
}

function inspectProfile(root: ProfileRoot, name: string, create: boolean): boolean {
  let directory = root.directory;
  for (const segment of [name, ".gemini", appDataName]) {
    directory = join(directory, segment);
    if (!inspectDirectory(root, directory, { privateMode: true, create })) return false;
  }

  const token = lstatSync(join(directory, tokenName), { throwIfNoEntry: false });
  if (token === undefined) return false;
  if (
    !token.isFile() ||
    token.uid !== root.owner ||
    permissionBits(token.mode) !== 0o600 ||
    token.size <= 0
  ) {
    throw unsafePath();
  }
  return true;
}

function listProfiles(root: ProfileRoot): string {
  if (!inspectRoot(root, false)) return "";

  // Finish validation before emitting any rows so one unsafe entry cannot yield a partial list.
  return readdirSync(root.directory)
    .sort()
    .map((name): string => {
      if (!profileNamePattern.test(name)) throw unsafePath();
      return `${name}\t${inspectProfile(root, name, false) ? "signed in" : "not signed in"}\n`;
    })
    .join("");
}

function childEnvironment(profileHome: string | undefined): NodeJS.ProcessEnv {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (authEnvironmentPrefix.test(key)) delete env[key];
  }
  env.AGY_CLI_FORCE_FILE_TOKEN_STORAGE = "1";
  if (profileHome !== undefined) {
    env.HOME = profileHome;
    env.USERPROFILE = profileHome;
  }
  return env;
}

function waitForNativeChild(
  executable: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): Promise<ChildOutcome> {
  return new Promise((settle): void => {
    const child = spawn(executable, args, { env, stdio: "inherit", shell: false, detached: false });
    const forwardInterrupt = (): void => {
      child.kill("SIGINT");
    };
    const forwardTerminate = (): void => {
      child.kill("SIGTERM");
    };
    let startupFailed = false;

    process.on("SIGINT", forwardInterrupt);
    process.on("SIGTERM", forwardTerminate);
    child.on("error", (): void => {
      startupFailed = child.pid === undefined;
    });
    child.once("close", (code, signal): void => {
      process.off("SIGINT", forwardInterrupt);
      process.off("SIGTERM", forwardTerminate);
      if (startupFailed) settle({ kind: "start-failed" });
      else if (signal !== null) settle({ kind: "signaled", signal });
      else if (code !== null) settle({ kind: "exited", code });
      else settle({ kind: "start-failed" });
    });
  });
}

function launchNative(command: NativeCommand, root: ProfileRoot): Promise<ChildOutcome> {
  const profileHome = join(root.directory, command.name);
  if (command.kind === "usage") {
    return waitForNativeChild(
      command.executable,
      ["usage", "--json"],
      childEnvironment(profileHome),
    );
  }

  const geminiDirectory = relative(root.home, join(profileHome, ".gemini"));
  const args = ["acp"];
  if (command.kind === "login") args.push("--login");
  args.push("--gemini-dir", geminiDirectory, "--app-data-dir", appDataName, "--disable-telemetry");
  return waitForNativeChild(command.executable, args, childEnvironment(undefined));
}

function applyChildOutcome(outcome: ChildOutcome): void {
  switch (outcome.kind) {
    case "start-failed":
      throw new LauncherError("could not start agy child");
    case "exited":
      process.exitCode = outcome.code;
      return;
    case "signaled":
      process.exitCode = 128 + constants.signals[outcome.signal];
      // Node reserves SIGUSR1 for the inspector. Keep its shell status without raising it here.
      if (outcome.signal !== "SIGUSR1") process.kill(process.pid, outcome.signal);
      return;
    default:
      return assertNever(outcome);
  }
}

function assertNever(_outcome: never): never {
  throw new LauncherError("unknown agy child outcome");
}

async function main(): Promise<void> {
  const command = parseCommand(process.argv.slice(2));
  const root = resolveProfileRoot(command.root);
  if (command.kind === "list") {
    let output: string;
    try {
      output = listProfiles(root);
    } catch {
      throw unsafePath();
    }
    process.stdout.write(output);
    return;
  }

  const login = command.kind === "login";
  let signedIn: boolean;
  try {
    signedIn = inspectRoot(root, login) && inspectProfile(root, command.name, login);
  } catch {
    throw unsafePath();
  }
  if (login && signedIn) throw new LauncherError("profile already signed in");
  if (!login && !signedIn) throw new LauncherError("profile is not signed in");

  const outcome = await launchNative(command, root).catch((): ChildOutcome => ({
    kind: "start-failed",
  }));
  applyChildOutcome(outcome);
}

try {
  await main();
} catch (error) {
  process.stderr.write(
    `agy-profiles: ${error instanceof LauncherError ? error.message : "launcher failed"}\n`,
  );
  process.exitCode = 1;
}
