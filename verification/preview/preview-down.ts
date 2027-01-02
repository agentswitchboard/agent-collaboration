import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  closeSync,
  constants,
  existsSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { homedir, tmpdir, userInfo } from "node:os";
import { join, sep } from "node:path";
import { checkedPreviewPath } from "./preview-accounts.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { readJson, sha512 } from "../release/release-schemas.ts";
import { openCentralRoot, unlockCentral } from "./preview-central-root.ts";
import { restoreSettings } from "./preview-providers.ts";
import { requireSigned } from "./preview-build.ts";
import {
  previewStateSchema,
  port as previewPort,
  protectedPorts,
  stateSentinelName,
  type PreviewState,
  type ProcessRecord,
  type ProductionSnapshot,
  type TeardownReceipt,
} from "./preview-schemas.ts";

const listenerPorts: readonly number[] = [19741, 19742];
const stopSeconds = 25;
const killSeconds = 5;
const childRole = "child of ";

interface ListedProcess {
  readonly pid: number;
  readonly parent: number;
  readonly startedAt: string;
  readonly command: string;
}

/** Output of a read-only system tool. Its exit code 1 with nothing to say means "none". */
function listing(command: string, args: readonly string[]): string {
  const result = spawnSync(command, args, {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    // `ps` writes dates in the person's own language otherwise.
    env: { ...process.env, LC_ALL: "C" },
  });
  if (result.error) throw result.error;
  if (result.status !== 0 && (result.status !== 1 || result.stderr.trim() !== ""))
    throw new Error(`${command} exited ${result.status}: ${result.stderr.trim()}`);
  return result.stdout;
}

/** `comm` only: arguments of other people's processes can hold their tokens. */
export function parseProcesses(text: string): ListedProcess[] {
  return text.split("\n").flatMap((line) => {
    const match = /^\s*(\d+)\s+(\d+)\s+(\S+\s+\S+\s+\d+\s+[\d:]+\s+\d+)\s+(.+?)\s*$/u.exec(line);
    const [, pid, parent, startedAt, command] = match ?? [];
    if (!pid || !parent || !startedAt || !command) return [];
    return [{ pid: Number(pid), parent: Number(parent), startedAt, command }];
  });
}

/** Linux start ticks stay exact across scans even when ps reports a different wall time. */
export function parseLinuxProcStat(stat: string): ListedProcess | undefined {
  const open = stat.indexOf("(");
  const close = stat.lastIndexOf(")");
  if (open < 1 || close <= open + 1) return undefined;
  const pidText = stat.slice(0, open).trim();
  const command = stat.slice(open + 1, close);
  // The fields after comm start at state (3). Keep starttime (22) as a decimal string.
  const fields = stat
    .slice(close + 1)
    .trim()
    .split(/\s+/u);
  const [state, parentText] = fields;
  const startTicks = fields[19];
  if (
    state === "Z" ||
    state === "X" ||
    !/^[1-9]\d*$/u.test(pidText) ||
    parentText === undefined ||
    !/^\d+$/u.test(parentText) ||
    startTicks === undefined ||
    !/^\d+$/u.test(startTicks)
  )
    return undefined;
  const pid = Number(pidText);
  const parent = Number(parentText);
  if (!Number.isSafeInteger(pid) || !Number.isSafeInteger(parent)) return undefined;
  return { pid, parent, startedAt: `linux-ticks:${startTicks}`, command };
}

function isExpectedProcError(error: unknown): boolean {
  return (
    error instanceof Error &&
    "code" in error &&
    typeof error.code === "string" &&
    ["ENOENT", "ESRCH", "EACCES", "EPERM", "ENOTDIR"].includes(error.code)
  );
}

