import { spawn, type ChildProcess } from "node:child_process";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { newOperationId } from "../mcp-control/transport/journey-requests.ts";
import {
  buildCleanClientEnv,
  parseAgyStreamLines,
  parseClaudeStreamLines,
  parseCodexStreamLines,
  type ParsedTurnStream,
} from "./stream-parsers.ts";
import {
  assertIsolatedPlainMcpUrl,
  type ClientKind,
  type McpEndpoints,
  type TurnObservation,
} from "./types.ts";

export interface ClientSessionConfig {
  readonly client: ClientKind;
  readonly executable: string;
  readonly workDirectory: string;
  readonly evidenceDirectory: string;
  readonly endpoints: McpEndpoints;
  readonly turnTimeoutMs: number;
  readonly resumeSessionId?: string | undefined;
}

export interface ClientSession {
  readonly client: ClientKind;
  readonly oneProcessAllTurns: boolean;
  sessionId(): string | undefined;
  sendTurn(stepId: string, prompt: string): Promise<TurnObservation>;
  close(): Promise<void>;
}

function validateEndpoints(endpoints: McpEndpoints): McpEndpoints {
  return {
    session: assertIsolatedPlainMcpUrl(endpoints.session, "/mcp/session"),
    coordination: assertIsolatedPlainMcpUrl(endpoints.coordination, "/mcp/coordination"),
    workspace: assertIsolatedPlainMcpUrl(endpoints.workspace, "/mcp/workspace"),
  };
}

function stopChildByPid(child: ChildProcess | null): Promise<void> {
  if (child === null || child.pid === undefined) return Promise.resolve();
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  const pid = child.pid;
  return new Promise((resolveStop) => {
    const finish = () => resolveStop();
    child.once("exit", finish);
    try {
      child.stdin?.end();
    } catch {
      // Ignore already-closed stdin.
    }
    const termTimer = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        try {
          process.kill(pid, "SIGTERM");
        } catch {
          finish();
        }
      }
    }, 1_000);
    const killTimer = setTimeout(() => {
      if (child.exitCode === null && child.signalCode === null) {
        try {
          process.kill(pid, "SIGKILL");
        } catch {
          // Ignore already-gone process.
        }
      }
      finish();
    }, 6_000);
    child.once("exit", () => {
      clearTimeout(termTimer);
      clearTimeout(killTimer);
    });
  });
}

