// Switchboard Claude Native SDK real enrolled Host live verification runner (DEL-11 B2).
// Exercises all 7 mandatory real-Host live Claude Haiku journeys through
// target/debug/authenticated-provider-debug-host + target/debug/agent-collaboration.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";
import { qualifyClaudeSdkPackage } from "../../runtime/runtime-qualification.ts";
import { newUuidV7 } from "./bridge-client.ts";
import type { LiveCheckRow } from "./bridge-journeys.ts";

const USAGE = `usage: node verification/observations/providers/claude-sdk/claude-sdk-host-live.ts [options]

Drives real Claude Haiku turns through an isolated enrolled authenticated-provider-debug-host
(never touching production ~/.codex-router or ports 19741/19742):

  --repo <PATH>      Switchboard harness router checkout root
  --bin-dir <DIR>    Directory containing signed authenticated-provider-debug-host & agent-collaboration
  --sdk-path <PATH>  Pinned @anthropic-ai/claude-agent-sdk (>= 0.3.341)
  --evidence <DIR>   Directory for host-live-report.json and host-live-report.md
  --help, -h         Print usage and exit
`;

const hostContextSchema = z.looseObject({
  kind: z.literal("debugHostPrepared"),
  runDirectory: z.string(),
  serviceDirectory: z.string(),
  workspace: z.string(),
  hostPid: z.number().int(),
  parentSessionId: z.string(),
  parentEndpointId: z.string(),
  sessionBearerTokenPath: z.string(),
  machineId: z.string(),
});
type HostContext = z.infer<typeof hostContextSchema>;

interface CliResult {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly args: readonly string[];
}

interface HostHarness {
  readonly cliBinary: string;
  readonly hostBinary: string;
  readonly sdkPath: string;
  readonly runDir: string;
  readonly pathEnv: string;
  child: ChildProcess;
  context: HostContext;
  bearerToken: string;
  serviceId: string;
  callerRef: string;
}

function cleanCliEnv(
  harness: Pick<HostHarness, "context" | "bearerToken" | "pathEnv">,
): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env, PATH: harness.pathEnv };
  for (const key of [
    "CODEX_THREAD_ID",
    "CLAUDE_CODE_SESSION_ID",
    "CURSOR_CONVERSATION_ID",
    "ANTIGRAVITY_CONVERSATION_ID",
  ]) {
    delete env[key];
  }
  env["SWITCHBOARD_SESSION_ID"] = harness.context.parentSessionId;
  env["SWITCHBOARD_MCP_BEARER_TOKEN"] = harness.bearerToken;
  return env;
}

function runCli(harness: HostHarness, args: readonly string[], timeoutMs = 180_000): CliResult {
  const fullArgs = [...args, "--service-directory", harness.context.serviceDirectory];
  const res = spawnSync(harness.cliBinary, fullArgs, {
    encoding: "utf8",
    env: cleanCliEnv(harness),
    timeout: timeoutMs,
  });
  return { status: res.status, stdout: res.stdout, stderr: res.stderr, args: fullArgs };
}

function spawnCliAsync(
  harness: HostHarness,
  args: readonly string[],
): { readonly child: ChildProcess; readonly done: Promise<CliResult> } {
  const fullArgs = [...args, "--service-directory", harness.context.serviceDirectory];
  const child = spawn(harness.cliBinary, fullArgs, {
    env: cleanCliEnv(harness),
    stdio: ["ignore", "pipe", "pipe"],
  });
  const out: string[] = [];
  const err: string[] = [];
  child.stdout.on("data", (chunk: Buffer) => out.push(chunk.toString("utf8")));
  child.stderr.on("data", (chunk: Buffer) => err.push(chunk.toString("utf8")));
  const done = new Promise<CliResult>((resolveResult) => {
    child.once("error", (error) => {
      resolveResult({
        status: null,
        stdout: out.join(""),
        stderr: `${err.join("")}\n${error.message}`,
        args: fullArgs,
      });
    });
    child.once("exit", (code) => {
      resolveResult({ status: code, stdout: out.join(""), stderr: err.join(""), args: fullArgs });
    });
  });
  return { child, done };
}

