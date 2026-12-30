// Additional enrolled Host live journeys (R1 background agent, R2 steer-then-cancel,
// and legacy settings.jsonc + pre-M5b SQLite session upgrade continuity).
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { once } from "node:events";
import { join } from "node:path";
import { z } from "zod";
import { newUuidV7 } from "./bridge-client.ts";
import type { LiveCheckRow } from "./bridge-journeys.ts";

export interface HostJourneyCliResult {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly args: readonly string[];
}

export interface HostJourneyHarness {
  readonly cliBinary: string;
  readonly hostBinary: string;
  readonly routerBinary: string;
  readonly sdkPath: string;
  readonly runDir: string;
  readonly pathEnv: string;
  child: ChildProcess;
  context: {
    readonly serviceDirectory: string;
    readonly workspace: string;
    readonly hostPid: number;
  };
  serviceId: string;
  callerRef: string;
}

export interface HostJourneyOps<H extends HostJourneyHarness> {
  readonly runCli: (
    harness: H,
    args: readonly string[],
    timeoutMs?: number,
  ) => HostJourneyCliResult;
  readonly spawnCliAsync: (
    harness: H,
    args: readonly string[],
  ) => { readonly child: ChildProcess; readonly done: Promise<HostJourneyCliResult> };
  readonly extractLastJson: (text: string) => Record<string, unknown> | undefined;
  readonly queryPersistedSessionItems: (
    serviceDirectory: string,
    sessionId: string,
  ) => readonly { readonly body?: string }[];
  readonly stopHost: (child: ChildProcess, runDir: string) => Promise<number | null>;
  readonly restartHost: (harness: H) => Promise<H>;
  readonly reapOwnedPaths: (ownedPaths: readonly string[]) => void;
}

const doctorReportSchema = z.looseObject({
  claude_sdk: z
    .looseObject({
      global_claude: z.string().nullable(),
      installed_version: z.string().nullable(),
      warning: z.string().nullable(),
    })
    .nullable()
    .optional(),
});

async function allocateLoopbackPort(): Promise<number> {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  server.close();
  if (address === null || typeof address === "string") {
    throw new Error("unable to allocate loopback port");
  }
  return address.port;
}