class PersistentStreamClient implements ClientSession {
  readonly client: ClientKind;
  readonly oneProcessAllTurns = true;
  readonly #config: ClientSessionConfig;
  readonly #parseLines: (
    lines: readonly string[],
    stepId: string,
    turnIndex: number,
  ) => ParsedTurnStream;
  readonly #encodePrompt: (prompt: string) => string;
  #child: ChildProcess | null = null;
  #sessionId: string | undefined;
  #turnIndex = 0;
  #bufferedLines: string[] = [];
  #onLine: ((line: string) => void) | null = null;
  #closed = false;
  #stderrFault: string | undefined;

  constructor(
    config: ClientSessionConfig,
    initialSessionId: string | undefined,
    parseLines: (lines: readonly string[], stepId: string, turnIndex: number) => ParsedTurnStream,
    encodePrompt: (prompt: string) => string,
  ) {
    this.client = config.client;
    this.#config = config;
    this.#sessionId = initialSessionId;
    this.#parseLines = parseLines;
    this.#encodePrompt = encodePrompt;
  }

  sessionId(): string | undefined {
    return this.#sessionId;
  }

  start(args: readonly string[]): void {
    mkdirSync(this.#config.workDirectory, { recursive: true, mode: 0o700 });
    mkdirSync(this.#config.evidenceDirectory, { recursive: true, mode: 0o700 });
    const stderrPath = join(this.#config.evidenceDirectory, "client.stderr.log");
    const child = spawn(this.#config.executable, [...args], {
      cwd: this.#config.workDirectory,
      env: buildCleanClientEnv(process.env),
      stdio: ["pipe", "pipe", "pipe"],
    });
    this.#child = child;
    child.stderr?.on("data", (chunk: Buffer) => {
      appendFileSync(stderrPath, chunk);
      const text = chunk.toString("utf8");
      if (/encountered invalid tool/iu.test(text)) {
        this.#stderrFault = text.trim().slice(0, 200);
      }
    });
    if (child.stdout !== null) {
      const reader = createInterface({ input: child.stdout });
      reader.on("line", (line) => {
        if (this.#onLine !== null) {
          this.#onLine(line);
        } else {
          this.#bufferedLines.push(line);
        }
      });
    }
    child.once("exit", () => {
      this.#closed = true;
    });
  }

  async sendTurn(stepId: string, prompt: string): Promise<TurnObservation> {
    if (this.#child === null || this.#child.stdin === null || this.#closed) {
      throw new Error(`${this.client} process is not running`);
    }
    this.#turnIndex += 1;
    const turnIndex = this.#turnIndex;
    const evidenceFile = join(
      this.#config.evidenceDirectory,
      `${String(turnIndex).padStart(2, "0")}-${stepId}.jsonl`,
    );
    writeFileSync(evidenceFile, "", { mode: 0o600 });

    const lines: string[] = [];
    const swallow = (line: string): boolean => {
      lines.push(line);
      appendFileSync(evidenceFile, `${line}\n`);
      const parsed = this.#parseLines(lines, stepId, turnIndex);
      if (parsed.sessionId !== undefined) this.#sessionId = parsed.sessionId;
      return parsed.completed;
    };

    for (const buffered of this.#bufferedLines.splice(0)) {
      swallow(buffered);
    }

    const done = new Promise<void>((resolveTurn, rejectTurn) => {
      const timer = setTimeout(() => {
        this.#onLine = null;
        rejectTurn(
          new Error(
            `${this.client} turn ${stepId} timed out after ${this.#config.turnTimeoutMs}ms`,
          ),
        );
      }, this.#config.turnTimeoutMs);
      const onExit = () => {
        clearTimeout(timer);
        this.#onLine = null;
        resolveTurn();
      };
      this.#child?.once("exit", onExit);
      this.#onLine = (line) => {
        if (swallow(line)) {
          clearTimeout(timer);
          this.#child?.off("exit", onExit);
          this.#onLine = null;
          resolveTurn();
        }
      };
    });

    this.#child.stdin.write(`${this.#encodePrompt(prompt)}\n`);
    await done;

    const finalParsed = this.#parseLines(lines, stepId, turnIndex);
    if (finalParsed.sessionId !== undefined) this.#sessionId = finalParsed.sessionId;
    const harnessError = finalParsed.harnessError ?? this.#stderrFault;
    return {
      turnIndex,
      stepId,
      evidenceFile,
      sessionId: this.#sessionId,
      toolCalls: finalParsed.toolCalls,
      completed: finalParsed.completed,
      harnessError,
    };
  }

  async close(): Promise<void> {
    const child = this.#child;
    this.#child = null;
    await stopChildByPid(child);
  }
}

export function createClaudeClientSession(config: ClientSessionConfig): ClientSession {
  const endpoints = validateEndpoints(config.endpoints);
  mkdirSync(config.workDirectory, { recursive: true, mode: 0o700 });
  const mcpConfigPath = join(config.workDirectory, "mcp-config.json");
  writeFileSync(
    mcpConfigPath,
    `${JSON.stringify(
      {
        mcpServers: {
          "agent-router-session": { type: "http", url: endpoints.session },
          "agent-router-coordination": { type: "http", url: endpoints.coordination },
          "agent-router-workspace": { type: "http", url: endpoints.workspace },
        },
      },
      null,
      2,
    )}\n`,
    { mode: 0o600 },
  );
  const sessionId = config.resumeSessionId ?? newOperationId();
  const args: string[] = [
    "-p",
    "--verbose",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--strict-mcp-config",
    "--mcp-config",
    mcpConfigPath,
    "--model",
    "claude-haiku-5-5",
    "--tools",
    "",
    "--allowedTools",
    "mcp__agent-router-session__*,mcp__agent-router-coordination__*,mcp__agent-router-workspace__*",
    "--permission-mode",
    "dontAsk",
  ];
  if (config.resumeSessionId !== undefined) {
    args.push("--resume", config.resumeSessionId);
  } else {
    args.push("--session-id", sessionId);
  }
  const session = new PersistentStreamClient(config, sessionId, parseClaudeStreamLines, (prompt) =>
    JSON.stringify({ type: "user", message: { role: "user", content: prompt } }),
  );
  session.start(args);
  return session;
}

export function createAgyClientSession(config: ClientSessionConfig): ClientSession {
  const endpoints = validateEndpoints(config.endpoints);
  const pluginDir = join(config.workDirectory, ".agents/plugins/r");
  mkdirSync(pluginDir, { recursive: true, mode: 0o700 });
  writeFileSync(join(pluginDir, "plugin.json"), `${JSON.stringify({ name: "r" }, null, 2)}\n`, {
    mode: 0o600,
  });
  writeFileSync(
    join(pluginDir, "mcp_config.json"),
    `${JSON.stringify(
      {
        mcpServers: {
          "agent-router-session": { url: endpoints.session },
          "agent-router-coordination": { url: endpoints.coordination },
          "agent-router-workspace": { url: endpoints.workspace },
        },
      },
      null,
      2,
    )}\n`,
    { mode: 0o600 },
  );
  const args: string[] = [
    "--no-server",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--model",
    "gemini-4-hydrogen-low",
    "--disable-slash-commands",
  ];
  if (config.resumeSessionId !== undefined) {
    args.push("--conversation", config.resumeSessionId);
  }
  const session = new PersistentStreamClient(
    config,
    config.resumeSessionId,
    parseAgyStreamLines,
    (prompt) => JSON.stringify({ event: "user", message: { content: prompt } }),
  );
  session.start(args);
  return session;
}

class CodexClientSession implements ClientSession {
  readonly client: ClientKind = "codex";
  readonly oneProcessAllTurns = false;
  readonly #config: ClientSessionConfig;
  readonly #endpoints: McpEndpoints;
  #threadId: string | undefined;
  #turnIndex = 0;

  constructor(config: ClientSessionConfig) {
    this.#config = config;
    this.#endpoints = validateEndpoints(config.endpoints);
    this.#threadId = config.resumeSessionId;
    mkdirSync(config.workDirectory, { recursive: true, mode: 0o700 });
    mkdirSync(config.evidenceDirectory, { recursive: true, mode: 0o700 });
  }

  sessionId(): string | undefined {
    return this.#threadId;
  }

  #configOverrides(): string[] {
    return [
      "-c",
      "model_reasoning_effort=low",
      "-c",
      `mcp_servers.agent-router-session.url=${JSON.stringify(this.#endpoints.session)}`,
      "-c",
      `mcp_servers.agent-router-coordination.url=${JSON.stringify(this.#endpoints.coordination)}`,
      "-c",
      `mcp_servers.agent-router-workspace.url=${JSON.stringify(this.#endpoints.workspace)}`,
      "-c",
      "mcp_servers.agent-router-session.enabled=true",
      "-c",
      "mcp_servers.agent-router-coordination.enabled=true",
      "-c",
      "mcp_servers.agent-router-workspace.enabled=true",
    ];
  }

  async sendTurn(stepId: string, prompt: string): Promise<TurnObservation> {
    this.#turnIndex += 1;
    const turnIndex = this.#turnIndex;
    const prefix = String(turnIndex).padStart(2, "0");
    const evidenceFile = join(this.#config.evidenceDirectory, `${prefix}-${stepId}.jsonl`);
    const stderrPath = join(this.#config.evidenceDirectory, `${prefix}-${stepId}.stderr.log`);
    writeFileSync(evidenceFile, "", { mode: 0o600 });

    const common = [
      "--json",
      "--skip-git-repo-check",
      "--model",
      "gpt-6-luna",
      ...this.#configOverrides(),
    ];
    const args =
      this.#threadId === undefined
        ? ["exec", ...common, "--sandbox", "read-only", "-C", this.#config.workDirectory, "-"]
        : ["exec", "resume", ...common, this.#threadId, "-"];

    const child = spawn(this.#config.executable, args, {
      cwd: this.#config.workDirectory,
      env: buildCleanClientEnv(process.env),
      stdio: ["pipe", "pipe", "pipe"],
    });
    const lines: string[] = [];
    child.stderr?.on("data", (chunk: Buffer) => {
      appendFileSync(stderrPath, chunk);
    });
    if (child.stdout !== null) {
      createInterface({ input: child.stdout }).on("line", (line) => {
        lines.push(line);
        appendFileSync(evidenceFile, `${line}\n`);
      });
    }
    child.stdin?.end(prompt);

    await new Promise<void>((resolveTurn, rejectTurn) => {
      const timer = setTimeout(() => {
        void stopChildByPid(child).finally(() =>
          rejectTurn(
            new Error(`codex turn ${stepId} timed out after ${this.#config.turnTimeoutMs}ms`),
          ),
        );
      }, this.#config.turnTimeoutMs);
      child.once("exit", () => {
        clearTimeout(timer);
        resolveTurn();
      });
    });

    const parsed = parseCodexStreamLines(lines, stepId, turnIndex);
    if (parsed.sessionId !== undefined) this.#threadId = parsed.sessionId;
    return {
      turnIndex,
      stepId,
      evidenceFile,
      sessionId: this.#threadId,
      toolCalls: parsed.toolCalls,
      completed: parsed.completed,
      harnessError: parsed.harnessError,
    };
  }

  close(): Promise<void> {
    return Promise.resolve();
  }
}

export function createClientSession(config: ClientSessionConfig): ClientSession {
  if (config.client === "claude") return createClaudeClientSession(config);
  if (config.client === "antigravity") return createAgyClientSession(config);
  return new CodexClientSession(config);
}
