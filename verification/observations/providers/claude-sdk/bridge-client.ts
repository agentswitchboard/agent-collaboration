import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { z } from "zod";

export interface BridgeNotification {
  readonly method: string;
  readonly params: Record<string, unknown>;
}

const responseSchema = z.discriminatedUnion("ok", [
  z.object({
    type: z.literal("response"),
    id: z.string().nullable(),
    ok: z.literal(true),
    result: z.unknown(),
  }),
  z.object({
    type: z.literal("response"),
    id: z.string().nullable(),
    ok: z.literal(false),
    error: z.object({ code: z.string(), message: z.string() }),
  }),
]);

const notificationSchema = z.object({
  type: z.literal("notification"),
  method: z.string(),
  params: z.record(z.string(), z.unknown()),
});

export class BridgeRpcError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(`bridge RPC error (${code}): ${message}`);
    this.name = "BridgeRpcError";
    this.code = code;
  }
}

export function newUuidV7(nowMs = Date.now()): string {
  const bytes = randomBytes(16);
  const ts = BigInt(nowMs);
  bytes[0] = Number((ts >> 40n) & 0xffn);
  bytes[1] = Number((ts >> 32n) & 0xffn);
  bytes[2] = Number((ts >> 24n) & 0xffn);
  bytes[3] = Number((ts >> 16n) & 0xffn);
  bytes[4] = Number((ts >> 8n) & 0xffn);
  bytes[5] = Number(ts & 0xffn);
  bytes[6] = ((bytes[6] ?? 0) & 0x0f) | 0x70;
  bytes[8] = ((bytes[8] ?? 0) & 0x3f) | 0x80;
  const hex = bytes.toString("hex");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export interface BridgeSpawnOptions {
  readonly nodeExecutable?: string;
  readonly bridgePath: string;
  readonly sdkEntryPath: string;
  readonly claudeExecutable?: string;
  readonly environment?: NodeJS.ProcessEnv;
}

/** Typed NDJSON stdio client for the Switchboard Claude Native SDK bridge. */
export class ClaudeSdkBridgeClient {
  readonly child: ChildProcessWithoutNullStreams;
  readonly notifications: BridgeNotification[] = [];
  readonly stderrLines: string[] = [];
  private readonly pending = new Map<
    string,
    { readonly resolve: (value: unknown) => void; readonly reject: (error: Error) => void }
  >();
  private readonly waiters: Array<{
    readonly predicate: (note: BridgeNotification) => boolean;
    readonly resolve: (note: BridgeNotification) => void;
    readonly reject: (error: Error) => void;
  }> = [];
  private closed = false;

  private constructor(child: ChildProcessWithoutNullStreams) {
    this.child = child;
    const out = createInterface({ input: child.stdout, crlfDelay: Infinity });
    out.on("line", (line) => this.handleLine(line));
    const err = createInterface({ input: child.stderr, crlfDelay: Infinity });
    err.on("line", (line) => {
      if (line.length > 0) this.stderrLines.push(line);
    });
    child.once("exit", (code, signal) => {
      this.closed = true;
      const error = new Error(
        `bridge exited (code=${String(code)}, signal=${String(signal)})${this.stderrTail()}`,
      );
      for (const [, waiter] of this.pending) waiter.reject(error);
      this.pending.clear();
      while (this.waiters.length > 0) this.waiters.shift()?.reject(error);
    });
  }

  private static readonly EMBEDDED_BRIDGE_LOADER = `import {readSync} from 'node:fs';
const code=Buffer.alloc(Number(process.argv[2]));
for(let offset=0;offset<code.length;){
 const n=readSync(0,code,offset,code.length-offset,null);
 if(!n)throw Error('short module');
 offset+=n;
}
await import('data:text/javascript;base64,'+code.toString('base64'));`;

  static start(options: BridgeSpawnOptions): ClaudeSdkBridgeClient {
    const env: NodeJS.ProcessEnv = { ...process.env, ...options.environment };
    if (options.claudeExecutable !== undefined) {
      env["CLAUDE_CODE_EXECUTABLE"] = options.claudeExecutable;
    }
    const bridgeSource = readFileSync(options.bridgePath);
    const child = spawn(
      options.nodeExecutable ?? process.execPath,
      [
        "--input-type=module",
        "-e",
        ClaudeSdkBridgeClient.EMBEDDED_BRIDGE_LOADER,
        pathToFileURL(options.sdkEntryPath).href,
        String(bridgeSource.length),
      ],
      { stdio: ["pipe", "pipe", "pipe"], env },
    );
    child.stdin.write(bridgeSource);
    return new ClaudeSdkBridgeClient(child);
  }

  private stderrTail(): string {
    if (this.stderrLines.length === 0) return "";
    return ` | stderr: ${this.stderrLines.slice(-6).join(" / ")}`;
  }

  private handleLine(line: string): void {
    const trimmed = line.trim();
    if (trimmed.length === 0) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      this.stderrLines.push(`non-json stdout: ${trimmed.slice(0, 200)}`);
      return;
    }
    const response = responseSchema.safeParse(parsed);
    if (response.success) {
      const id = response.data.id;
      if (id === null) return;
      const entry = this.pending.get(id);
      if (entry === undefined) return;
      this.pending.delete(id);
      if (response.data.ok) entry.resolve(response.data.result);
      else entry.reject(new BridgeRpcError(response.data.error.code, response.data.error.message));
      return;
    }
    const notification = notificationSchema.safeParse(parsed);
    if (notification.success) {
      const note: BridgeNotification = {
        method: notification.data.method,
        params: notification.data.params,
      };
      this.notifications.push(note);
      for (let index = this.waiters.length - 1; index >= 0; index -= 1) {
        const waiter = this.waiters[index];
        if (waiter !== undefined && waiter.predicate(note)) {
          this.waiters.splice(index, 1);
          waiter.resolve(note);
        }
      }
    }
  }

  async request<T = Record<string, unknown>>(
    method: string,
    params: Record<string, unknown>,
    timeoutMs = 90_000,
  ): Promise<T> {
    if (this.closed) throw new Error(`bridge already closed before ${method}`);
    const id = newUuidV7();
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(
          new Error(`bridge RPC ${method} timed out after ${timeoutMs}ms${this.stderrTail()}`),
        );
      }, timeoutMs);
      this.pending.set(id, {
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value as T);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      this.child.stdin.write(`${JSON.stringify({ type: "request", id, method, params })}\n`);
    });
  }

  waitForNotification(
    predicate: (note: BridgeNotification) => boolean,
    fromIndex: number,
    timeoutMs = 90_000,
    label = "notification",
  ): Promise<BridgeNotification> {
    for (let index = fromIndex; index < this.notifications.length; index += 1) {
      const existing = this.notifications[index];
      if (existing !== undefined && predicate(existing)) return Promise.resolve(existing);
    }
    if (this.closed) {
      return Promise.reject(new Error(`bridge closed while waiting for ${label}`));
    }
    return new Promise<BridgeNotification>((resolve, reject) => {
      const timer = setTimeout(() => {
        const position = this.waiters.indexOf(entry);
        if (position >= 0) this.waiters.splice(position, 1);
        reject(
          new Error(`timed out waiting for ${label} after ${timeoutMs}ms${this.stderrTail()}`),
        );
      }, timeoutMs);
      const entry = {
        predicate,
        resolve: (note: BridgeNotification) => {
          clearTimeout(timer);
          resolve(note);
        },
        reject: (error: Error) => {
          clearTimeout(timer);
          reject(error);
        },
      };
      this.waiters.push(entry);
    });
  }

  async stop(): Promise<void> {
    if (this.closed) return;
    this.child.stdin.end();
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        if (!this.closed) this.child.kill("SIGKILL");
        resolve();
      }, 3_000);
      this.child.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
      this.child.kill("SIGTERM");
    });
  }
}
