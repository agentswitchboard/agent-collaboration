import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, openSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
  admitResultSchema,
  assertIsolatedPlainMcpUrl,
  type AdmitResult,
  type HostPublication,
} from "./types.ts";

const hostContextSchema = z.looseObject({
  hostPid: z.number().int().positive(),
  parentSessionId: z.string().min(1),
  parentEndpointId: z.string().min(1),
  workspaceId: z.string().min(1),
  machineId: z.string().min(1),
});

const manifestSchema = z.looseObject({
  version: z.literal(4),
  serviceId: z.string().min(1),
  serviceEpoch: z.string().min(1),
  mcp: z.strictObject({
    session: z.strictObject({ transport: z.literal("streamableHttp"), url: z.string() }),
    coordination: z.strictObject({ transport: z.literal("streamableHttp"), url: z.string() }),
    workspace: z.strictObject({ transport: z.literal("streamableHttp"), url: z.string() }),
  }),
});

export interface AdmitChatInput {
  readonly harness: "claude" | "codex" | "antigravity";
  readonly sessionId: string;
  readonly approve?: boolean | undefined;
}

export interface HostLaunchConfig {
  readonly hostBinary: string;
  readonly runDirectory: string;
  readonly evidenceDirectory: string;
  readonly providerExecutable?: string | undefined;
  readonly providerArguments?: readonly string[] | undefined;
  readonly deadlineMs: number;
}

function defaultDelegateFixturePath(): string {
  return resolve(dirname(fileURLToPath(import.meta.url)), "delegate-fixture-agent.ts");
}

function waitForChildExit(child: ChildProcess, timeoutMs: number): Promise<number | null> {
  if (child.exitCode !== null || child.signalCode !== null) {
    return Promise.resolve(child.exitCode);
  }
  return new Promise((resolveExit) => {
    const timer = setTimeout(() => resolveExit(null), timeoutMs);
    child.once("exit", (code) => {
      clearTimeout(timer);
      resolveExit(code);
    });
  });
}

export async function writeAdmitRequestAndWait(
  admitDirectory: string,
  name: string,
  input: AdmitChatInput,
  timeoutMs: number,
): Promise<AdmitResult> {
  const payload: Record<string, unknown> = {
    harness: input.harness,
    sessionId: input.sessionId,
  };
  if (input.approve !== undefined) {
    payload.approve = input.approve;
  }
  const tempPath = join(admitDirectory, `.${name}.${process.pid}.tmp`);
  const requestPath = join(admitDirectory, `${name}.json`);
  const resultPath = join(admitDirectory, `${name}.result.json`);
  writeFileSync(tempPath, `${JSON.stringify(payload)}\n`, { mode: 0o600 });
  renameSync(tempPath, requestPath);

  const until = runtimeClock.monotonicNow() + timeoutMs;
  while (runtimeClock.monotonicNow() < until) {
    if (existsSync(resultPath)) {
      return admitResultSchema.parse(JSON.parse(readFileSync(resultPath, "utf8")));
    }
    await runtimeClock.delay(50);
  }
  throw new Error(`timed out waiting for admission result: ${name}`);
}

export class DebugHostProcess {
  readonly #config: HostLaunchConfig;
  #child: ChildProcess | null = null;
  #publication: HostPublication | null = null;
  #launchCount = 0;

  constructor(config: HostLaunchConfig) {
    this.#config = config;
  }