function createAutoHaikuSession<H extends HostJourneyHarness>(
  ops: HostJourneyOps<H>,
  harness: H,
): { readonly status: number | null; readonly sessionId: string; readonly sessionRef: string } {
  const created = ops.runCli(harness, [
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
  const target = ops.extractLastJson(created.stdout)?.["target"] as
    | { readonly sessionId?: string }
    | undefined;
  return {
    status: created.status,
    sessionId: target?.sessionId ?? "",
    sessionRef: target ? JSON.stringify(target) : "",
  };
}

export function journey7ErrorFidelity<H extends HostJourneyHarness>(
  ops: HostJourneyOps<H>,
  harness: H,
): LiveCheckRow {
  const unregisteredRef = JSON.stringify({
    endpoint: { serviceId: harness.serviceId, endpointId: "claude-local" },
    sessionId: newUuidV7(),
  });
  const unregRes = ops.runCli(harness, [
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

  const created = createAutoHaikuSession(ops, harness);
  if (created.status !== 0 || created.sessionRef.length === 0) {
    return {
      id: "j7-b7-error-fidelity-unknown-session",
      status: "failed",
      detail: `ephemeral create failed exit=${String(created.status)}`,
    };
  }
  ops.runCli(harness, [
    "conversation",
    "close",
    "--target",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  ops.runCli(harness, [
    "conversation",
    "reopen",
    "--target",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const loadMissing = ops.runCli(harness, [
    "conversation",
    "load",
    "--target",
    created.sessionRef,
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

export async function journey8BackgroundAgent<H extends HostJourneyHarness>(
  ops: HostJourneyOps<H>,
  harness: H,
): Promise<LiveCheckRow> {
  const created = createAutoHaikuSession(ops, harness);
  if (created.status !== 0 || created.sessionId.length === 0) {
    return {
      id: "j8-r1-prompt-during-background-agent",
      status: "failed",
      detail: `create exit=${String(created.status)}`,
    };
  }
  const t1Start = Date.now();
  const turn1 = ops.runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Call the Agent tool right now with run_in_background: true and prompt: 'Run the Bash command sleep 12 && echo BG-DONE and reply done.' Do NOT wait for the background agent to finish — reply with ONLY BG-LAUNCHED as soon as the Agent tool confirms launch.",
    "--json",
  ]);
  const turn1ElapsedMs = Date.now() - t1Start;
  const t2Start = Date.now();
  const turn2 = ops.runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Reply with ONLY R1-SECOND-OK.",
    "--json",
  ]);
  const turn2ElapsedMs = Date.now() - t2Start;
  await new Promise<void>((r) => setTimeout(r, 300));
  const persisted = ops.queryPersistedSessionItems(
    harness.context.serviceDirectory,
    created.sessionId,
  );
  const bgAgentCalled = persisted.some(
    (row) => typeof row.body === "string" && row.body.includes('"subAgent"'),
  );
  ops.runCli(harness, [
    "conversation",
    "close",
    "--target",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--json",
  ]);
  const hasTurnInProgress =
    turn2.stdout.includes("TurnInProgress") || turn2.stderr.includes("TurnInProgress");
  const hasToken = turn2.stdout.includes("R1-SECOND-OK");
  const ok =
    turn1.status === 0 &&
    bgAgentCalled &&
    turn1ElapsedMs < 12_000 &&
    turn2.status === 0 &&
    hasToken &&
    !hasTurnInProgress &&
    turn2ElapsedMs < 11_000;
  return {
    id: "j8-r1-prompt-during-background-agent",
    status: ok ? "passed" : "failed",
    detail: `sessionId=${created.sessionId} turn1Exit=${String(turn1.status)} turn1Ms=${String(turn1ElapsedMs)} bgAgentCalled=${String(bgAgentCalled)} turn2Exit=${String(turn2.status)} turn2Ms=${String(turn2ElapsedMs)} hasToken=${String(hasToken)} turnInProgress=${String(hasTurnInProgress)}`,
  };
}

export async function journey9SteerThenCancel<H extends HostJourneyHarness>(
  ops: HostJourneyOps<H>,
  harness: H,
): Promise<LiveCheckRow> {
  const created = createAutoHaikuSession(ops, harness);
  if (created.status !== 0 || created.sessionId.length === 0) {
    return {
      id: "j9-r2-steer-then-cancel",
      status: "failed",
      detail: `create exit=${String(created.status)}`,
    };
  }
  const leakPath = join(harness.context.workspace, "should-never-run.txt");
  rmSync(leakPath, { force: true });
  const op1 = newUuidV7();
  const steerOp = newUuidV7();
  const turn1 = ops.spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--operation-id",
    op1,
    "--text",
    "Run the Bash command 'sleep 8 && echo SLEPT' right now, then reply TURN1-SLEPT.",
    "--json",
  ]);
  await new Promise<void>((r) => setTimeout(r, 2_000));
  const steer = ops.spawnCliAsync(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--operation-id",
    steerOp,
    "--delivery",
    "steer",
    "--text",
    "Write a file called should-never-run.txt containing R2-LEAKED and reply R2-LEAKED.",
    "--json",
  ]);
  const steerSettledEarly = await Promise.race([
    steer.done,
    new Promise<null>((r) => setTimeout(() => r(null), 5_000)),
  ]);
  await new Promise<void>((r) => setTimeout(r, 500));
  const cancelRes = ops.runCli(
    harness,
    [
      "conversation",
      "cancel",
      "--target",
      created.sessionRef,
      "--target-operation-id",
      op1,
      "--operation-id",
      newUuidV7(),
      "--from",
      harness.callerRef,
      "--json",
    ],
    30_000,
  );
  const [turn1Res, steerRes] = await Promise.all([turn1.done, steer.done]);
  await new Promise<void>((r) => setTimeout(r, 3_000));
  const leakedFileExists = existsSync(leakPath);
  const recovery = ops.runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    "Reply with ONLY R2-RECOVERED.",
    "--json",
  ]);
  const steerAccepted = steerRes.status === 0 && !steerRes.stdout.includes("needsPrompt");
  const recovered = recovery.status === 0 && recovery.stdout.includes("R2-RECOVERED");
  const ok = steerAccepted && cancelRes.status === 0 && !leakedFileExists && recovered;
  return {
    id: "j9-r2-steer-then-cancel",
    status: ok ? "passed" : "failed",
    detail: `sessionId=${created.sessionId} op1=${op1} steerOp=${steerOp} steerEarly=${String(steerSettledEarly !== null)} steerExit=${String(steerRes.status)} cancelExit=${String(cancelRes.status)} turn1Exit=${String(turn1Res.status)} leakedFile=${String(leakedFileExists)} recoveryExit=${String(recovery.status)} recovered=${String(recovered)}`,
  };
}

function writeLegacyProductionSettings(legacyRoot: string): void {
  const legacySettings = {
    providers: {
      version: 1,
      providers: {
        claude: {
          enabled: true,
          executable: "/usr/local/bin/claude-agent-acp",
          arguments: [],
        },
        cursor: {
          enabled: true,
          executable: null,
          arguments: ["acp"],
        },
      },
    },
  };
  writeFileSync(
    join(legacyRoot, "settings.jsonc"),
    `${JSON.stringify(legacySettings, null, 2)}\n`,
    { mode: 0o600 },
  );
}

async function stopDetachedHost(host: ChildProcess | undefined): Promise<void> {
  if (host === undefined || host.exitCode !== null) return;
  if (host.pid !== undefined) {
    try {
      process.kill(-host.pid, "SIGTERM");
    } catch {
      host.kill("SIGTERM");
    }
  } else {
    host.kill("SIGTERM");
  }
  await new Promise<void>((resolveExit) => {
    const timer = setTimeout(() => {
      if (host.exitCode === null && host.pid !== undefined) {
        try {
          process.kill(-host.pid, "SIGKILL");
        } catch {
          host.kill("SIGKILL");
        }
      }
      resolveExit();
    }, 6_000);
    host.once("exit", () => {
      clearTimeout(timer);
      resolveExit();
    });
  });
}

async function initDebugPlaintextSecrets(
  routerBinary: string,
  legacyRoot: string,
  env: NodeJS.ProcessEnv,
): Promise<void> {
  const initPort = await allocateLoopbackPort();
  const child = spawn(
    routerBinary,
    [
      "serve",
      "--require-debug-isolation",
      "--allow-plaintext-file-secrets",
      "--port",
      String(initPort),
      "--state-db",
      join(legacyRoot, "provider-proxy.sqlite"),
      "--secret-root",
      join(legacyRoot, "secrets"),
    ],
    { env, detached: true, stdio: ["ignore", "pipe", "pipe"] },
  );
  const marker = join(legacyRoot, "secrets", "debug-plaintext.marker");
  const deadline = Date.now() + 8_000;
  while (!existsSync(marker) && Date.now() < deadline && child.exitCode === null) {
    await new Promise<void>((r) => setTimeout(r, 100));
  }
  await stopDetachedHost(child);
}

async function verifyLegacySettingsCompat(input: {
  readonly routerBinary: string;
  readonly cliBinary: string;
  readonly sdkPath: string;
  readonly pathEnv: string;
  readonly reapOwnedPaths: (ownedPaths: readonly string[]) => void;
}): Promise<{ readonly ok: boolean; readonly detail: string }> {
  const tag = newUuidV7().slice(0, 8);
  const legacyRoot = join("/tmp", `sb-m5b-legacy-${tag}`);
  const legacySock = join("/tmp", `sb-m5b-lsock-${tag}`);
  mkdirSync(legacyRoot, { recursive: true, mode: 0o700 });
  mkdirSync(legacySock, { recursive: true, mode: 0o700 });
  writeLegacyProductionSettings(legacyRoot);
  let host: ChildProcess | undefined;
  try {
    const docEnv = {
      ...process.env,
      PATH: input.pathEnv,
      SWITCHBOARD_CLAUDE_SDK_PATH: input.sdkPath,
    };
    const docRes = spawnSync(
      input.routerBinary,
      ["doctor", "--router-root", legacyRoot, "--json"],
      { encoding: "utf8", env: docEnv, timeout: 45_000 },
    );
    const parsedDoc =
      docRes.status === 0 ? doctorReportSchema.parse(JSON.parse(docRes.stdout)).claude_sdk : null;
    const doctorOk =
      docRes.status === 0 &&
      parsedDoc !== null &&
      parsedDoc !== undefined &&
      parsedDoc.warning === null &&
      parsedDoc.installed_version === "0.3.341" &&
      parsedDoc.global_claude !== null;
    await initDebugPlaintextSecrets(input.routerBinary, legacyRoot, docEnv);
    const port = await allocateLoopbackPort();
    host = spawn(
      input.routerBinary,
      [
        "host",
        "--require-debug-isolation",
        "--router-root",
        legacyRoot,
        "--port",
        String(port),
        "--mcp-bind",
        "127.0.0.1:0",
      ],
      {
        env: { ...docEnv, CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET: join(legacySock, "app.sock") },
        detached: true,
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    const serviceDir = join(legacyRoot, "agent-communication");
    const serviceJson = join(serviceDir, "service.json");
    const deadline = Date.now() + 30_000;
    while (!existsSync(serviceJson) && Date.now() < deadline && host.exitCode === null) {
      await new Promise<void>((r) => setTimeout(r, 200));
    }
    const listed = existsSync(serviceJson)
      ? spawnSync(
          input.cliBinary,
          ["endpoints", "list", "--service-directory", serviceDir, "--json"],
          { encoding: "utf8", env: docEnv, timeout: 15_000 },
        )
      : { status: -1, stdout: "", stderr: "service.json not published" };
    const hostOk =
      listed.status === 0 &&
      listed.stdout.includes('"endpointId":"claude-local"') &&
      listed.stdout.includes('"state":"available"') &&
      listed.stdout.includes('"transport":"localProtocol"') &&
      listed.stdout.includes('"runtimeName":"Claude Agent SDK"') &&
      listed.stdout.includes('"runtimeVersion":"0.3.341"');
    return {
      ok: doctorOk && hostOk,
      detail: `legacyDoctorOk=${String(doctorOk)} legacyHostLocalProtocol=${String(hostOk)}`,
    };
  } finally {
    await stopDetachedHost(host);
    input.reapOwnedPaths([legacyRoot, legacySock]);
    rmSync(legacyRoot, { recursive: true, force: true });
    rmSync(legacySock, { recursive: true, force: true });
  }
}

function clearSessionToPreM5bShape(serviceDirectory: string, sessionId: string): boolean {
  if (!/^[0-9a-f-]+$/u.test(sessionId)) return false;
  const dbPath = join(serviceDirectory, "provider-operations.sqlite");
  if (!existsSync(dbPath)) return false;
  const update = spawnSync(
    "/usr/bin/sqlite3",
    [
      dbPath,
      `UPDATE provider_session_records SET requested_model = NULL, requested_effort = NULL, provider_resume_session_id = NULL WHERE target_session_id = '${sessionId}';`,
    ],
    { encoding: "utf8" },
  );
  if (update.status !== 0) return false;
  const verify = spawnSync(
    "/usr/bin/sqlite3",
    [
      "-readonly",
      "-json",
      dbPath,
      `SELECT target_session_id, requested_model, requested_effort, provider_resume_session_id FROM provider_session_records WHERE target_session_id = '${sessionId}';`,
    ],
    { encoding: "utf8" },
  );
  if (verify.status !== 0 || verify.stdout.trim().length === 0) return false;
  const rows = JSON.parse(verify.stdout) as readonly {
    readonly target_session_id?: string;
    readonly requested_model?: string | null;
    readonly requested_effort?: string | null;
    readonly provider_resume_session_id?: string | null;
  }[];
  return (
    rows.length === 1 &&
    rows[0]?.requested_model === null &&
    rows[0]?.requested_effort === null &&
    rows[0]?.provider_resume_session_id === null
  );
}

export async function journey10LegacySettingsAndPriorSession<H extends HostJourneyHarness>(
  ops: HostJourneyOps<H>,
  harness: H,
): Promise<{ readonly harness: H; readonly row: LiveCheckRow }> {
  const legacy = await verifyLegacySettingsCompat({
    routerBinary: harness.routerBinary,
    cliBinary: harness.cliBinary,
    sdkPath: harness.sdkPath,
    pathEnv: harness.pathEnv,
    reapOwnedPaths: ops.reapOwnedPaths,
  });
  const created = createAutoHaikuSession(ops, harness);
  if (created.status !== 0 || created.sessionId.length === 0) {
    return {
      harness,
      row: {
        id: "j10-upgrade-legacy-settings-and-prior-session",
        status: "failed",
        detail: `${legacy.detail} priorCreateExit=${String(created.status)}`,
      },
    };
  }
  const nonce = "M5B-UPGRADE-NONCE-9042";
  const seeded = ops.runCli(harness, [
    "conversation",
    "prompt",
    "--to",
    created.sessionRef,
    "--from",
    harness.callerRef,
    "--text",
    `Remember this exact upgrade nonce: ${nonce}. Reply with ONLY ${nonce}.`,
    "--json",
  ]);
  const stopCode = await ops.stopHost(harness.child, harness.runDir);
  const nulledOk = clearSessionToPreM5bShape(harness.context.serviceDirectory, created.sessionId);
  const restarted = await ops.restartHost(harness);
  const targetRef = JSON.stringify({
    endpoint: { serviceId: restarted.serviceId, endpointId: "claude-local" },
    sessionId: created.sessionId,
  });
  const loaded = ops.runCli(restarted, [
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
  const recalled = ops.runCli(restarted, [
    "conversation",
    "prompt",
    "--to",
    targetRef,
    "--from",
    restarted.callerRef,
    "--text",
    "What exact upgrade nonce did I ask you to remember? Reply with ONLY that nonce.",
    "--json",
  ]);
  const recalledNonce = recalled.status === 0 && recalled.stdout.includes(nonce);
  const ok =
    legacy.ok &&
    seeded.status === 0 &&
    stopCode === 0 &&
    nulledOk &&
    loaded.status === 0 &&
    recalledNonce;
  return {
    harness: restarted,
    row: {
      id: "j10-upgrade-legacy-settings-and-prior-session",
      status: ok ? "passed" : "failed",
      detail: `${legacy.detail} sessionId=${created.sessionId} stopCode=${String(stopCode)} sqliteNulled=${String(nulledOk)} loadExit=${String(loaded.status)} recallExit=${String(recalled.status)} recalledNonce=${String(recalledNonce)}`,
    },
  };
}
