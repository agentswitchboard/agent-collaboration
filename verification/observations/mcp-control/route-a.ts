// Isolated authenticated Route A Host. Only Claude needs the shared debug proxy. What is
// Antigravity's own is in route-a-antigravity.ts.
import { execFileSync, spawn, spawnSync, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, sep } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";
import { z } from "zod";
import { canonicalPath } from "../../filesystem-paths.ts";
import { healthCheck, HealthUnavailable } from "../runtime/runtime-configuration.ts";
import {
  launchRuntimeChild,
  processExit,
  runtimeClock,
  saveRecord,
} from "../runtime/runtime-plan.ts";
import { observeChild, processOperations, stopOwned } from "../runtime/runtime-processes.ts";
import { qualifyGlobalClaude, sha256 } from "../runtime/runtime-qualification.ts";
import { hostMcpPublicationSchema, type ProcessIdentity } from "../shared/evidence-models.ts";
import { decode } from "../../exact-json.ts";
import {
  authenticatedContextSchema as preparedHostSchema,
  readPrivateBearer,
  controlPlanSchema,
  type ControlPlan,
} from "./admission/control-plan.ts";
import { newOperationId } from "./transport/journey-requests.ts";
import { sessionRefSchema } from "./observations/observation-models.ts";
import { PROTECTED_PORTS, StreamingMcpClient } from "./transport/streaming-mcp-client.ts";
import {
  antigravityHostArguments,
  antigravityJourneyProblem,
  antigravityJourneySchemas,
  antigravityPlanSchema,
  antigravityPromptBudget,
  antigravitySelection,
  checkAntigravityLaunch,
} from "./route-a-antigravity.ts";
import {
  checkAntigravityBeforeHost,
  checkClaudeAfterTurns,
  checkClaudeBeforeHost,
  claudeSettingsFolder,
  refuseLiveCursor,
} from "./isolation/route-isolation.ts";
import { isolatedEnvironment } from "./isolation/starter-environment.ts";

const GATE = join(import.meta.dirname, "../providers/acp/session-control-stdio-gate.ts");
const pathSchema = z.string().refine(isAbsolute, "absolute path required");
const commitSchema = z.string().regex(/^[a-f0-9]{40}$/);
const artifactSchema = z.looseObject({
  path: pathSchema,
  sha256: z.string().regex(/^[a-f0-9]{64}$/),
});
const manifestSchema = z.looseObject({
  source_commit: commitSchema,
  dirty: z.literal(false),
  test_guard_features: z.tuple([z.literal("local-central-debug-host")]),
  binaries: z.looseObject({
    "codex-router": artifactSchema,
    "authenticated-provider-debug-host": artifactSchema,
  }),
});
export const routePlanSchema = z.strictObject({
  repository: pathSchema,
  sourceHead: commitSchema,
  proxyBaseline: commitSchema,
  buildManifest: pathSchema,
  evidence: pathSchema,
  runDirectory: pathSchema,
  port: z
    .number()
    .int()
    .min(1024)
    .max(65535)
    .refine((port) => !PROTECTED_PORTS.has(port))
    .optional(),
  version: z.string().min(1),
  claudeExecutable: pathSchema.optional(),
  claudeAdapter: pathSchema.optional(),
  /** Declares Haiku's effort, which the settings reload saves and expects back. */
  claudeEffort: z.string().min(1).optional(),
  cursor: z
    .strictObject({
      executable: pathSchema,
      selection: z
        .strictObject({
          model: z.string().regex(/grok/i),
          advertisedLabel: z.string().regex(/\bGrok\b/i),
        })
        .optional(),
      mode: z.enum(["ask", "plan", "agent"]).default("plan"),
    })
    .optional(),
  antigravity: antigravityPlanSchema.optional(),
  deadline: z.iso.datetime(),
  journey: z.discriminatedUnion("kind", [
    z.strictObject({ kind: z.literal("preflight") }),
    z.strictObject({
      kind: z.enum(["unansweredReopen", "unansweredClose", "cancelQueued", "refusedSteer"]),
    }),
    z.strictObject({
      kind: z.literal("unconfirmedCancel"),
      cursorCancelLoad: z.enum(["firstPrompt", "afterPrimer"]).optional(),
      primedCancelGuidance: z.literal(true).optional(),
    }),
    z.strictObject({
      kind: z.literal("savedModeSeed"),
      restoreReapply: z.enum(["named", "auto", "unconfirmed"]).optional(),
    }),
    z.strictObject({
      kind: z.literal("savedModeReopen"),
      record: pathSchema,
      observeSilentRestorePrompt: z.literal(true).optional(),
      restoreReapply: z.enum(["named", "auto", "unconfirmed"]).optional(),
    }),
    z.strictObject({ kind: z.literal("cancelRestartSeed") }),
    z.strictObject({ kind: z.literal("cancelRestartReopen"), record: pathSchema }),
    z.strictObject({ kind: z.literal("hostAdmissionSeed") }),
    z.strictObject({ kind: z.literal("hostAdmissionReopen"), record: pathSchema }),
    z.strictObject({
      kind: z.enum(["liveQueue", "liveSteer", "liveOtherSession", "liveQueueClose"]),
    }),
    ...antigravityJourneySchemas,
  ]),
});
type RoutePlan = z.infer<typeof routePlanSchema>;