  get admitDirectory(): string {
    return join(this.#config.runDirectory, "admit");
  }

  get delegateReceiptPath(): string {
    return join(this.#config.runDirectory, "delegate-receipt.json");
  }

  get publication(): HostPublication {
    if (this.#publication === null) {
      throw new Error("debug host is not running");
    }
    return this.#publication;
  }

  async start(mode: "fresh" | "resume"): Promise<HostPublication> {
    if (this.#child !== null) {
      throw new Error("debug host is already running");
    }
    this.#launchCount += 1;
    mkdirSync(this.#config.evidenceDirectory, { recursive: true, mode: 0o700 });
    const providerExe = this.#config.providerExecutable ?? process.execPath;
    const providerArgs = this.#config.providerArguments ?? [
      defaultDelegateFixturePath(),
      this.delegateReceiptPath,
    ];
    const flag = mode === "fresh" ? "--run-directory" : "--resume-run-directory";
    const args: string[] = [
      flag,
      this.#config.runDirectory,
      "--admit-directory",
      this.admitDirectory,
      "--cursor-acp-executable",
      providerExe,
    ];
    for (const arg of providerArgs) {
      args.push("--cursor-acp-arguments", arg);
    }

    const stdoutFd = openSync(
      join(this.#config.evidenceDirectory, `host-${this.#launchCount}.stdout.log`),
      "w",
      0o600,
    );
    const stderrFd = openSync(
      join(this.#config.evidenceDirectory, `host-${this.#launchCount}.stderr.log`),
      "w",
      0o600,
    );
    const child = spawn(this.#config.hostBinary, args, {
      stdio: ["ignore", stdoutFd, stderrFd],
      env: process.env,
    });
    this.#child = child;
    const publication = await this.#awaitReady(child);
    this.#publication = publication;
    return publication;
  }

  async #awaitReady(child: ChildProcess): Promise<HostPublication> {
    const contextPath = join(this.#config.runDirectory, "debug-host-context.json");
    const servicePath = join(this.#config.runDirectory, "agent-communication/service.json");
    const remainingMs = Math.max(1_000, this.#config.deadlineMs - Date.now());
    const until = runtimeClock.monotonicNow() + Math.min(45_000, remainingMs);
    while (runtimeClock.monotonicNow() < until) {
      if (child.exitCode !== null || child.signalCode !== null) {
        throw new Error(`debug host exited before readiness (code=${String(child.exitCode)})`);
      }
      if (existsSync(contextPath) && existsSync(servicePath)) {
        const context = hostContextSchema.parse(JSON.parse(readFileSync(contextPath, "utf8")));
        if (context.hostPid === child.pid) {
          const manifest = manifestSchema.parse(JSON.parse(readFileSync(servicePath, "utf8")));
          return {
            serviceId: manifest.serviceId,
            serviceEpoch: manifest.serviceEpoch,
            machineId: context.machineId,
            workspaceId: context.workspaceId,
            parentSessionId: context.parentSessionId,
            parentEndpointId: context.parentEndpointId,
            endpoints: {
              session: assertIsolatedPlainMcpUrl(manifest.mcp.session.url, "/mcp/session"),
              coordination: assertIsolatedPlainMcpUrl(
                manifest.mcp.coordination.url,
                "/mcp/coordination",
              ),
              workspace: assertIsolatedPlainMcpUrl(manifest.mcp.workspace.url, "/mcp/workspace"),
            },
          };
        }
      }
      await runtimeClock.delay(100);
    }
    throw new Error("debug host readiness timed out");
  }

  async admitChat(name: string, input: AdmitChatInput, timeoutMs = 15_000): Promise<AdmitResult> {
    return writeAdmitRequestAndWait(this.admitDirectory, name, input, timeoutMs);
  }

  async stop(): Promise<void> {
    const child = this.#child;
    this.#child = null;
    this.#publication = null;
    if (child === null || child.pid === undefined) return;
    if (child.exitCode === null && child.signalCode === null) {
      try {
        process.kill(child.pid, "SIGTERM");
      } catch {
        // Process already gone.
      }
      const exited = await waitForChildExit(child, 15_000);
      if (exited === null && child.exitCode === null && child.signalCode === null) {
        try {
          process.kill(child.pid, "SIGKILL");
        } catch {
          // Process already gone.
        }
        await waitForChildExit(child, 5_000);
      }
    }
  }
}