function parseJsonLines(text: string): Record<string, unknown>[] {
  const parsed: Record<string, unknown>[] = [];
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("{")) continue;
    try {
      const value: unknown = JSON.parse(trimmed);
      if (typeof value === "object" && value !== null && !Array.isArray(value)) {
        parsed.push(value as Record<string, unknown>);
      }
    } catch {
      // ignore non-json lines
    }
  }
  return parsed;
}

function extractLastJson(text: string): Record<string, unknown> | undefined {
  const trimmed = text.trim();
  if (trimmed.startsWith("{")) {
    try {
      const single: unknown = JSON.parse(trimmed);
      if (typeof single === "object" && single !== null && !Array.isArray(single)) {
        return single as Record<string, unknown>;
      }
    } catch {
      // fall back to line parsing
    }
  }
  return parseJsonLines(text).at(-1);
}

function reapOwnedPaths(ownedPaths: readonly string[]): void {
  const probe = spawnSync("/bin/ps", ["-axo", "pid=,command="], { encoding: "utf8" });
  if (probe.status !== 0) return;
  for (const line of probe.stdout.split("\n")) {
    const trimmed = line.trim();
    const space = trimmed.indexOf(" ");
    if (space < 0) continue;
    const pid = Number(trimmed.slice(0, space));
    const command = trimmed.slice(space + 1);
    if (!Number.isInteger(pid) || pid <= 1 || pid === process.pid) continue;
    if (ownedPaths.some((owned) => command.includes(owned))) {
      try {
        process.kill(pid, "SIGTERM");
      } catch {
        // already gone
      }
    }
  }
}

async function stopHost(child: ChildProcess, runDir: string): Promise<number | null> {
  if (child.exitCode === null) {
    if (child.pid !== undefined) {
      try {
        process.kill(-child.pid, "SIGTERM");
      } catch {
        child.kill("SIGTERM");
      }
    } else {
      child.kill("SIGTERM");
    }
    await new Promise<void>((resolveExit) => {
      const timer = setTimeout(() => {
        if (child.exitCode === null) {
          if (child.pid !== undefined) {
            try {
              process.kill(-child.pid, "SIGKILL");
            } catch {
              child.kill("SIGKILL");
            }
          } else {
            child.kill("SIGKILL");
          }
        }
        resolveExit();
      }, 10_000);
      child.once("exit", () => {
        clearTimeout(timer);
        resolveExit();
      });
    });
  }
  reapOwnedPaths([runDir]);
  return child.exitCode;
}