function providerKind(
  plan: Pick<RoutePlan, "cursor" | "antigravity">,
): "claude" | "cursor" | "antigravity" {
  if (plan.antigravity !== undefined) return "antigravity";
  return plan.cursor === undefined ? "claude" : "cursor";
}

function isReopen(plan: Pick<RoutePlan, "journey">): boolean {
  return (
    plan.journey.kind === "savedModeReopen" ||
    plan.journey.kind === "cancelRestartReopen" ||
    plan.journey.kind === "settingsReloadReopen" ||
    plan.journey.kind === "hostAdmissionReopen"
  );
}
const publicationSchema = hostMcpPublicationSchema.extend({
  serviceId: z.uuid(),
  serviceEpoch: z.uuid(),
});

function assertSigned(artifact: z.infer<typeof artifactSchema>, identifier: string): void {
  if (sha256(artifact.path) !== artifact.sha256) throw new Error("signed artifact digest changed");
  execFileSync("/usr/bin/codesign", ["--verify", "--strict", artifact.path]);
  const signature = spawnSync("/usr/bin/codesign", ["-dv", artifact.path], { encoding: "utf8" });
  if (signature.error !== undefined) throw signature.error;
  const fields = signature.stderr.split("\n");
  if (
    signature.status !== 0 ||
    !fields.includes("Identifier=" + identifier) ||
    !fields.includes("TeamIdentifier=974QD84WVC")
  )
    throw new Error("debug signing identity mismatch");
}

function prepare(plan: RoutePlan) {
  const git = (...args: string[]): string =>
    execFileSync("git", ["-C", plan.repository, ...args], { encoding: "utf8" }).trim();
  if (git("rev-parse", "HEAD") !== plan.sourceHead || git("status", "--porcelain") !== "")
    throw new Error("the declared repository is not clean at the exact source pin");
  git(
    "diff",
    "--exit-code",
    "--quiet",
    plan.proxyBaseline,
    plan.sourceHead,
    "--",
    "crates/codex-router-proxy/migrations",
    "crates/codex-router-state/migrations",
    "crates/codex-router-state/legacy-migrations",
    "crates/codex-router-state/src/account_migrations.rs",
  );
  if (Date.now() >= Date.parse(plan.deadline)) throw new Error("the allocation expired");
  const manifest = manifestSchema.parse(JSON.parse(readFileSync(plan.buildManifest, "utf8")));
  if (manifest.source_commit !== plan.sourceHead) throw new Error("build manifest source mismatch");
  const router = manifest.binaries["codex-router"];
  const host = manifest.binaries["authenticated-provider-debug-host"];
  assertSigned(router, "dev.shravansunder.codex-router.debug");
  assertSigned(host, "dev.shravansunder.test.authenticated-provider-debug-host");
  const provider = prepareProvider(plan);
  const shared = join(homedir(), ".codex-router-debug");
  if (provider.kind === "claude" && realpathSync(shared) !== shared)
    throw new Error("noncanonical shared debug root");
  if (
    canonicalPath(plan.runDirectory) !== plan.runDirectory ||
    dirname(plan.runDirectory) !== realpathSync("/tmp")
  )
    throw new Error("the private run directory must be a canonical direct child of /tmp");
  if (existsSync(plan.runDirectory) !== isReopen(plan))
    throw new Error("only a restart reopen can use an existing private directory");
  const evidence = canonicalPath(plan.evidence);
  const protectedRoots = [
    shared,
    canonicalPath(join(homedir(), ".codex-router")),
    plan.runDirectory,
  ];
  if (
    evidence !== plan.evidence ||
    existsSync(evidence) ||
    protectedRoots.some((root) => evidence === root || evidence.startsWith(root + sep))
  )
    throw new Error("use a fresh evidence directory outside Router runtime roots");
  processOperations.table();
  const before = provider.kind === "claude" ? sharedSnapshot(shared) : undefined;
  if (before !== undefined && before.lockConsumers.length > 0)
    throw new Error("the shared debug Host lock is held");
  return { router, host, provider, shared, before, evidence };
}