export function listLinuxProcesses(procDir = "/proc"): ListedProcess[] {
  const listed: ListedProcess[] = [];
  for (const name of readdirSync(procDir)) {
    if (!/^[1-9]\d*$/u.test(name)) continue;
    let stat: string;
    try {
      stat = readFileSync(join(procDir, name, "stat"), "utf8");
    } catch (error) {
      // A process can exit or become inaccessible between readdir and readFile.
      if (isExpectedProcError(error)) continue;
      throw error;
    }
    const parsed = parseLinuxProcStat(stat);
    if (parsed === undefined || parsed.pid !== Number(name)) continue;
    // PR_SET_NAME can change comm after execve. The exe link survives thread
    // renames and identifies the binary without exposing command-line arguments.
    let command = parsed.command;
    try {
      const executable = readlinkSync(join(procDir, name, "exe"));
      if (executable) command = executable;
    } catch (error) {
      if (!isExpectedProcError(error)) throw error;
    }
    listed.push({ ...parsed, command });
  }
  return listed;
}

const psCommand = (): string => ["/bin/ps", "/usr/bin/ps"].find(existsSync) ?? "ps";
const lsofCommand = (): string | undefined => ["/usr/sbin/lsof", "/usr/bin/lsof"].find(existsSync);
const ssCommand = (): string | undefined =>
  ["/usr/bin/ss", "/bin/ss", "/sbin/ss", "/usr/sbin/ss"].find(existsSync);

function listProcesses(): ListedProcess[] {
  if (process.platform === "linux") return listLinuxProcesses();
  return parseProcesses(listing(psCommand(), ["-axo", "pid=,ppid=,lstart=,comm="]));
}

function recordOf(role: string, listed: ListedProcess): ProcessRecord {
  return { role, pid: listed.pid, startedAt: listed.startedAt, command: listed.command };
}

export function identifyProcess(role: string, pid: number): ProcessRecord {
  const listed = listProcesses().find((entry) => entry.pid === pid);
  if (listed === undefined) throw new Error(`${role} (process ${pid}) has already ended`);
  return recordOf(role, listed);
}

export function isSameProcess(record: ProcessRecord, listed: readonly ListedProcess[]): boolean {
  return listed.some(
    (entry) =>
      entry.pid === record.pid &&
      entry.startedAt === record.startedAt &&
      entry.command === record.command,
  );
}

export function livingRecords(records: readonly ProcessRecord[]): ProcessRecord[] {
  const listed = listProcesses();
  return records.filter((record) => isSameProcess(record, listed));
}

/** Everything below the recorded processes that still run, such as the agents of a session. */
export function descendantsOf(
  records: readonly ProcessRecord[],
  listed: readonly ListedProcess[] = listProcesses(),
): ProcessRecord[] {
  const known = new Set(records.map((record) => record.pid));
  const found: ProcessRecord[] = [];
  const pending = records.filter((record) => isSameProcess(record, listed));
  for (let parent = pending.pop(); parent !== undefined; parent = pending.pop()) {
    for (const child of listed) {
      if (child.parent !== parent.pid || known.has(child.pid)) continue;
      known.add(child.pid);
      const owner = isChild(parent) ? parent.role : `${childRole}${parent.role}`;
      const record = recordOf(owner, child);
      found.push(record);
      pending.push(record);
    }
  }
  return found;
}

export interface Launch {
  readonly role: string;
  readonly command: readonly [string, ...string[]];
  readonly environment: NodeJS.ProcessEnv;
  readonly directory: string;
  readonly log: string;
  /** Where the lines go that the caller reads; the log when absent. */
  readonly output?: string;
  readonly resumeLog?: boolean;
}

/** Starts a process that outlives this command. The caller records it at once. */
export async function launchProcess(launch: Launch): Promise<ProcessRecord> {
  const [executable, ...args] = launch.command;
  // Node is the person's own installed program; everything else here was just built.
  if (executable !== process.execPath) requireSigned(executable);
  const log = openSync(
    launch.log,
    launch.resumeLog ? constants.O_WRONLY | constants.O_APPEND | constants.O_NOFOLLOW : "ax",
    0o600,
  );
  let output = log;
  try {
    if (launch.output !== undefined) output = openSync(launch.output, "ax", 0o600);
    const child = spawn(executable, args, {
      cwd: launch.directory,
      env: launch.environment,
      detached: true,
      stdio: ["ignore", output, log],
    });
    await new Promise<void>((resolve, reject) => {
      child.once("spawn", resolve);
      child.once("error", reject);
    });
    if (child.pid === undefined) throw new Error(`${launch.role} did not start`);
    child.unref();
    try {
      return identifyProcess(launch.role, child.pid);
    } catch (error) {
      // Nobody would record it, so nobody could stop it later.
      child.kill("SIGKILL");
      throw error;
    }
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    throw new Error(`${reason}\n${logTail(launch.log)}`);
  } finally {
    closeSync(log);
    if (output !== log) closeSync(output);
  }
}

