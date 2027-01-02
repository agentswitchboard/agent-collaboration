import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { createWriteStream, openSync, closeSync, readdirSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { lstat, readFile, realpath } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";
import { createInterface } from "node:readline";
import type { Artifact } from "../declaration.ts";
import { Receipt } from "../receipt.ts";
import { beginCommandLedger } from "./command-ledger.ts";

export function shellQuote(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}
export async function fingerprint(path: string): Promise<string> {
  return createHash("sha256")
    .update(await readFile(path))
    .digest("hex");
}
export async function privateDirectory(path: string): Promise<void> {
  const info = await lstat(path);
  if (
    !info.isDirectory() ||
    info.isSymbolicLink() ||
    info.uid !== process.getuid?.() ||
    (info.mode & 0o077) !== 0 ||
    (await realpath(path)) !== path
  )
    throw new Error("canonical owner-private directory required");
}
export async function qualifyArtifact(artifact: Artifact, cwd?: string): Promise<void> {
  if ((await fingerprint(artifact.path)) !== artifact.sha256)
    throw new Error("artifact hash mismatch");
  const options = cwd === undefined ? {} : { cwd };
  const verified = await command(
    "/usr/bin/codesign",
    ["--verify", "--strict", artifact.path],
    options,
  );
  if (verified.exit !== 0) throw new Error("artifact signature verification failed");
  const metadata = await command(
    "/usr/bin/codesign",
    ["-d", "--verbose=4", artifact.path],
    options,
  );
  if (
    metadata.exit !== 0 ||
    !metadata.stderr.includes(`Identifier=${artifact.identifier}\n`) ||
    !metadata.stderr.includes(`TeamIdentifier=${artifact.team}\n`)
  )
    throw new Error("artifact signature identity mismatch");
}
export async function command(
  executable: string,
  arguments_: readonly string[],
  options: {
    timeoutSeconds?: number;
    cwd?: string;
    input?: string;
    environment?: NodeJS.ProcessEnv;
  } = {},
): Promise<{ stdout: string; stderr: string; exit: number | null }> {
  const ledger = beginCommandLedger({
    executable,
    arguments: arguments_,
    cwd: options.cwd ?? process.cwd(),
    environment: options.environment ?? process.env,
    mode: "command",
  });
  const child = spawn(executable, arguments_, {
    stdio: ["pipe", "pipe", "pipe"],
    signal: AbortSignal.timeout((options.timeoutSeconds ?? 30) * 1000),
    ...(options.environment === undefined ? {} : { env: options.environment }),
    ...(options.cwd === undefined ? {} : { cwd: options.cwd }),
  });
  if (child.pid !== undefined) ledger?.spawned(child.pid);
  let stdout = "";
  let stderr = "";
  child.stdin.on("error", (): void => {});
  child.stdin.end(options.input);
  child.stdout.on("data", (chunk: Buffer): void => {
    stdout += chunk.toString();
    if (stdout.length > 16 * 1024 * 1024) child.kill("SIGTERM");
  });
  child.stderr.on("data", (chunk: Buffer): void => {
    stderr += chunk.toString();
    if (stderr.length > 1024 * 1024) child.kill("SIGTERM");
  });
  const exit = await new Promise<number | null>((resolve, reject): void => {
    let ended = false;
    child.once("error", (error): void => {
      if (!ended) {
        ended = true;
        ledger?.ended({ pid: child.pid ?? null, exit: null, signal: null, error: error.name });
      }
      reject(error);
    });
    child.once("close", (code, signal): void => {
      if (!ended) {
        ended = true;
        ledger?.ended({ pid: child.pid ?? null, exit: code, signal, error: null });
      }
      resolve(code);
    });
  });
  return { stdout, stderr, exit };
}
export function parseLinuxProcStatStartTime(stat: string): string {
  // The parenthesized comm can itself contain spaces and closing parentheses.
  const close = stat.lastIndexOf(")");
  if (close === -1) throw new Error("missing closing parenthesis for Linux proc stat comm");
  // The suffix starts at field 3 (state), so field 22 (starttime) is at index 19.
  const startTime = stat
    .slice(close + 1)
    .trim()
    .split(/\s+/u)[19];
  if (startTime === undefined || !/^\d+$/u.test(startTime))
    throw new Error("missing or invalid Linux proc stat starttime");
  return startTime;
}

interface LinuxProcStatEntry {
  readonly pid: number;
  readonly ppid: number;
  readonly identity: string;
}

function isErrorCode(error: unknown, codes: readonly string[]): boolean {
  return (
    error instanceof Error &&
    "code" in error &&
    typeof error.code === "string" &&
    codes.includes(error.code)
  );
}

function parseLinuxProcStatEntry(stat: string): LinuxProcStatEntry | undefined {
  const open = stat.indexOf("(");
  const close = stat.lastIndexOf(")");
  if (open < 1 || close <= open + 1) return undefined;
  const pidText = stat.slice(0, open).trim();
  const fields = stat
    .slice(close + 1)
    .trim()
    .split(/\s+/u);
  const ppidText = fields[1];
  const startTime = fields[19];
  if (
    !/^[1-9]\d*$/u.test(pidText) ||
    ppidText === undefined ||
    !/^\d+$/u.test(ppidText) ||
    startTime === undefined ||
    !/^\d+$/u.test(startTime)
  )
    return undefined;
  const pid = Number(pidText);
  const ppid = Number(ppidText);
  if (!Number.isSafeInteger(pid) || !Number.isSafeInteger(ppid)) return undefined;
  return { pid, ppid, identity: `linux:${pid}:${startTime}` };
}

export function collectLinuxDescendants(rootPid: number, procDir = "/proc"): Map<number, string> {
  const childrenByParent = new Map<number, LinuxProcStatEntry[]>();
  for (const name of readdirSync(procDir)) {
    if (!/^[1-9]\d*$/u.test(name)) continue;
    let stat: string;
    try {
      stat = readFileSync(join(procDir, name, "stat"), "utf8");
    } catch (error) {
      if (isErrorCode(error, ["ENOENT", "ESRCH", "EACCES", "EPERM", "ENOTDIR"])) continue;
      throw error;
    }
    const entry = parseLinuxProcStatEntry(stat);
    if (entry === undefined || entry.pid !== Number(name)) continue;
    const siblings = childrenByParent.get(entry.ppid) ?? [];
    siblings.push(entry);
    childrenByParent.set(entry.ppid, siblings);
  }
  const descendants = new Map<number, string>();
  const queue = [rootPid];
  const visited = new Set<number>([rootPid]);
  for (let current = queue.shift(); current !== undefined; current = queue.shift()) {
    for (const child of childrenByParent.get(current) ?? []) {
      if (visited.has(child.pid)) continue;
      visited.add(child.pid);
      descendants.set(child.pid, child.identity);
      queue.push(child.pid);
    }
  }
  return descendants;
}

export interface LinuxDescendantStatus {
  readonly pid: number;
  readonly identityMatches: boolean;
}

export function inspectLinuxDescendants(
  expected: ReadonlyMap<number, string>,
  procDir = "/proc",
): LinuxDescendantStatus[] {
  const remaining: LinuxDescendantStatus[] = [];
  for (const [pid, expectedIdentity] of expected) {
    let stat: string;
    try {
      stat = readFileSync(join(procDir, String(pid), "stat"), "utf8");
    } catch (error) {
      if (isErrorCode(error, ["ENOENT", "ESRCH"])) continue;
      throw error;
    }
    const observed = `linux:${pid}:${parseLinuxProcStatStartTime(stat)}`;
    remaining.push({ pid, identityMatches: observed === expectedIdentity });
  }
  return remaining;
}

export function readProcessIdentity(pid: number): string {
  if (process.platform === "linux") {
    const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
    return `linux:${pid}:${parseLinuxProcStatStartTime(stat)}`;
  }
  return execFileSync("/bin/ps", ["-p", String(pid), "-o", "pid=,lstart=,comm="], {
    encoding: "utf8",
  });
}

export class OwnedProcess {
  readonly child: ChildProcess;
  readonly identity: string;
  readonly done: Promise<number | null>;
  readonly receipt: Receipt;
  private readonly descendants = new Map<number, string>();
  private readonly lines: string[] = [];
  private outputOverflow = false;
  private readonly listeners = new Set<(line: string) => void>();
  constructor(input: {
    executable: string;
    arguments: readonly string[];
    environment: NodeJS.ProcessEnv;
    cwd: string;
    name: string;
    receipt: Receipt;
  }) {
    if (process.platform === "linux") {
      readProcessIdentity(process.pid);
    } else {
      execFileSync("/bin/ps", ["-p", String(process.pid), "-o", "pid=,lstart=,comm="], {
        stdio: "pipe",
      });
    }
    this.receipt = input.receipt;
    // Fail before spawning if either exclusive evidence file cannot be created.
    const outputDescriptor = openSync(
      `${input.receipt.directory}/${input.name}.stdout`,
      "wx",
      0o600,
    );
    let errorDescriptor: number;
    try {
      errorDescriptor = openSync(`${input.receipt.directory}/${input.name}.stderr`, "wx", 0o600);
    } catch (failure: unknown) {
      closeSync(outputDescriptor);
      throw failure;
    }
    const output = createWriteStream("", { fd: outputDescriptor });
    const error = createWriteStream("", { fd: errorDescriptor });
    for (const stream of [output, error])
      stream.on("error", (): void => {
        this.outputOverflow = true;
      });
    const ledger = beginCommandLedger({
      executable: input.executable,
      arguments: input.arguments,
      cwd: input.cwd,
      environment: input.environment,
      mode: "daemon",
    });
    this.child = spawn(input.executable, input.arguments, {
      cwd: input.cwd,
      env: input.environment,
      stdio: ["pipe", "pipe", "pipe"],
    });
    if (this.child.pid !== undefined) ledger?.spawned(this.child.pid);
    this.child.stdout?.pipe(output);
    this.child.stderr?.pipe(error);
    if (this.child.stdout !== null)
      createInterface({ input: this.child.stdout }).on("line", (line: string): void => {
        if (this.listeners.size > 0) for (const listener of this.listeners) listener(line);
        else if (this.lines.length < 4096) this.lines.push(line);
        else this.outputOverflow = true;
      });
    if (this.child.pid === undefined) throw new Error("child PID unavailable");
    this.identity = readProcessIdentity(this.child.pid);
    this.done = new Promise<number | null>((resolve, reject): void => {
      let ended = false;
      this.child.once("error", (error): void => {
        if (!ended) {
          ended = true;
          ledger?.ended({
            pid: this.child.pid ?? null,
            exit: null,
            signal: null,
            error: error.name,
          });
        }
        reject(error);
      });
      this.child.once("exit", (code, signal): void => {
        if (!ended) {
          ended = true;
          ledger?.ended({ pid: this.child.pid ?? null, exit: code, signal, error: null });
        }
        resolve(code);
      });
    });
  }
  get pid(): number {
    if (this.child.pid === undefined) throw new Error("child PID missing");
    return this.child.pid;
  }
  checkOutput(): void {
    if (this.outputOverflow)
      throw new Error("owned output capture incomplete; observation invalid");
  }
  async line(seconds = 30): Promise<string> {
    const deadline = Date.now() + seconds * 1000;
    while (Date.now() < deadline) {
      this.checkOutput();
      const line = this.lines.shift();
      if (line !== undefined) return line;
      if (this.child.exitCode !== null || this.child.signalCode !== null)
        throw new Error("owned child ended before reply");
      await setTimeout(25);
    }
    throw new Error("owned reply deadline exceeded");
  }
  subscribe(listener: (line: string) => void): () => void {
    this.checkOutput();
    this.listeners.add(listener);
    for (const line of this.lines.splice(0)) listener(line);
    return (): void => {
      this.listeners.delete(listener);
    };
  }
  capture(): readonly number[] {
    if (process.platform === "linux") {
      const found = collectLinuxDescendants(this.pid);
      for (const [pid, identity] of found) {
        if (!this.descendants.has(pid)) this.descendants.set(pid, identity);
      }
      return [this.pid, ...found.keys()];
    }
    const lines = execFileSync("/bin/ps", ["-axo", "pid=,ppid=,lstart=,comm="], {
      encoding: "utf8",
    })
      .trim()
      .split("\n");
    const selected = new Set([this.pid]);
    for (let pass = 0; pass < 20; pass += 1)
      for (const line of lines) {
        const match = line.trim().match(/^(\d+)\s+(\d+)\s+(.+)$/);
        if (
          match?.[1] !== undefined &&
          match[2] !== undefined &&
          match[3] !== undefined &&
          selected.has(Number(match[2]))
        ) {
          selected.add(Number(match[1]));
          this.descendants.set(Number(match[1]), match[3]);
        }
      }
    return [...selected];
  }
  async stop(): Promise<void> {
    this.capture();
    if (this.child.exitCode === null && this.child.signalCode === null) {
      const observed = readProcessIdentity(this.pid);
      if (observed !== this.identity)
        throw new Error("owned PID identity changed; refusing signal");
      this.child.kill("SIGTERM");
    }
    const result = await Promise.race([this.done, setTimeout(20_000, "timeout", { ref: false })]);
    if (result === "timeout") throw new Error("owned process cleanup timed out");
    const descendantDeadline = Date.now() + 20_000;
    if (process.platform === "linux") {
      const remaining = new Map(this.descendants);
      while (remaining.size > 0) {
        const observed = inspectLinuxDescendants(remaining);
        remaining.clear();
        const changed = observed.find((entry) => !entry.identityMatches);
        if (changed !== undefined) {
          await this.receipt.record("remainingCapturedPid", changed);
          throw new Error(
            "captured descendant PID remains or changed identity; cleanup unverified",
          );
        }
        if (observed.length === 0) break;
        if (Date.now() >= descendantDeadline) {
          for (const entry of observed) {
            await this.receipt.record("remainingCapturedPid", entry);
          }
          throw new Error(
            "captured descendant PID remains or changed identity; cleanup unverified",
          );
        }
        for (const entry of observed) {
          const expected = this.descendants.get(entry.pid);
          if (expected !== undefined) remaining.set(entry.pid, expected);
        }
        await setTimeout(100);
      }
    } else {
      for (const [pid, identity] of this.descendants) {
        let remaining = await command("/bin/ps", ["-p", String(pid), "-o", "lstart=,comm="]);
        while (
          remaining.exit === 0 &&
          remaining.stdout.trim() === identity.trim() &&
          Date.now() < descendantDeadline
        ) {
          await setTimeout(100);
          remaining = await command("/bin/ps", ["-p", String(pid), "-o", "lstart=,comm="]);
        }
        if (remaining.exit === 0) {
          await this.receipt.record("remainingCapturedPid", {
            pid,
            identityMatches: remaining.stdout.trim() === identity.trim(),
          });
          throw new Error(
            "captured descendant PID remains or changed identity; cleanup unverified",
          );
        }
      }
    }
    await this.receipt.record("processStopped", {
      pid: this.pid,
      exit: result,
      descendants: this.descendants.size,
    });
    this.checkOutput();
  }
}