export function prepareProvider(plan: RoutePlan) {
  if (plan.cursor !== undefined && plan.antigravity !== undefined)
    throw new Error("declare one provider");
  const undriven = antigravityJourneyProblem(
    plan.journey.kind,
    plan.antigravity !== undefined,
    plan.cursor === undefined && plan.claudeEffort !== undefined,
  );
  if (undriven !== null) throw new Error(undriven);
  if (plan.antigravity !== undefined)
    return {
      kind: "antigravity" as const,
      launch: checkAntigravityLaunch(plan.antigravity, plan.runDirectory, GATE, isReopen(plan)),
    };
  if (
    (plan.journey.kind === "refusedSteer" && plan.cursor === undefined) ||
    (plan.journey.kind === "cancelQueued" && plan.cursor !== undefined)
  )
    throw new Error("the steer and queue controls require Cursor and Claude respectively");
  if (plan.cursor !== undefined) {
    if (
      plan.journey.kind === "liveSteer" ||
      plan.journey.kind === "liveOtherSession" ||
      plan.journey.kind === "liveQueueClose"
    )
      throw new Error("this commissioned live route requires Claude");
    if (plan.journey.kind !== "preflight" && plan.cursor.selection === undefined)
      throw new Error("Cursor input requires a separately qualified Grok catalog choice");
    if (plan.journey.kind === "cancelRestartSeed" || plan.journey.kind === "cancelRestartReopen")
      throw new Error("the restart cancel route is commissioned for Claude");
    refuseLiveCursor();
    return { kind: "cursor" as const, executable: realpathSync(plan.cursor.executable) };
  }
  if (plan.port === undefined) throw new Error("Claude requires the debug proxy port");
  if (plan.claudeExecutable === undefined || plan.claudeAdapter === undefined)
    throw new Error("Claude requires its qualified executable and ACP package entry");
  const claude = qualifyGlobalClaude(plan.claudeExecutable, process.env.PATH);
  const adapter = realpathSync(plan.claudeAdapter);
  return {
    kind: "claude" as const,
    claude,
    adapter,
    library: realpathSync(join(dirname(adapter), "lib.js")),
  };
}

function inventory(
  root: string,
  relative = "",
): {
  path: string;
  bytes: string;
  mtimeNs: string;
  symlink: boolean;
}[] {
  return readdirSync(root, { withFileTypes: true })
    .sort((first, second) => first.name.localeCompare(second.name))
    .flatMap((item) => {
      const path = join(root, item.name);
      const relativePath = join(relative, item.name);
      const metadata = lstatSync(path, { bigint: true });
      const entry = {
        path: relativePath,
        bytes: String(metadata.size),
        mtimeNs: String(metadata.mtimeNs),
        symlink: metadata.isSymbolicLink(),
      };
      return item.isDirectory() ? [entry, ...inventory(path, relativePath)] : [entry];
    });
}

