import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { z } from "zod";
import type {
  AssistantBody,
  BoundedText,
  Item,
  ToolCall,
  UsageReading,
} from "../../../../crates/switchboard-session-payloads/contracts/session-read-contract.ts";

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

function bounded(text: string, limit = 65_536): BoundedText {
  const bytes = Buffer.byteLength(text, "utf8");
  if (bytes <= limit) return { cut: false, text };
  const truncated = Buffer.from(text, "utf8").subarray(0, limit).toString("utf8");
  return { cut: true, fullBytes: String(bytes), text: truncated };
}

function toolActionFromInput(
  name: string,
  input: Record<string, unknown>,
): { readonly kind: ToolCall["kind"]; readonly action: ToolCall["action"] } {
  const str = (key: string): string | undefined =>
    typeof input[key] === "string" ? input[key] : undefined;
  const command = str("command");
  if (name === "Bash" && command !== undefined) {
    const cwd = str("cwd");
    return {
      kind: "execute",
      action: {
        kind: "shell",
        command: bounded(command, 16_384),
        ...(cwd === undefined ? {} : { folder: bounded(cwd, 4_096) }),
      },
    };
  }
  const filePath = str("file_path");
  if (name === "Read" && filePath !== undefined) {
    return { kind: "read", action: { kind: "fileRead", path: filePath } };
  }
  return { kind: "other", action: { kind: "other", input: { kind: "value", value: input } } };
}

interface ProjectionState {
  readonly turnId: string;
  readonly groupId: string;
  readonly firstSeenAtMs: number;
  readonly items: Item[];
  readonly toolsById: Map<string, { readonly itemIndex: number; readonly call: ToolCall }>;
  order: number;
  assistantSeq: number;
}

function contentBlocks(params: Record<string, unknown>): readonly Record<string, unknown>[] {
  const message = params["message"];
  if (typeof message !== "object" || message === null) return [];
  const content = (message as { readonly content?: unknown }).content;
  if (!Array.isArray(content)) return [];
  return content.filter(
    (entry): entry is Record<string, unknown> => typeof entry === "object" && entry !== null,
  );
}

function appendAssistantNote(state: ProjectionState, params: Record<string, unknown>): void {
  for (const block of contentBlocks(params)) {
    if (block["type"] === "text" && typeof block["text"] === "string") {
      const body: AssistantBody = { kind: "message", text: bounded(block["text"]) };
      state.items.push({
        id: `assistant-msg-${state.turnId}-${state.assistantSeq++}`,
        turn: state.turnId,
        order: String(state.order++),
        firstSeenAtMs: state.firstSeenAtMs,
        body: { kind: "assistant", group: { id: state.groupId, order: "1" }, body },
      });
    } else if (
      block["type"] === "tool_use" &&
      typeof block["id"] === "string" &&
      typeof block["name"] === "string"
    ) {
      const rawInput =
        typeof block["input"] === "object" && block["input"] !== null
          ? (block["input"] as Record<string, unknown>)
          : {};
      const mapped = toolActionFromInput(block["name"], rawInput);
      const call: ToolCall = {
        kind: mapped.kind,
        sourceName: bounded(block["name"], 256),
        title: bounded(block["name"], 512),
        action: mapped.action,
        locations: [],
        state: { kind: "pending" },
      };
      const itemIndex = state.items.length;
      state.items.push({
        id: `tool-${block["id"]}`,
        turn: state.turnId,
        order: String(state.order++),
        firstSeenAtMs: state.firstSeenAtMs,
        body: {
          kind: "assistant",
          group: { id: state.groupId, order: "1" },
          body: { kind: "toolCall", call },
        },
      });
      state.toolsById.set(block["id"], { itemIndex, call });
    }
  }
}

function applyToolResultNote(state: ProjectionState, params: Record<string, unknown>): void {
  for (const block of contentBlocks(params)) {
    if (block["type"] !== "tool_result" || typeof block["tool_use_id"] !== "string") continue;
    const recorded = state.toolsById.get(block["tool_use_id"]);
    const existing = recorded === undefined ? undefined : state.items[recorded.itemIndex];
    if (recorded === undefined || existing === undefined) continue;
    const outputText =
      typeof block["content"] === "string"
        ? block["content"]
        : JSON.stringify(block["content"] ?? "");
    const updatedCall: ToolCall = {
      ...recorded.call,
      state:
        block["is_error"] === true
          ? { kind: "failed", output: bounded(outputText) }
          : { kind: "completed", output: bounded(outputText) },
    };
    state.items[recorded.itemIndex] = {
      ...existing,
      body: {
        kind: "assistant",
        group: { id: state.groupId, order: "1" },
        body: { kind: "toolCall", call: updatedCall },
      },
    };
  }
}

function appendResultUsageNotes(state: ProjectionState, params: Record<string, unknown>): void {
  const cost = params["total_cost_usd"];
  if (typeof cost === "number" && Number.isFinite(cost) && cost >= 0) {
    const reading: UsageReading = {
      scope: "turn",
      metric: { kind: "cost" },
      amount: { kind: "money", currency: "USD", amount: cost.toFixed(6) },
    };
    state.items.push({
      id: `usage-cost-${state.turnId}`,
      turn: state.turnId,
      order: String(state.order++),
      firstSeenAtMs: state.firstSeenAtMs,
      body: { kind: "session", body: { kind: "usage", reading } },
    });
  }
  const usage = params["usage"];
  const inputTokens =
    typeof usage === "object" && usage !== null
      ? (usage as { readonly input_tokens?: unknown }).input_tokens
      : undefined;
  if (typeof inputTokens === "number" && Number.isInteger(inputTokens) && inputTokens >= 0) {
    const reading: UsageReading = {
      scope: "turn",
      metric: { kind: "contextUsed" },
      amount: { kind: "count", value: String(inputTokens) },
    };
    state.items.push({
      id: `usage-tokens-${state.turnId}`,
      turn: state.turnId,
      order: String(state.order++),
      firstSeenAtMs: state.firstSeenAtMs,
      body: { kind: "session", body: { kind: "usage", reading } },
    });
  }
}

/**
 * Project recorded live Claude SDK notifications into Switchboard M3 typed session `Item`s
 * conforming to `crates/switchboard-session-payloads/contracts/Item.schema.json`.
 */
export function projectLiveNotificationsToM3Items(input: {
  readonly turnId: string;
  readonly promptText: string;
  readonly notifications: readonly BridgeNotification[];
  readonly firstSeenAtMs: number;
}): Item[] {
  const state: ProjectionState = {
    turnId: input.turnId,
    groupId: `group-${input.turnId}`,
    firstSeenAtMs: input.firstSeenAtMs,
    items: [],
    toolsById: new Map(),
    order: 0,
    assistantSeq: 0,
  };
  state.items.push({
    id: `user-${input.turnId}`,
    turn: input.turnId,
    order: String(state.order++),
    firstSeenAtMs: input.firstSeenAtMs,
    body: { kind: "user", body: { kind: "message", sender: "", text: bounded(input.promptText) } },
  });
  for (const note of input.notifications) {
    if (note.method === "session/assistant") appendAssistantNote(state, note.params);
    else if (note.method === "session/user") applyToolResultNote(state, note.params);
    else if (note.method === "session/result") appendResultUsageNotes(state, note.params);
  }
  return state.items;
}