async function startHost(input: {
  readonly hostBinary: string;
  readonly cliBinary: string;
  readonly runDir: string;
  readonly sdkPath: string;
  readonly pathEnv: string;
  readonly resume: boolean;
  readonly priorPid?: number;
}): Promise<HostHarness> {
  const flag = input.resume ? "--resume-run-directory" : "--run-directory";
  const child = spawn(input.hostBinary, [flag, input.runDir, "--claude-sdk-path", input.sdkPath], {
    env: { ...process.env, PATH: input.pathEnv },
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const stderrChunks: string[] = [];
  child.stderr.on("data", (chunk: Buffer) => stderrChunks.push(chunk.toString("utf8")));
  const contextPath = join(input.runDir, "debug-host-context.json");
  const deadline = Date.now() + 45_000;
  let context: HostContext | undefined;
  while (Date.now() < deadline && child.exitCode === null) {
    if (existsSync(contextPath)) {
      try {
        const parsed = hostContextSchema.parse(JSON.parse(readFileSync(contextPath, "utf8")));
        if (
          parsed.hostPid === child.pid &&
          parsed.hostPid !== input.priorPid &&
          existsSync(join(parsed.serviceDirectory, "service.json"))
        ) {
          context = parsed;
          break;
        }
      } catch {
        // file still being written
      }
    }
    await new Promise<void>((resolveDelay) => setTimeout(resolveDelay, 200));
  }
  if (context === undefined) {
    await stopHost(child, input.runDir);
    throw new Error(
      `authenticated-provider-debug-host did not publish context (exit=${String(child.exitCode)}): ${stderrChunks.join("").slice(-400)}`,
    );
  }
  const bearerToken = readFileSync(context.sessionBearerTokenPath, "utf8").trim();
  const tempHarness: HostHarness = {
    cliBinary: input.cliBinary,
    hostBinary: input.hostBinary,
    sdkPath: input.sdkPath,
    runDir: input.runDir,
    pathEnv: input.pathEnv,
    child,
    context,
    bearerToken,
    serviceId: "",
    callerRef: "",
  };
  const listed = runCli(tempHarness, ["endpoints", "list", "--json"], 20_000);
  if (listed.status !== 0) {
    await stopHost(child, input.runDir);
    throw new Error(`endpoints list failed: ${listed.stdout} ${listed.stderr}`);
  }
  const records = z
    .looseObject({
      result: z.looseObject({
        page: z.looseObject({
          records: z.array(
            z.looseObject({
              endpoint: z.looseObject({ endpointId: z.string(), serviceId: z.string() }),
            }),
          ),
        }),
      }),
    })
    .parse(JSON.parse(listed.stdout)).result.page.records;
  const claude = records.find((r) => r.endpoint.endpointId === "claude-local");
  if (claude === undefined) {
    await stopHost(child, input.runDir);
    throw new Error(`claude-local endpoint missing from ${listed.stdout}`);
  }
  const serviceId = claude.endpoint.serviceId;
  tempHarness.serviceId = serviceId;
  tempHarness.callerRef = JSON.stringify({
    endpoint: { serviceId, endpointId: "claude-local" },
    sessionId: context.parentSessionId,
  });
  return tempHarness;
}

interface PersistedItemRow {
  readonly session_key?: string;
  readonly central_session_id?: string | null;
  readonly item_id?: string;
  readonly item_state?: string;
  readonly event_kind?: string;
  readonly body?: string;
}

function queryPersistedSessionItems(
  serviceDirectory: string,
  sessionId: string,
): readonly PersistedItemRow[] {
  const dbPath = join(serviceDirectory, "session-log.sqlite");
  if (!existsSync(dbPath)) return [];
  const sql =
    "SELECT h.session_key, h.central_session_id, i.item_id, i.item_state, e.event_kind, e.body " +
    "FROM session_headers h " +
    "JOIN session_items i ON i.history_id = h.current_history_id " +
    "JOIN session_events e ON e.event_id = i.latest_event_id " +
    "ORDER BY i.place ASC;";
  const result = spawnSync("/usr/bin/sqlite3", ["-readonly", "-json", dbPath, sql], {
    encoding: "utf8",
  });
  if (result.status !== 0 || result.stdout.trim().length === 0) return [];
  const rows = JSON.parse(result.stdout) as readonly PersistedItemRow[];
  return rows.filter(
    (row) =>
      row.central_session_id === sessionId ||
      (typeof row.session_key === "string" && row.session_key.includes(sessionId)),
  );
}

async function waitForPersistedItems(
  serviceDirectory: string,
  sessionId: string,
  needle: string,
): Promise<readonly PersistedItemRow[]> {
  const deadline = Date.now() + 8_000;
  let latest: readonly PersistedItemRow[] = [];
  while (Date.now() < deadline) {
    latest = queryPersistedSessionItems(serviceDirectory, sessionId);
    if (
      latest.some(
        (row) =>
          row.item_state === "finished" &&
          typeof row.body === "string" &&
          row.body.includes(needle),
      )
    ) {
      return latest;
    }
    await new Promise<void>((resolveDelay) => setTimeout(resolveDelay, 200));
  }
  return latest;
}

function extractItemKinds(rows: readonly PersistedItemRow[]): readonly string[] {
  const kinds = new Set<string>();
  for (const row of rows) {
    if (typeof row.body !== "string") continue;
    try {
      const parsed = JSON.parse(row.body) as {
        readonly item?: {
          readonly body?: {
            readonly kind?: string;
            readonly body?: { readonly kind?: string };
          };
        };
      };
      const outer = parsed.item?.body?.kind;
      const inner = parsed.item?.body?.body?.kind;
      if (typeof inner === "string") kinds.add(`${outer ?? "assistant"}:${inner}`);
      else if (typeof outer === "string") kinds.add(outer);
    } catch {
      // ignore unparseable row
    }
  }
  return [...kinds];
}

async function journey1CreatePromptRead(harness: HostHarness): Promise<{
  readonly row: LiveCheckRow;
  readonly sessionRef: string;
  readonly sessionId: string;
}> {
  const endpoints = runCli(harness, ["endpoints", "list", "--json"]);
  const hasSdkEndpoint = endpoints.stdout.includes("claude-local");
  const created = runCli(harness, [
    "conversation",
    "create",
    "--endpoint",
    "claude-local",
    "--mode",
    "auto",
    "--model",
    "haiku",
    "--access",
    "workspace-write",
    "--cwd",
    harness.context.workspace,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const createdObj = extractLastJson(created.stdout);
  const target = createdObj?.["target"] as
    | {
        readonly endpoint?: { readonly serviceId?: string; readonly endpointId?: string };
        readonly sessionId?: string;
      }
    | undefined;
  const sessionId = target?.sessionId ?? "";
  const sessionRef = target ? JSON.stringify(target) : "";
  const effectiveSettings = createdObj?.["effectiveSettings"] as
    | { readonly mode?: string }
    | undefined;
  if (created.status !== 0 || sessionId.length === 0) {
    return {
      row: {
        id: "j1-create-prompt-session-read",
        status: "failed",
        detail: `create exit=${String(created.status)} out=${created.stdout.slice(0, 240)} err=${created.stderr.slice(0, 200)}`,
      },
      sessionRef,
      sessionId,
    };
  }
  const prompted = runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Remember this exact nonce: M5B-HOST-NONCE-7741. Reply with ONLY M5B-HOST-NONCE-7741.",
    "--json",
  ]);
  const inspected = runCli(harness, [
    "session",
    "inspect",
    "--endpoint",
    "claude-local",
    "--session",
    sessionId,
    "--json",
  ]);
  const persisted = await waitForPersistedItems(
    harness.context.serviceDirectory,
    sessionId,
    "M5B-HOST-NONCE-7741",
  );
  const kinds = extractItemKinds(persisted);
  const hasPersistedNonce = persisted.some(
    (row) => typeof row.body === "string" && row.body.includes("M5B-HOST-NONCE-7741"),
  );
  const ok =
    hasSdkEndpoint &&
    created.status === 0 &&
    effectiveSettings?.mode === "auto" &&
    prompted.status === 0 &&
    prompted.stdout.includes("M5B-HOST-NONCE-7741") &&
    inspected.status === 0 &&
    persisted.length >= 2 &&
    hasPersistedNonce;
  return {
    row: {
      id: "j1-create-prompt-session-read",
      status: ok ? "passed" : "failed",
      detail: `sessionId=${sessionId} defaultMode=${String(effectiveSettings?.mode)} promptExit=${String(prompted.status)} inspectExit=${String(inspected.status)} persistedItems=${String(persisted.length)} kinds=${JSON.stringify(kinds)} hasPersistedNonce=${String(hasPersistedNonce)}`,
    },
    sessionRef,
    sessionId,
  };
}

interface ApprovalListItem {
  readonly requestId?: string;
  readonly state?: string | { readonly kind?: string };
}

function findWaitingRequestId(rawStdout: string): string | undefined {
  const parsed = JSON.parse(rawStdout) as {
    readonly items?: readonly ApprovalListItem[];
    readonly value?: { readonly items?: readonly ApprovalListItem[] };
    readonly result?: { readonly items?: readonly ApprovalListItem[] };
  };
  const items = parsed.value?.items ?? parsed.items ?? parsed.result?.items ?? [];
  const waiting = items.find((item) => {
    const stateKind = typeof item.state === "string" ? item.state : item.state?.kind;
    return stateKind === "waiting" && typeof item.requestId === "string";
  });
  return waiting?.requestId;
}

async function journey2LargeApproval(harness: HostHarness): Promise<LiveCheckRow> {
  const created = runCli(harness, [
    "conversation",
    "create",
    "--endpoint",
    "claude-local",
    "--mode",
    "default",
    "--model",
    "haiku",
    "--access",
    "workspace-write",
    "--cwd",
    harness.context.workspace,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const target = extractLastJson(created.stdout)?.["target"];
  if (created.status !== 0 || target === undefined) {
    return {
      id: "j2-b3-large-3kb-approval",
      status: "failed",
      detail: `create exit=${String(created.status)} ${created.stdout.slice(0, 200)} ${created.stderr.slice(0, 200)}`,
    };
  }
  const sessionRef = JSON.stringify(target);
  const targetFile = join(harness.context.workspace, "large-b3-test.txt");
  const lines = Array.from(
    { length: 165 },
    (_, i) => `B3-TOKEN-${String(i + 1).padStart(3, "0")}-ABCDEFGHIJ`,
  );
  const payload = `${lines.join("\n")}\n`;
  const promptText = `Use the Write tool to create "${targetFile}" with the EXACT content below (do not truncate or summarize it). Reply DONE when finished.\n\n${payload}`;
  const promptRun = spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    promptText,
    "--json",
  ]);
  const deadline = Date.now() + 90_000;
  let requestId: string | undefined;
  let readLen = 0;
  while (Date.now() < deadline && requestId === undefined) {
    const listed = runCli(harness, ["approval", "list", "--json"], 15_000);
    if (listed.status === 0) {
      requestId = findWaitingRequestId(listed.stdout);
      if (requestId !== undefined) break;
    }
    if (promptRun.child.exitCode !== null) break;
    await new Promise<void>((r) => setTimeout(r, 500));
  }
  if (requestId === undefined) {
    const res = await promptRun.done;
    return {
      id: "j2-b3-large-3kb-approval",
      status: "failed",
      detail: `no waiting approval arrived; promptExit=${String(res.status)} out=${res.stdout.slice(0, 240)}`,
    };
  }
  const readRes = runCli(harness, ["approval", "read", requestId, "--json"], 15_000);
  readLen = readRes.stdout.length;
  const decideRes = runCli(
    harness,
    ["approval", "decide", requestId, "--option", "1", "--operation-id", newUuidV7(), "--json"],
    20_000,
  );
  const promptDone = await promptRun.done;
  const fileBytes = existsSync(targetFile) ? statSync(targetFile).size : 0;
  const ok =
    readRes.status === 0 &&
    readLen > 3_000 &&
    decideRes.status === 0 &&
    promptDone.status === 0 &&
    fileBytes >= 3_000;
  return {
    id: "j2-b3-large-3kb-approval",
    status: ok ? "passed" : "failed",
    detail: `requestId=${requestId} approvalReadBytes=${readLen} decideExit=${String(decideRes.status)} promptExit=${String(promptDone.status)} fileBytes=${fileBytes}`,
  };
}

async function journey3CancelThenPrompt(
  harness: HostHarness,
  sessionRef: string,
): Promise<LiveCheckRow> {
  const targetOpId = newUuidV7();
  const longRun = spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--operation-id",
    targetOpId,
    "--text",
    "Write a detailed 500-word essay describing every hour of a lighthouse keeper's stormy winter night in vivid prose.",
    "--json",
  ]);
  await new Promise<void>((r) => setTimeout(r, 1_500));
  const cancelRes = runCli(
    harness,
    [
      "conversation",
      "cancel",
      "--target",
      sessionRef,
      "--target-operation-id",
      targetOpId,
      "--operation-id",
      newUuidV7(),
      "--from",
      harness.callerRef,
      "--json",
    ],
    30_000,
  );
  const cancelledTurn = await longRun.done;
  const followUp = runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Reply with ONLY AFTER-HOST-CANCEL-OK.",
    "--json",
  ]);
  const wedged =
    cancelledTurn.stdout.includes("outcomeUnknown") ||
    cancelledTurn.stderr.includes("outcomeUnknown");
  const ok =
    cancelRes.status === 0 &&
    !wedged &&
    followUp.status === 0 &&
    followUp.stdout.includes("AFTER-HOST-CANCEL-OK");
  return {
    id: "j3-b4-cancel-then-prompt-no-reconcile",
    status: ok ? "passed" : "failed",
    detail: `targetOp=${targetOpId} cancelExit=${String(cancelRes.status)} cancelledExit=${String(cancelledTurn.status)} wedged=${String(wedged)} followUpExit=${String(followUp.status)}`,
  };
}