function sharedSnapshot(root: string) {
  const directory = join(root, "agent-communication");
  if (realpathSync(directory) !== directory)
    throw new Error("the shared collaboration directory is linked");
  const files = inventory(directory);
  if (files.some((file) => file.path === "provider-operations.sqlite-wal" && file.bytes !== "0"))
    throw new Error("shared provider store has a live WAL, so an immutable read is insufficient");
  const fileName = "provider-operations.sqlite";
  if (!files.some((file) => file.path === fileName && !file.symlink))
    throw new Error("shared provider store is absent or linked");
  const uri = pathToFileURL(join(directory, fileName));
  uri.searchParams.set("immutable", "1");
  const database = new DatabaseSync(uri, { readOnly: true });
  const migration = (() => {
    try {
      const row = database.prepare(
        "SELECT version, description, installed_on, success, hex(checksum) AS checksum, execution_time FROM _sqlx_migrations ORDER BY version DESC LIMIT 1",
      );
      row.setReadBigInts(true);
      return row.get() ?? null;
    } finally {
      database.close();
    }
  })();
  const topLevel = readdirSync(root)
    .sort()
    .filter((name) => !/^provider-proxy\.sqlite(?:-wal|-shm)?$/.test(name))
    .map((name) => {
      const stat = lstatSync(join(root, name), { bigint: true });
      return {
        name,
        mode: String(stat.mode),
        inode: String(stat.ino),
        size: String(stat.size),
        mtimeNs: String(stat.mtimeNs),
      };
    });
  const lock = join(root, "host.lock");
  if (!existsSync(lock)) throw new Error("the existing Claude proxy lock is required");
  const lockStat = lstatSync(lock, { bigint: true });
  if (!lockStat.isFile() || lockStat.isSymbolicLink())
    throw new Error("the shared debug lock is linked or invalid");
  const consumers = spawnSync("/usr/sbin/lsof", ["-t", "--", lock], {
    encoding: "utf8",
    timeout: 5000,
  });
  if (consumers.error !== undefined) throw consumers.error;
  if (consumers.status !== 0 && consumers.status !== 1)
    throw new Error("lock consumer lookup failed");
  return {
    files,
    topLevel,
    migration,
    lockInode: String(lockStat.ino),
    lockConsumers: consumers.stdout.trim().split(/\s+/).filter(Boolean),
  };
}

// healthCheck also wraps JSON decoding failures. Retry only startup unavailability.
const transientHealthErrors = new Set([
  "fetch failed",
  "The operation was aborted due to timeout",
  "health HTTP status 503",
]);

export async function ready(
  plan: Pick<
    RoutePlan,
    "runDirectory" | "deadline" | "cursor" | "antigravity" | "port" | "version"
  >,
  child: ChildProcess,
  known: Map<number, ProcessIdentity>,
  stopped: AbortSignal,
): Promise<z.infer<typeof publicationSchema>> {
  const path = join(plan.runDirectory, "agent-communication/service.json");
  const until =
    runtimeClock.monotonicNow() + Math.min(45_000, Date.parse(plan.deadline) - Date.now());
  while (runtimeClock.monotonicNow() < until) {
    stopped.throwIfAborted();
    if (processExit(child) !== null) throw new Error("Host exited before private publication");
    observeChild(child, known, processOperations);
    const marker = join(plan.runDirectory, "debug-host-context.json");
    if (
      existsSync(path) &&
      existsSync(marker) &&
      preparedHostSchema.parse(JSON.parse(readFileSync(marker, "utf8"))).hostPid === child.pid
    ) {
      const publication = publicationSchema.parse(decode(readFileSync(path, "utf8")));
      const endpoint = new URL(publication.mcp.session.url);
      if (
        endpoint.protocol !== "http:" ||
        endpoint.hostname !== "127.0.0.1" ||
        PROTECTED_PORTS.has(Number(endpoint.port))
      )
        throw new Error("Host published an unexpected MCP endpoint");
      if (providerKind(plan) !== "claude") return publication;
      if (plan.port === undefined) throw new Error("Claude requires the debug proxy port");
      try {
        await healthCheck({ port: plan.port, expected_version: plan.version });
        return publication;
      } catch (error) {
        if (!(error instanceof HealthUnavailable) || !transientHealthErrors.has(error.message))
          throw error;
      }
    }
    await runtimeClock.delay(150);
  }
  throw new Error("private Host readiness timed out");
}

function restartIntent(
  plan: RoutePlan,
  evidence: string,
): NonNullable<ControlPlan["sessionControl"]>["restart"] {
  return plan.journey.kind === "savedModeSeed" ||
    plan.journey.kind === "cancelRestartSeed" ||
    plan.journey.kind === "settingsReloadSeed" ||
    plan.journey.kind === "hostAdmissionSeed"
    ? { phase: "seed", record: join(evidence, "seed.json") }
    : plan.journey.kind === "savedModeReopen" ||
        plan.journey.kind === "cancelRestartReopen" ||
        plan.journey.kind === "settingsReloadReopen" ||
        plan.journey.kind === "hostAdmissionReopen"
      ? {
          phase: "reopen",
          record: plan.journey.record,
          sha256: sha256(plan.journey.record),
        }
      : undefined;
}