export function logTail(file: string): string {
  const lines = existsSync(file) ? readFileSync(file, "utf8").trimEnd().split("\n") : [];
  return `last lines of ${file}:\n${lines.slice(-25).join("\n")}`;
}

/** Waits for something a started process says or does; fails as soon as that process ends. */
export async function awaitFrom<Found>(
  source: { readonly process: ProcessRecord; readonly log: string },
  what: string,
  seconds: number,
  read: () => Found | undefined,
): Promise<Found> {
  const end = runtimeClock.monotonicNow() + seconds * 1000;
  for (;;) {
    const found = read();
    if (found !== undefined) return found;
    if (livingRecords([source.process]).length === 0)
      throw new Error(`${source.process.role} ended before ${what}\n${logTail(source.log)}`);
    if (runtimeClock.monotonicNow() >= end)
      throw new Error(`${what} took longer than ${seconds} s\n${logTail(source.log)}`);
    await runtimeClock.delay(150);
  }
}

/** Free loopback ports, all held at once so no two are the same. */
export async function reservePorts(count: number, fixedFirst?: number): Promise<number[]> {
  const first = fixedFirst === undefined ? 0 : previewPort.parse(fixedFirst);
  const servers = Array.from({ length: count }, () => createServer());
  try {
    // Bind the signed issuer's port before the OS chooses any ephemeral port.
    const ports: number[] = [];
    for (const server of servers) {
      await new Promise<void>((resolve, reject) => {
        server.once("error", reject);
        server.listen(ports.length === 0 ? first : 0, "127.0.0.1", resolve);
      });
      const address = server.address();
      if (address === null || typeof address === "string") throw new Error("no port");
      ports.push(address.port);
    }
    if (ports.some((port) => protectedPorts.includes(port)))
      throw new Error("the system offered a protected port; run the command again");
    return ports;
  } finally {
    await Promise.all(
      servers.map((server) => new Promise((resolve) => server.close(() => resolve(undefined)))),
    );
  }
}

/** Established connections and listeners of exactly these processes on one port. */
export function connectionsTo(port: number, pids: readonly number[]): string[] {
  if (pids.length === 0) throw new Error("no process to inspect");
  // Without `-a` lsof answers "either of them", which would list every file of every process.
  // Suppress unrelated mount warnings so an empty socket search has empty stderr.
  return listing(lsofCommand() ?? "lsof", [
    "-w",
    "-nP",
    "-a",
    "-p",
    pids.join(","),
    `-iTCP:${port}`,
  ])
    .split("\n")
    .slice(1)
    .filter((line) => line !== "");
}

function listenersOn(ports: readonly number[]): { port: number; pid: number }[] {
  const lsof = lsofCommand();
  return ports.flatMap((port) => {
    if (lsof) {
      const output = listing(lsof, ["-w", "-nP", `-iTCP:${port}`, "-sTCP:LISTEN", "-Fp"]);
      return [...output.matchAll(/^p(\d+)$/gmu)].map(([, pid]) => ({ port, pid: Number(pid) }));
    }
    const ss = ssCommand();
    if (!ss) throw new Error("Cannot check listening ports without lsof or ss");
    const output = listing(ss, ["-H", "-ltnp", "sport", "=", `:${port}`]);
    return output.split("\n").flatMap((line) => {
      if (!line.trim()) return [];
      const owners = [...line.matchAll(/pid=(\d+)/gu)];
      // A socket is still open when ss cannot show its owner.
      if (!owners.length) return [{ port, pid: 0 }];
      return owners.map(([, pid]) => ({ port, pid: Number(pid) }));
    });
  });
}