async function journey4BusyQueue(harness: HostHarness, sessionRef: string): Promise<LiveCheckRow> {
  const op1 = newUuidV7();
  const op2 = newUuidV7();
  const first = spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--operation-id",
    op1,
    "--text",
    "Write a 160-word paragraph about alpine rivers flowing to the sea, then end with TURN1-DONE.",
    "--json",
  ]);
  await new Promise<void>((r) => setTimeout(r, 800));
  const second = spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--operation-id",
    op2,
    "--delivery",
    "queue",
    "--text",
    "Reply with ONLY QUEUED-B5-OK.",
    "--json",
  ]);
  const [res1, res2] = await Promise.all([first.done, second.done]);
  const ok = res1.status === 0 && res2.status === 0 && res2.stdout.includes("QUEUED-B5-OK");
  return {
    id: "j4-b5-busy-delivery-queue",
    status: ok ? "passed" : "failed",
    detail: `op1=${op1} exit1=${String(res1.status)} op2=${op2} exit2=${String(res2.status)} hasToken=${String(res2.stdout.includes("QUEUED-B5-OK"))}`,
  };
}

async function journey5RestartAndReload(
  harness: HostHarness,
  sessionId: string,
): Promise<{
  readonly harness: HostHarness;
  readonly row: LiveCheckRow;
  readonly sessionRef: string;
}> {
  const priorPid = harness.context.hostPid;
  const stopCode = await stopHost(harness.child, harness.runDir);
  const serviceJsonGone = !existsSync(join(harness.context.serviceDirectory, "service.json"));
  const restarted = await startHost({
    hostBinary: harness.hostBinary,
    cliBinary: harness.cliBinary,
    runDir: harness.runDir,
    sdkPath: harness.sdkPath,
    pathEnv: harness.pathEnv,
    resume: true,
    priorPid,
  });
  const targetRef = JSON.stringify({
    endpoint: { serviceId: restarted.serviceId, endpointId: "claude-local" },
    sessionId,
  });
  const loaded = runCli(restarted, [
    "conversation",
    "load",
    "--target",
    targetRef,
    "--cwd",
    restarted.context.workspace,
    "--access",
    "workspace-write",
    "--from",
    restarted.callerRef,
    "--json",
  ]);
  const recalled = runCli(restarted, [
    "conversation",
    "prompt",
    "--to",
    targetRef,
    "--from",
    restarted.callerRef,
    "--text",
    "What exact nonce did I ask you to remember in our very first turn? Reply with ONLY that nonce.",
    "--json",
  ]);
  const ok =
    stopCode === 0 &&
    serviceJsonGone &&
    restarted.context.hostPid !== priorPid &&
    loaded.status === 0 &&
    recalled.status === 0 &&
    recalled.stdout.includes("M5B-HOST-NONCE-7741");
  return {
    harness: restarted,
    sessionRef: targetRef,
    row: {
      id: "j5-b1-restart-and-reload",
      status: ok ? "passed" : "failed",
      detail: `stopCode=${String(stopCode)} serviceJsonGone=${String(serviceJsonGone)} pid=${priorPid}->${restarted.context.hostPid} loadExit=${String(loaded.status)} recallExit=${String(recalled.status)} recalledNonce=${String(recalled.stdout.includes("M5B-HOST-NONCE-7741"))}`,
    },
  };
}