function routeCase(
  journey: Exclude<RoutePlan["journey"], { kind: "preflight" }>,
): ControlPlan["cases"][number] {
  switch (journey.kind) {
    case "savedModeSeed":
    case "savedModeReopen":
      return "savedModeRestart";
    case "cancelRestartSeed":
    case "cancelRestartReopen":
      return "cancelRestart";
    case "hostAdmissionSeed":
    case "hostAdmissionReopen":
      return "hostAdmissionSmoke";
    case "settingsReloadSeed":
    case "settingsReloadReopen":
      return "settingsReload";
    default:
      return journey.kind;
  }
}

function routePromptBudget(plan: RoutePlan): number {
  if (plan.journey.kind === "settingsReloadReopen" && plan.journey.closeAndLoad) return 2;
  if (plan.antigravity !== undefined) return antigravityPromptBudget(plan.journey.kind);
  if (plan.journey.kind === "hostAdmissionSeed") return 4;
  if (plan.journey.kind === "hostAdmissionReopen") return 1;
  if (plan.journey.kind === "liveQueue") return plan.cursor === undefined ? 3 : 2;
  if (plan.journey.kind === "unconfirmedCancel") {
    if (plan.journey.cursorCancelLoad === "afterPrimer" || plan.journey.primedCancelGuidance)
      return 4;
    if (plan.journey.cursorCancelLoad === undefined) return 3;
  }
  return 2;
}

function makeControlPlan(
  plan: RoutePlan,
  prepared: ReturnType<typeof prepare>,
  capture: string,
  publication: z.infer<typeof publicationSchema>,
  binding: z.infer<typeof preparedHostSchema>,
): ControlPlan {
  if (plan.journey.kind === "preflight") throw new Error("preflight does not drive MCP cases");
  const evidence = join(prepared.evidence, "case");
  const restart = restartIntent(plan, evidence);
  const caseName = routeCase(plan.journey);
  const actor = parentActor(publication, binding);
  const cursorCancelLoad =
    plan.journey.kind === "unconfirmedCancel" ? plan.journey.cursorCancelLoad : undefined;
  const primedCancelGuidance =
    plan.journey.kind === "unconfirmedCancel" && plan.journey.primedCancelGuidance === true;
  const restoreReapply =
    plan.journey.kind === "savedModeSeed" || plan.journey.kind === "savedModeReopen"
      ? plan.journey.restoreReapply
      : undefined;
  const maxPrompts = routePromptBudget(plan);
  return controlPlanSchema.parse({
    repository: plan.repository,
    sourceHead: plan.sourceHead,
    buildManifest: plan.buildManifest,
    host: { ...prepared.host, kind: "authenticatedProviderDebugHost", pid: binding.hostPid },
    bearerTokenPath: binding.sessionBearerTokenPath,
    hostContext: join(plan.runDirectory, "debug-host-context.json"),
    router: prepared.router,
    serviceDirectory: binding.serviceDirectory,
    expectedServiceId: publication.serviceId,
    expectedServiceEpoch: publication.serviceEpoch,
    endpointId: `${providerKind(plan)}-local`,
    workingDirectory: binding.workspace,
    actor,
    approver: actor,
    wrongRoleRequester: null,
    peer: {
      kind: "provider",
      selection:
        plan.antigravity === undefined
          ? {
              ...(plan.cursor?.selection ?? { model: "haiku", advertisedLabel: "Haiku 5.5" }),
              selectOnCreate: true,
              selectOnRestore: true,
              requiredOptions: {},
              ...(plan.claudeEffort === undefined ? {} : { effort: plan.claudeEffort }),
            }
          : antigravitySelection(plan.antigravity),
    },
    cases: [caseName],
    promptText: "Reply with READY. Do not use tools.",
    holdText: null,
    effects: { maxSessions: 2, maxPrompts },
    deadline: plan.deadline,
    evidence,
    schemaSource: null,
    continuation: null,
    sessionControl: {
      gateDirectory: capture,
      restore: "load",
      savedMode:
        restoreReapply === "auto"
          ? "auto"
          : restoreReapply === "unconfirmed"
            ? "default"
            : (plan.antigravity?.mode ??
              plan.cursor?.mode ??
              // Claude answers a Haiku Session with another model in plan mode.
              (caseName === "settingsReload" ? "default" : "plan")),
      ...(restoreReapply === undefined ? {} : { restoreReapply }),
      ...(cursorCancelLoad === undefined ? {} : { cursorCancelLoad }),
      ...(primedCancelGuidance ? { primedCancelGuidance: true } : {}),
      ...(plan.journey.kind === "savedModeReopen" && plan.journey.observeSilentRestorePrompt
        ? { observeSilentRestorePrompt: true }
        : {}),
      ...(plan.journey.kind === "settingsReloadReopen" && plan.journey.closeAndLoad
        ? { closeAndLoad: true }
        : {}),
      ...(restart === undefined ? {} : { restart }),
    },
  });
}