export function snapshotProduction(
  launchAgents = join(homedir(), "Library", "LaunchAgents"),
): ProductionSnapshot {
  const listeners = listenersOn(listenerPorts);
  // Other `codex-router` processes are the tool bridges of open chats; they come and go.
  const serving = new Set(listeners.map((listener) => listener.pid));
  const names = existsSync(launchAgents) ? readdirSync(launchAgents).toSorted() : [];
  return {
    routers: listProcesses()
      .filter((entry) => serving.has(entry.pid))
      .map((entry) => recordOf("production Router", entry))
      .toSorted((one, other) => one.pid - other.pid),
    listeners,
    launchAgents: names.flatMap((name) => {
      const file = join(launchAgents, name);
      return lstatSync(file).isFile() ? [{ name, sha512: sha512(readFileSync(file)) }] : [];
    }),
  };
}

/** What differs, in words; empty when production is as it was. */
export function productionChanges(before: ProductionSnapshot, after: ProductionSnapshot): string[] {
  const changes: string[] = [];
  const compare = (what: string, one: unknown, other: unknown): void => {
    if (JSON.stringify(one) !== JSON.stringify(other))
      changes.push(`${what}: ${JSON.stringify(one)} -> ${JSON.stringify(other)}`);
  };
  compare("production Router processes", before.routers, after.routers);
  compare("production listeners", before.listeners, after.listeners);
  compare("LaunchAgents", before.launchAgents, after.launchAgents);
  return changes;
}

function temporaryFolders(): string[] {
  return ["/private/tmp", realpathSync(tmpdir())];
}

/** The longest thing below it is a Unix socket, which macOS limits to 104 bytes. */
const stateDirectoryLimit = 50;

/** Makes the folder that this run owns and may remove again. */
export function createStateDirectory(requested: string): string {
  const directory = checkedPreviewPath(requested);
  if (!temporaryFolders().some((folder) => directory.startsWith(folder + sep)))
    throw new Error(`--state-dir must lie in system temp, such as /private/tmp/sb-preview-1`);
  if (directory.length > stateDirectoryLimit)
    throw new Error(`--state-dir is too long for Unix sockets; use /private/tmp/sb-preview-1`);
  const entry = lstatSync(directory, { throwIfNoEntry: false });
  if (entry && (!entry.isDirectory() || entry.uid !== userInfo().uid))
    throw new Error(`${directory} must be your own directory`);
  if (entry && readdirSync(directory).length > 0)
    throw new Error(`${directory} is not empty; take that preview down first`);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  chmodSync(directory, 0o700);
  // The launcher checks the parent of a populated temporary Router root.
  writeFileSync(join(directory, ".preview-state"), "", { mode: 0o600, flag: "wx" });
  writeFileSync(join(directory, stateSentinelName), `${directory}\n`, { mode: 0o600, flag: "wx" });
  return directory;
}

export function saveState(state: PreviewState): void {
  const file = join(state.stateDirectory, "state.json");
  const next = `${file}.next`;
  const text = JSON.stringify(previewStateSchema.parse(state), null, 2);
  writeFileSync(next, `${text}\n`, { mode: 0o600 });
  renameSync(next, file);
}

export function loadState(requested: string): PreviewState {
  const directory = realpathSync(requested);
  const state = readJson(join(directory, "state.json"), previewStateSchema);
  if (state.stateDirectory !== directory)
    throw new Error(`${directory} holds the state of ${state.stateDirectory}`);
  return state;
}

function assertOwnStateDirectory(directory: string): void {
  const entry = lstatSync(directory);
  const sentinel = join(directory, stateSentinelName);
  if (
    !entry.isDirectory() ||
    entry.uid !== userInfo().uid ||
    realpathSync(directory) !== directory ||
    !temporaryFolders().some((folder) => directory.startsWith(folder + sep)) ||
    !lstatSync(sentinel, { throwIfNoEntry: false })?.isFile() ||
    readFileSync(sentinel, "utf8") !== `${directory}\n`
  )
    throw new Error(`${directory} is not a folder that a preview made; it stays`);
}

export function removeStateDirectory(directory: string): void {
  assertOwnStateDirectory(directory);
  rmSync(directory, { recursive: true });
}