function journey6RouterMcpTool(harness: HostHarness, sessionRef: string): LiveCheckRow {
  const before = runCli(harness, ["approval", "list", "--json"], 15_000);
  const prompted = runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Call the MCP tool endpoints_list (from the router-session MCP server) with empty arguments {} and reply with the endpointId values it returned. Do NOT use Bash.",
    "--json",
  ]);
  const after = runCli(harness, ["approval", "list", "--json"], 15_000);
  const hadWaiting = after.status === 0 && findWaitingRequestId(after.stdout) !== undefined;
  const ok =
    prompted.status === 0 &&
    prompted.stdout.includes("claude-local") &&
    before.status === 0 &&
    after.status === 0 &&
    !hadWaiting;
  return {
    id: "j6-router-mcp-tool-auto-allow",
    status: ok ? "passed" : "failed",
    detail: `promptExit=${String(prompted.status)} hasClaudeLocal=${String(prompted.stdout.includes("claude-local"))} waitingApproval=${String(hadWaiting)}`,
  };
}

function journey7ErrorFidelity(harness: HostHarness): LiveCheckRow {
  const unregisteredRef = JSON.stringify({
    endpoint: { serviceId: harness.serviceId, endpointId: "claude-local" },
    sessionId: newUuidV7(),
  });
  const unregRes = runCli(harness, [
    "conversation",
    "load",
    "--target",
    unregisteredRef,
    "--cwd",
    harness.context.workspace,
    "--access",
    "workspace-write",
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const unregOut = `${unregRes.stdout}\n${unregRes.stderr}`;
  const unregClear = unregRes.status !== 0 && unregOut.includes('"kind":"notFound"');

  const created = runCli(harness, [
    "conversation",
    "create",
    "--endpoint",
    "claude-local",
    "--mode",
    "auto",
    "--model",
    "haiku",
    "--access",
    "workspace-write",
    "--cwd",
    harness.context.workspace,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const createdTarget = extractLastJson(created.stdout)?.["target"];
  if (created.status !== 0 || createdTarget === undefined) {
    return {
      id: "j7-b7-error-fidelity-unknown-session",
      status: "failed",
      detail: `ephemeral create failed exit=${String(created.status)}`,
    };
  }
  const targetRef = JSON.stringify(createdTarget);
  runCli(harness, [
    "conversation",
    "close",
    "--target",
    targetRef,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  runCli(harness, [
    "conversation",
    "reopen",
    "--target",
    targetRef,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const loadMissing = runCli(harness, [
    "conversation",
    "load",
    "--target",
    targetRef,
    "--cwd",
    harness.context.workspace,
    "--access",
    "workspace-write",
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const combined = `${loadMissing.stdout}\n${loadMissing.stderr}`;
  const hasClearMessage =
    /no longer knows|no conversation found|session_not_found|sessionnotfound/iu.test(combined);
  const isGenericUnknown = combined.includes("outcomeUnknown") || combined.includes("sdk_failure");
  return {
    id: "j7-b7-error-fidelity-unknown-session",
    status:
      unregClear && loadMissing.status !== 0 && hasClearMessage && !isGenericUnknown
        ? "passed"
        : "failed",
    detail: `unregClear=${String(unregClear)} providerExit=${String(loadMissing.status)} clear=${String(hasClearMessage)} generic=${String(isGenericUnknown)} output=${combined.trim().slice(0, 260)}`,
  };
}

async function main(argv: readonly string[]): Promise<number> {
  if (argv.includes("--help") || argv.includes("-h")) {
    process.stdout.write(USAGE);
    return 0;
  }
  const { values } = parseArgs({
    args: [...argv],
    options: {
      repo: { type: "string" },
      "bin-dir": { type: "string" },
      "sdk-path": { type: "string" },
      evidence: { type: "string" },
    },
  });
  const repoRoot = resolve(values.repo ?? join(import.meta.dirname, "../../../.."));
  const sourceBinDir = resolve(values["bin-dir"] ?? join(repoRoot, "target/debug"));
  const sdk = qualifyClaudeSdkPackage(
    resolve(
      values["sdk-path"] ??
        join(repoRoot, "verification/node_modules/@anthropic-ai/claude-agent-sdk"),
    ),
  );
  const evidenceDir = resolve(values.evidence ?? join("/tmp", `sb-m5b-evidence-${Date.now()}`));
  const pathEnv = `${process.env["HOME"] ?? ""}/.local/bin:${process.env["PATH"] ?? ""}`;
  const tag = newUuidV7().slice(0, 8);
  const runDir = join("/tmp", `sb-m5b-host-${tag}`);
  const binSnapshotDir = join("/tmp", `sb-m5b-bins-${tag}`);
  mkdirSync(binSnapshotDir, { recursive: true, mode: 0o700 });
  const hostBinary = join(binSnapshotDir, "authenticated-provider-debug-host");
  const cliBinary = join(binSnapshotDir, "agent-collaboration");
  copyFileSync(join(sourceBinDir, "authenticated-provider-debug-host"), hostBinary);
  copyFileSync(join(sourceBinDir, "agent-collaboration"), cliBinary);
  chmodSync(hostBinary, 0o755);
  chmodSync(cliBinary, 0o755);
  const rows: LiveCheckRow[] = [];
  let harness: HostHarness | undefined;
  try {
    harness = await startHost({
      hostBinary,
      cliBinary,
      runDir,
      sdkPath: sdk.packageDirectory,
      pathEnv,
      resume: false,
    });
    const j1 = await journey1CreatePromptRead(harness);
    rows.push(j1.row);
    rows.push(await journey2LargeApproval(harness));
    if (j1.sessionRef.length > 0) {
      rows.push(await journey3CancelThenPrompt(harness, j1.sessionRef));
      rows.push(await journey4BusyQueue(harness, j1.sessionRef));
      const j5 = await journey5RestartAndReload(harness, j1.sessionId);
      harness = j5.harness;
      rows.push(j5.row);
      rows.push(journey6RouterMcpTool(harness, j5.sessionRef));
    }
    rows.push(journey7ErrorFidelity(harness));
  } finally {
    if (harness !== undefined) {
      await stopHost(harness.child, runDir);
    }
    rmSync(runDir, { recursive: true, force: true });
    rmSync(binSnapshotDir, { recursive: true, force: true });
    mkdirSync(evidenceDir, { recursive: true, mode: 0o700 });
    writeFileSync(
      join(evidenceDir, "host-live-report.json"),
      `${JSON.stringify({ sdkVersion: sdk.version, rows }, null, 2)}\n`,
      { mode: 0o600 },
    );
    const md = [
      "# Switchboard Enrolled Host Live Claude Haiku Report (B2)",
      "",
      "| Journey | Status | Detail |",
      "| --- | --- | --- |",
      ...rows.map((r) => `| \`${r.id}\` | ${r.status} | ${r.detail.replaceAll("|", "\\|")} |`),
      "",
    ].join("\n");
    writeFileSync(join(evidenceDir, "host-live-report.md"), md, { mode: 0o600 });
    process.stdout.write(md);
  }
  return rows.length === 7 && rows.every((r) => r.status === "passed") ? 0 : 1;
}

if (import.meta.main) {
  process.exitCode = await main(process.argv.slice(2));
}