function parentActor(
  publication: z.infer<typeof publicationSchema>,
  binding: z.infer<typeof preparedHostSchema>,
) {
  return {
    kind: "session",
    session: {
      endpoint: { serviceId: publication.serviceId, endpointId: binding.parentEndpointId },
      sessionId: binding.parentSessionId,
    },
  } as const;
}

async function requireAuthentication(
  publication: z.infer<typeof publicationSchema>,
  binding: z.infer<typeof preparedHostSchema>,
  evidence: string,
): Promise<void> {
  const anonymous = new StreamingMcpClient(publication.mcp.session.url);
  const actor = parentActor(publication, binding).session;
  const result = await anonymous.callTool(
    "conversation_create",
    {
      operationId: newOperationId(),
      endpoint: actor.endpoint,
      workingDirectory: binding.workspace,
      access: "write-restricted",
      createdBy: actor,
      approver: actor,
      timeoutSeconds: 10,
    },
    { timeoutMs: 15000 },
  );
  saveRecord(join(evidence, "auth-negative-control.json"), result);
  const refusal = z.object({
    kind: z.literal("refused"),
    value: z.object({
      kind: z.literal("authenticationRequired"),
      stage: z.literal("validation"),
      effect: z.literal("none"),
    }),
  });
  if (!refusal.safeParse(result).success)
    throw new Error("bearerless create failed the authentication control");
}

async function providerCatalog(
  client: StreamingMcpClient,
  evidence: string,
  publication: z.infer<typeof publicationSchema>,
  binding: z.infer<typeof preparedHostSchema>,
  provider: { readonly kind: "cursor" | "antigravity"; readonly mode: string },
): Promise<void> {
  const endpointId = `${provider.kind}-local`;
  const actor = parentActor(publication, binding).session;
  const created = await client.callTool(
    "conversation_create",
    {
      operationId: newOperationId(),
      endpoint: { serviceId: publication.serviceId, endpointId },
      workingDirectory: binding.workspace,
      access: "write-restricted",
      createdBy: actor,
      approver: actor,
      mode: provider.mode,
      timeoutSeconds: 45,
    },
    { timeoutMs: 55_000 },
  );
  saveRecord(join(evidence, `${provider.kind}-create.json`), created);
  if (created.kind !== "answered") throw new Error("the metadata-only session failed");
  const { target } = z.object({ target: sessionRefSchema }).parse(created.value);
  if (
    target.endpoint.serviceId !== publication.serviceId ||
    target.endpoint.endpointId !== endpointId
  )
    throw new Error("the metadata-only create returned an unexpected SessionRef");
  const inspected = await client.callTool(
    "provider_session_inspect",
    { target },
    { timeoutMs: 5000 },
  );
  saveRecord(join(evidence, `${provider.kind}-catalog.json`), inspected);
  if (inspected.kind !== "answered") throw new Error("the metadata-only inspect failed");
}

async function runControl(plan: ControlPlan, evidence: string, signal: AbortSignal): Promise<void> {
  const path = join(evidence, "plan.json");
  saveRecord(path, plan);
  for (const flags of [["--check"], []]) {
    signal.throwIfAborted();
    const runner = spawn(process.execPath, [join(import.meta.dirname, "run.ts"), path, ...flags], {
      stdio: "inherit",
      signal,
    });
    const [status] = await once(runner, "exit");
    if (status !== 0) throw new Error("MCP control driver exited " + String(status));
  }
}