function signal(record: ProcessRecord, name: "SIGTERM" | "SIGKILL"): void {
  try {
    process.kill(record.pid, name);
  } catch (error) {
    // It ended between the look and the signal.
    if (!(error instanceof Error && "code" in error && error.code === "ESRCH")) throw error;
  }
}

/** Signals one recorded process, but only while it still is that process. */
export async function stopRecorded(
  record: ProcessRecord,
): Promise<"stopped" | "leftAlone" | "running"> {
  if (livingRecords([record]).length === 0) return "leftAlone";
  for (const [name, seconds] of [
    ["SIGTERM", stopSeconds],
    ["SIGKILL", killSeconds],
  ] as const) {
    if (livingRecords([record]).length === 0) return "stopped";
    signal(record, name);
    const end = runtimeClock.monotonicNow() + seconds * 1000;
    while (runtimeClock.monotonicNow() < end) {
      if (livingRecords([record]).length === 0) return "stopped";
      await runtimeClock.delay(100);
    }
  }
  return "running";
}

export interface TeardownOptions {
  /** Tests give their own; a preview compares with the real one. */
  readonly productionNow?: () => ProductionSnapshot;
}

export function isChild(record: ProcessRecord): boolean {
  return record.role.startsWith(childRole);
}

/**
 * Stops what this run started, newest first, and then what those processes left behind. A Host
 * starts a child again that it loses, so the children wait until their Host has ended.
 */
export async function takeDown(
  state: PreviewState,
  options: TeardownOptions = {},
): Promise<TeardownReceipt> {
  assertOwnStateDirectory(state.stateDirectory);
  const productionPids = new Set(
    [...state.production.routers, ...(options.productionNow ?? snapshotProduction)().routers].map(
      (record) => record.pid,
    ),
  );
  const preview = state.processes.filter((record) => !productionPids.has(record.pid));
  // Look before the first signal: afterwards an orphan can no longer be traced to its parent.
  const children = [...state.processes.filter(isChild), ...descendantsOf(preview)];
  const started = state.processes.filter((record) => !isChild(record)).toReversed();
  const outcomes: Record<"stopped" | "leftAlone" | "running", ProcessRecord[]> = {
    stopped: [],
    leftAlone: [],
    running: [],
  };
  for (const record of [...started, ...children])
    outcomes[productionPids.has(record.pid) ? "leftAlone" : await stopRecorded(record)].push(
      record,
    );
  const openPorts = listenersOn(state.ports).map((listener) => listener.port);
  const changes = productionChanges(
    state.production,
    (options.productionNow ?? snapshotProduction)(),
  );
  const clean = outcomes.running.length === 0 && openPorts.length === 0;
  // What still runs keeps its files, and the state that names it.
  if (clean) {
    restoreSettings(state.stateDirectory);
    if (state.centralRoot) unlockCentral(openCentralRoot(state.centralRoot), state.stateDirectory);
    removeStateDirectory(state.stateDirectory);
  }
  return {
    stopped: outcomes.stopped,
    leftAlone: outcomes.leftAlone,
    stillRunning: outcomes.running,
    openPorts,
    productionUnchanged: changes.length === 0,
    productionChanges: changes,
    stateRemoved: clean,
  };
}

export function teardownSucceeded(receipt: TeardownReceipt): boolean {
  return receipt.stateRemoved && receipt.productionUnchanged;
}

export function renderTeardown(receipt: TeardownReceipt): string {
  const line = (record: ProcessRecord): string =>
    `  ${record.role} (${record.pid}, ${record.command.split("/").at(-1)})`;
  return [
    `stopped ${receipt.stopped.length} recorded processes`,
    ...receipt.stopped.map(line),
    `left alone, no signal sent: ${receipt.leftAlone.length}`,
    `still running: ${receipt.stillRunning.length}`,
    ...receipt.stillRunning.map(line),
    `preview ports still open: ${receipt.openPorts.join(", ") || "none"}`,
    `production Router, ports and LaunchAgents: ${receipt.productionUnchanged ? "unchanged" : "CHANGED"}`,
    ...receipt.productionChanges.map((change) => `  ${change}`),
    `state folder: ${receipt.stateRemoved ? "removed" : "KEPT"}`,
    "",
  ].join("\n");
}