function prepareLaunch(plan: RoutePlan, prepared: ReturnType<typeof prepare>, capture: string) {
  const { shared } = prepared;
  const { provider } = prepared;
  const command = [
    prepared.host.path,
    isReopen(plan) ? "--resume-run-directory" : "--run-directory",
    plan.runDirectory,
  ];
  const driver: Record<string, string> = { RUST_LOG: "warn" };
  if (provider.kind === "claude") {
    command.push(
      "--proxy-root",
      shared,
      "--router-binary",
      prepared.router.path,
      "--port",
      String(plan.port),
      "--claude-acp-executable",
      provider.adapter,
    );
    driver["CLAUDE_CONFIG_DIR"] = claudeSettingsFolder(plan.runDirectory);
    driver["CLAUDE_CODE_EXECUTABLE"] = provider.claude.canonicalPath;
    driver["CODEX_ROUTER_SESSION_CONTROL_GATE"] = capture;
    driver["CODEX_ROUTER_SESSION_CONTROL_CLAUDE_LIBRARY"] = pathToFileURL(provider.library).href;
    driver["NODE_OPTIONS"] = "--import=" + pathToFileURL(GATE).href;
  } else if (provider.kind === "antigravity") {
    command.push(...antigravityHostArguments(provider.launch, capture));
    driver["HOME"] = provider.launch.hostHome;
  } else {
    command.push("--cursor-acp-executable", process.execPath);
    driver["CODEX_ROUTER_SESSION_CONTROL_GATE"] = capture;
    for (const argument of [
      GATE,
      cursorCaptureArgument(plan),
      "--",
      provider.executable,
      "--disable-auto-update",
      "--disable-project-configs",
      "--workspace",
      join(plan.runDirectory, "agent-workspace"),
      "--trust",
      "acp",
    ])
      command.push("--cursor-acp-arguments", argument);
    driver["CURSOR_AGENT_DISABLE_DEBUG_LOG"] = "1";
  }
  recordLaunch(plan, prepared, command);
  return { command, driver, environment: isolatedEnvironment(process.env, driver) };
}

async function drive(
  plan: RoutePlan,
  prepared: ReturnType<typeof prepare>,
  signal: AbortSignal,
): Promise<void> {
  const { evidence, provider, before } = prepared;
  mkdirSync(evidence, { mode: 0o700 });
  const capture = join(evidence, "gate");
  mkdirSync(capture, { mode: 0o700 });
  if (before !== undefined) saveRecord(join(evidence, "before.json"), before);
  const { command, driver, environment } = prepareLaunch(plan, prepared, capture);
  if (provider.kind === "claude")
    await checkClaudeBeforeHost({
      claude: provider.claude.canonicalPath,
      environment,
      driver,
      runDirectory: plan.runDirectory,
      reopen: isReopen(plan),
      evidence,
    });
  if (provider.kind === "antigravity")
    checkAntigravityBeforeHost({
      agent: provider.launch.agent,
      agentKind: provider.launch.agentKind,
      home: provider.launch.hostHome,
      environment,
      driver,
      evidence,
    });
  const known = new Map<number, ProcessIdentity>();
  let child: ChildProcess | undefined;
  let journeyFinished = false;
  try {
    signal.throwIfAborted();
    child = await launchRuntimeChild({
      command,
      environment,
      stdout: join(evidence, "host.stdout"),
      stderr: join(evidence, "host.stderr"),
    });
    const publication = await ready(plan, child, known, signal);
    const binding = preparedHostSchema.parse(
      JSON.parse(readFileSync(join(plan.runDirectory, "debug-host-context.json"), "utf8")),
    );
    if (
      binding.hostPid !== child.pid ||
      binding.runDirectory !== plan.runDirectory ||
      binding.parentEndpointId !== `${provider.kind}-local` ||
      binding.serviceDirectory !== join(plan.runDirectory, "agent-communication")
    )
      throw new Error("the authenticated Host did not publish its private collaboration store");
    await requireAuthentication(publication, binding, evidence);
    const client = new StreamingMcpClient(
      publication.mcp.session.url,
      readPrivateBearer(binding.sessionBearerTokenPath),
    );
    if ((await client.initialize(5000)).kind !== "answered")
      throw new Error("private MCP initialize failed");
    const endpoints = await client.callTool("endpoints_list", {}, { timeoutMs: 5000 });
    saveRecord(join(evidence, "endpoints.json"), endpoints);
    if (endpoints.kind !== "answered" || !existsSync(join(capture, "wire.jsonl")))
      throw new Error("the declared provider route has no ACP capture");
    const cataloged = plan.antigravity ?? plan.cursor;
    if (plan.journey.kind === "preflight" && provider.kind !== "claude" && cataloged !== undefined)
      await providerCatalog(client, evidence, publication, binding, {
        kind: provider.kind,
        mode: cataloged.mode,
      });
    if (plan.journey.kind !== "preflight")
      await runControl(
        makeControlPlan(plan, prepared, capture, publication, binding),
        evidence,
        signal,
      );
    journeyFinished = true;
  } finally {
    await settleRoute(child, known, prepared);
    // A failed journey is read too: what its agent was offered matters more than its own failure.
    if (provider.kind === "claude")
      checkClaudeAfterTurns({
        runDirectory: plan.runDirectory,
        evidence,
        sessionExpected: journeyFinished && plan.journey.kind !== "preflight",
      });
  }
}

function recordLaunch(
  plan: RoutePlan,
  prepared: ReturnType<typeof prepare>,
  command: string[],
): void {
  saveRecord(join(prepared.evidence, "launch.json"), {
    argv: command,
    sourceHead: plan.sourceHead,
    host: prepared.host,
    router: prepared.router,
    provider: prepared.provider.kind,
    ...(prepared.provider.kind === "antigravity"
      ? { agent: prepared.provider.launch.agent, agentKind: prepared.provider.launch.agentKind }
      : {}),
    gateSha256: sha256(GATE),
  });
}

// An authenticated Host restart keeps provider argv byte-identical. Older seeds put
// the first capture path in argv, so preserve it while directing writes through env.
function cursorCaptureArgument(plan: RoutePlan): string {
  if (!isReopen(plan)) return join(plan.runDirectory, "cursor-acp-capture");
  const previous = z
    .looseObject({
      cursorProvider: z.looseObject({ arguments: z.array(z.string()).min(2) }),
    })
    .parse(JSON.parse(readFileSync(join(plan.runDirectory, "debug-host-context.json"), "utf8")));
  const captureArgument = previous.cursorProvider.arguments[1];
  if (captureArgument === undefined || !isAbsolute(captureArgument))
    throw new Error("the stopped Cursor Host has no stable ACP capture argument");
  return captureArgument;
}

async function settleRoute(
  child: ChildProcess | undefined,
  known: Map<number, ProcessIdentity>,
  prepared: ReturnType<typeof prepare>,
): Promise<void> {
  try {
    if (child !== undefined) {
      const result = await stopOwned(child, known);
      saveRecord(join(prepared.evidence, "settlement.json"), result);
      if (result.exit !== 0 || result.errors.length > 0 || Object.keys(result.remaining).length > 0)
        throw new Error("authenticated Host cleanup incomplete");
    }
  } finally {
    verifySharedAfter(prepared);
  }
}

function verifySharedAfter(prepared: ReturnType<typeof prepare>): void {
  if (prepared.before === undefined) return;
  const after = sharedSnapshot(prepared.shared);
  saveRecord(join(prepared.evidence, "after.json"), after);
  if (!isDeepStrictEqual(prepared.before, after))
    throw new Error("shared collaboration inventory, migration or lock changed");
}

async function main(arguments_: string[]): Promise<number> {
  const [path, flag, extra] = arguments_;
  if (path === "--help" || path === undefined) {
    process.stdout.write(
      "Usage: node verification/observations/mcp-control/route-a.ts PLAN.json [--check]\n",
    );
    return path === "--help" ? 0 : 2;
  }
  if ((flag !== undefined && flag !== "--check") || extra !== undefined) return 2;
  const plan = routePlanSchema.parse(JSON.parse(readFileSync(path, "utf8")));
  const prepared = prepare(plan);
  if (flag === "--check") {
    process.stdout.write(
      "Route A preflight passed without starting a Host or proxy or making a model call.\n",
    );
    return 0;
  }
  const controller = new AbortController();
  const interrupt = (): void => controller.abort(new Error("Route A interrupted"));
  process.once("SIGINT", interrupt);
  process.once("SIGTERM", interrupt);
  try {
    await drive(plan, prepared, controller.signal);
    return 0;
  } finally {
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", interrupt);
  }
}
if (import.meta.main) process.exitCode = await main(process.argv.slice(2));
