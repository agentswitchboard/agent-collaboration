// The declared target of one MCP control run and its `--check`. Checking reads files and runs
// read-only local commands (git, the owner lookup and, on macOS, lsof for the declared Host
// process's executable); it opens no socket, calls no MCP tool, signals nothing and launches
// nothing, so it has zero Host, provider or model effects.
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  closeSync,
  constants,
  fstatSync,
  openSync,
  existsSync,
  lstatSync,
  readdirSync,
  readFileSync,
  realpathSync,
  statSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, sep } from "node:path";
import { z } from "zod";
import { declaredProviderSelectionSchema } from "../observations/declared-model.ts";
import { decode } from "../../../exact-json.ts";
import { hostMcpPublicationSchema } from "../../shared/evidence-models.ts";
import { concurrentSteerAgentProblem } from "./concurrent-steer-agent-declaration.ts";
import {
  preparedContextBinding,
  readKeptRecord,
  reloadContinuityProblem,
} from "./continuation-record.ts";
import {
  extractLockedNames,
  extractSessionUpdates,
  inventoryDefects,
  loadAcpInventory,
  lockedCoverageDefects,
  lockedSchemaVersion,
} from "../inventory/acp-inventory.ts";
import { sessionRefSchema } from "../observations/observation-models.ts";
import { PROTECTED_PORTS } from "../transport/streaming-mcp-client.ts";

const absolutePath = z.string().refine(isAbsolute, "absolute path required");
const artifactSchema = z.strictObject({
  path: absolutePath,
  sha256: z.string().regex(/^[0-9a-f]{64}$/),
});
// The run's caller: the local operator's existing Human identity from the owner lookup, or an
// actual hosted requester acting as itself. Never a borrowed Session (mcp-facade.md, Callers).
const actorSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("human"),
    humanId: z.string().min(1),
    source: z.literal("ownerLookup"),
  }),
  z.strictObject({ kind: z.literal("session"), session: sessionRefSchema }),
]);
const sessionControlCases = z.enum([
  "savedModeRestart",
  "unansweredReopen",
  "unansweredClose",
  "unconfirmedCancel",
  "cancelRestart",
  "cancelQueued",
  "refusedSteer",
  "hostAdmissionSmoke",
  "liveQueue",
  "liveSteer",
  "liveOtherSession",
  "liveQueueClose",
  "settingsReload",
  "concurrentSteer",
  "idleSteer",
  "routerMcpReach",
]);
export const controlCaseSchema = z.enum([
  "lifecycle",
  "callerLoss",
  "explicitCancel",
  "staleCancel",
  "wrongRole",
  "loadResume",
  // The two-lifetime continuation profile: one lone case per lifetime (continuation-record.ts).
  "continuationRetain",
  "continuationReload",
  ...sessionControlCases.options,
]);
// Which normal Host artifact serves the run: the automation acceptance Host, or the Router's
// own foreground Host, each the manifest entry of that name. Never inferred from a path.
const hostKindSchema = z.enum([
  "automationDebugHost",
  "authenticatedProviderDebugHost",
  "foregroundRouterHost",
  "providerOnlyFixtureHost",
]);
const MANIFEST_ENTRY: Readonly<Record<z.infer<typeof hostKindSchema>, string>> = {
  authenticatedProviderDebugHost: "authenticated-provider-debug-host",
  automationDebugHost: "automation-debug-host",
  foregroundRouterHost: "codex-router",
  providerOnlyFixtureHost: "provider-only-debug-host",
};
// The continuation phase this lifetime runs: retain writes the exclusive record inside its own
// fresh evidence; reload consumes the kept record, bound by its exact digest.
const continuationSchema = z.discriminatedUnion("phase", [
  z.strictObject({ phase: z.literal("retain"), record: absolutePath }),
  z.strictObject({
    phase: z.literal("reload"),
    record: absolutePath,
    recordSha256: z.string().regex(/^[0-9a-f]{64}$/),
  }),
]);
export const controlPlanSchema = z.strictObject({
  repository: absolutePath,
  sourceHead: z.string().regex(/^[0-9a-f]{40}$/),
  buildManifest: absolutePath,
  host: z.strictObject({
    kind: hostKindSchema,
    pid: z.number().int().positive(),
    ...artifactSchema.shape,
  }),
  // The automation Host's prepared-context marker, which names its provider launch.
  hostContext: absolutePath.nullable(),
  router: artifactSchema,
  bearerTokenPath: absolutePath.optional(),
  serviceDirectory: absolutePath,
  expectedServiceId: z.uuid(),
  expectedServiceEpoch: z.uuid(),
  endpointId: z.string().min(1),
  workingDirectory: absolutePath,
  actor: actorSchema,
  approver: actorSchema,
  // A real identity that is neither the creator nor the Approver, for the declared wrong-role
  // refusal; required only when that case runs. It proves the existing role check, not identity.
  wrongRoleRequester: actorSchema.nullable(),
  // A controlled peer names its own receipt and private release socket; a real provider has neither.
  peer: z.discriminatedUnion("kind", [
    z.strictObject({
      kind: z.literal("controlled"),
      receipt: absolutePath,
      releaseSocket: absolutePath,
    }),
    z.strictObject({ kind: z.literal("provider"), selection: declaredProviderSelectionSchema }),
    z.strictObject({ kind: z.literal("sessionControlFixture") }),
  ]),
  cases: z.array(controlCaseSchema).min(1),
  // The harmless prompt each case submits. The controlled peer answers any text but "hold",
  // which it holds; a real provider gets a declared inference prompt and no hold text.
  promptText: z.string().min(1),
  holdText: z.string().min(1).nullable(),
  effects: z.strictObject({
    maxSessions: z.number().int().positive(),
    maxPrompts: z.number().int().positive(),
  }),
  deadline: z.iso.datetime(),
  evidence: absolutePath,
  schemaSource: absolutePath.nullable(),
  continuation: continuationSchema.nullable(),
  sessionControl: z
    .strictObject({
      gateDirectory: absolutePath,
      restore: z.enum(["load", "resume"]),
      savedMode: z.string().min(1),
      closePrimer: z.literal(false).optional(),
      observeSilentRestorePrompt: z.literal(true).optional(),
      cursorCancelLoad: z.enum(["firstPrompt", "afterPrimer"]).optional(),
      primedCancelGuidance: z.literal(true).optional(),
      restoreReapply: z.enum(["named", "auto", "unconfirmed"]).optional(),
      closeAndLoad: z.literal(true).optional(),
      restart: z
        .discriminatedUnion("phase", [
          z.strictObject({ phase: z.literal("seed"), record: absolutePath }),
          z.strictObject({
            phase: z.literal("reopen"),
            record: absolutePath,
            sha256: z.string().regex(/^[0-9a-f]{64}$/),
          }),
        ])
        .optional(),
    })
    .optional(),
});
export type ControlPlan = z.infer<typeof controlPlanSchema>;
export type ControlCase = z.infer<typeof controlCaseSchema>;

// Each case's own Sessions and provider prompts, so a plan cannot under-declare its effects.
const CASE_EFFECTS: Readonly<
  Record<ControlCase, { readonly sessions: number; readonly prompts: number }>
> = {
  lifecycle: { sessions: 1, prompts: 1 },
  callerLoss: { sessions: 1, prompts: 1 },
  explicitCancel: { sessions: 1, prompts: 1 },
  staleCancel: { sessions: 1, prompts: 1 },
  wrongRole: { sessions: 1, prompts: 0 },
  loadResume: { sessions: 1, prompts: 3 },
  // One Session and one prompt, plus resume and close refused before any dispatch.
  continuationRetain: { sessions: 1, prompts: 1 },
  // No new Session: one load of the kept Session and one prompt.
  continuationReload: { sessions: 0, prompts: 1 },
  savedModeRestart: { sessions: 1, prompts: 1 }, // Each lifetime is admitted separately.
  unansweredReopen: { sessions: 2, prompts: 2 },
  unansweredClose: { sessions: 1, prompts: 2 },
  // Reserve the refusal probe too. A wrong build could dispatch it.
  unconfirmedCancel: { sessions: 1, prompts: 3 },
  cancelRestart: { sessions: 1, prompts: 2 },
  cancelQueued: { sessions: 1, prompts: 2 },
  refusedSteer: { sessions: 1, prompts: 2 },
  hostAdmissionSmoke: { sessions: 2, prompts: 4 },
  liveQueue: { sessions: 1, prompts: 3 },
  liveSteer: { sessions: 1, prompts: 2 },
  liveOtherSession: { sessions: 2, prompts: 2 },
  liveQueueClose: { sessions: 1, prompts: 2 },
  settingsReload: { sessions: 1, prompts: 1 }, // Each lifetime is admitted separately.
  concurrentSteer: { sessions: 1, prompts: 2 },
  // The refused steer sends nothing. Reserve it, because a wrong build could send it.
  idleSteer: { sessions: 1, prompts: 1 },
  routerMcpReach: { sessions: 1, prompts: 1 },
};
const CONTINUATION_CASE = { retain: "continuationRetain", reload: "continuationReload" } as const;
const OWNER_LOOKUP_COMMAND = "/usr/bin/id"; // collaboration-client owner_identity_resolution.rs:8

export interface CheckedTarget {
  readonly mcpEndpoint: string;
  readonly providerStore: string;
}

const sha256File = (path: string): string =>
  createHash("sha256").update(readFileSync(path)).digest("hex");

/** Every declared identity, checked without contacting the Host. Throws on the first mismatch. */
export function checkControlPlan(plan: ControlPlan, now: Date): CheckedTarget {
  if (plan.host.kind === "authenticatedProviderDebugHost") {
    if (plan.bearerTokenPath === undefined)
      throw new Error("authenticated Host requires its bearer");
    checkAutomationContext(plan);
  }
  if (plan.bearerTokenPath !== undefined) readPrivateBearer(plan.bearerTokenPath);
  checkSessionControlDeclaration(plan);
  checkSource(plan);
  checkContinuationDeclaration(plan);
  for (const artifact of [plan.host, plan.router])
    if (sha256File(artifact.path) !== artifact.sha256)
      throw new Error(`${artifact.path} hash differs from the plan`);
  checkNormalArtifacts(plan);
  checkHostProcess(plan);
  const service = hostMcpPublicationSchema
    .extend({
      serviceId: z.string(),
      serviceEpoch: z.string(),
    })
    .parse(decode(readFileSync(join(plan.serviceDirectory, "service.json"), "utf8")));
  if (
    service.serviceId !== plan.expectedServiceId ||
    service.serviceEpoch !== plan.expectedServiceEpoch
  )
    throw new Error("the service identity or epoch differs from the plan");
  if (isProductionRouterPath(plan.serviceDirectory, homedir()))
    throw new Error("the production Router root is outside this journey");
  if (PROTECTED_PORTS.has(Number(new URL(service.mcp.session.url).port)))
    throw new Error("the MCP endpoint is on a protected production port");
  const providerStore = join(plan.serviceDirectory, "provider-operations.sqlite");
  if (!existsSync(providerStore)) throw new Error("the owning provider store is absent");
  if (!statSync(plan.workingDirectory).isDirectory())
    throw new Error("the provider working directory is absent");
  checkActor(plan);
  checkEffectsAndTime(plan, now);
  checkInventory(plan);
  if (existsSync(plan.evidence) && readdirSync(plan.evidence).length > 0)
    throw new Error("the evidence directory is not fresh");
  if (plan.peer.kind === "controlled") {
    if (Buffer.byteLength(plan.peer.releaseSocket) >= 104)
      throw new Error("the private release socket path must be under 104 bytes");
    const parent = statSync(dirname(plan.peer.releaseSocket));
    if (
      !parent.isDirectory() ||
      (parent.mode & 0o777) !== 0o700 ||
      parent.uid !== process.getuid?.()
    )
      throw new Error("the release control parent must be an owned private directory");
    if (existsSync(plan.peer.releaseSocket)) {
      const socket = statSync(plan.peer.releaseSocket);
      if (
        !socket.isSocket() ||
        (socket.mode & 0o777) !== 0o600 ||
        socket.uid !== process.getuid?.()
      )
        throw new Error("the release control must be an owned private socket");
    }
  }
  checkContinuationRecord(plan);
  return { mcpEndpoint: service.mcp.session.url, providerStore };
}

const manifestSchema = z.looseObject({
  source_commit: z.string(),
  dirty: z.literal(false),
  test_guard_features: z.array(z.string()),
  binaries: z.record(z.string(), z.looseObject({ path: absolutePath, sha256: z.string() })),
});

/**
 * Both the Host and the Router must be the normal manifest's own artifacts at their recorded
 * paths, not self-consistently declared unrelated files. A foreground Host is the Router binary.
 */
function checkNormalArtifacts(plan: ControlPlan): void {
  const manifest = manifestSchema.parse(decode(readFileSync(plan.buildManifest, "utf8")));
  if (manifest.source_commit !== plan.sourceHead)
    throw new Error("the build manifest is for another source");
  if (plan.host.kind === "authenticatedProviderDebugHost") {
    if (
      manifest.test_guard_features.length !== 1 ||
      manifest.test_guard_features[0] !== "local-central-debug-host"
    )
      throw new Error("unexpected authenticated Host test guard features");
  } else if (manifest.test_guard_features.length > 0)
    throw new Error("the build manifest is not a normal build: it enables test guard features");
  const sameArtifact = (
    entry: { path: string; sha256: string } | undefined,
    artifact: { path: string; sha256: string },
  ): boolean =>
    entry !== undefined &&
    entry.sha256 === artifact.sha256 &&
    existsSync(entry.path) &&
    realpathSync(entry.path) === realpathSync(artifact.path);
  if (!sameArtifact(manifest.binaries[MANIFEST_ENTRY[plan.host.kind]], plan.host))
    throw new Error("the Host is not the manifest's build");
  if (!sameArtifact(manifest.binaries["codex-router"], plan.router))
    throw new Error("the Router is not the manifest's build");
  if (
    plan.host.kind === "foregroundRouterHost" &&
    (plan.host.sha256 !== plan.router.sha256 ||
      realpathSync(plan.host.path) !== realpathSync(plan.router.path))
  )
    throw new Error("a foreground Router Host is the declared Router artifact itself");
}

/** The executable a live process runs, read without signalling it; null when unreadable. */
function processExecutable(pid: number): string | null {
  if (process.platform === "linux") {
    try {
      return realpathSync(`/proc/${pid}/exe`);
    } catch {
      return null;
    }
  }
  // macOS: the process's first text mapping is its executable (lsof -d txt).
  const listed = spawnSync("/usr/sbin/lsof", ["-a", "-p", String(pid), "-d", "txt", "-Fn"], {
    encoding: "utf8",
    timeout: 5000,
    env: { ...process.env, LC_ALL: "C" },
  });
  if (listed.error !== undefined || listed.status !== 0) return null;
  const first = listed.stdout.split("\n").find((line) => line.startsWith("n"));
  const path = first?.slice(1);
  return path === undefined || !existsSync(path) ? null : realpathSync(path);
}

/** The declared Host process must be live and running the declared Host artifact. */
function checkHostProcess(plan: ControlPlan): void {
  if (processExecutable(plan.host.pid) !== realpathSync(plan.host.path))
    throw new Error("the declared Host process is not running the declared Host artifact");
}

/** A continuation phase runs only its own lone case on the automation Host with its context. */
function checkContinuationDeclaration(plan: ControlPlan): void {
  const phaseCases = plan.cases.filter(
    (name) => name === CONTINUATION_CASE.retain || name === CONTINUATION_CASE.reload,
  );
  if (plan.continuation === null) {
    if (phaseCases.length > 0)
      throw new Error(`${phaseCases.join(", ")} needs its continuation declaration`);
    return;
  }
  const own = CONTINUATION_CASE[plan.continuation.phase];
  if (plan.cases.length !== 1 || plan.cases[0] !== own)
    throw new Error(`a ${plan.continuation.phase} continuation runs ${own} as its only case`);
  if (plan.host.kind !== "automationDebugHost")
    throw new Error(
      "a continuation reopens the automation Host's own context; select the automation Host",
    );
  if (plan.hostContext === null) throw new Error("a continuation needs the declared Host context");
}

/** The retain record's exclusive place, or the kept record's continuity, before any effect. */
function checkContinuationRecord(plan: ControlPlan): void {
  if (plan.continuation === null) return;
  const binding = preparedContextBinding(plan);
  if (plan.continuation.phase === "retain") {
    if (dirname(plan.continuation.record) !== plan.evidence)
      throw new Error("the continuation record must be written inside the evidence directory");
    if (existsSync(plan.continuation.record))
      throw new Error("the continuation record already exists");
    return;
  }
  if (dirname(plan.continuation.record) === plan.evidence)
    throw new Error("the kept continuation record cannot live in the new evidence directory");
  const problem = reloadContinuityProblem(plan, readKeptRecord(plan), binding);
  if (problem !== null) throw new Error(problem);
}

/**
 * True for the production Router root (`~/.codex-router`) and anything inside it, after symlinks
 * are resolved. Sibling roots such as the normal debug Router (`~/.codex-router-debug`) are not
 * production and stay usable for ordinary checks.
 */
export function isProductionRouterPath(path: string, home: string): boolean {
  const resolve = (candidate: string): string =>
    existsSync(candidate) ? realpathSync(candidate) : candidate;
  const production = resolve(join(home, ".codex-router"));
  const resolved = resolve(path);
  return resolved === production || resolved.startsWith(`${production}${sep}`);
}

function checkSource(plan: ControlPlan): void {
  const git = (...args: string[]): string =>
    execFileSync("git", ["-C", plan.repository, ...args], { encoding: "utf8" }).trim();
  if (git("rev-parse", "HEAD") !== plan.sourceHead)
    throw new Error("the repository is not at the declared source head");
  if (git("status", "--porcelain") !== "")
    throw new Error("the repository has uncommitted changes");
}

function checkSessionControlDeclaration(plan: ControlPlan): void {
  const selected = plan.cases.filter((name) => sessionControlCases.safeParse(name).success);
  const control = plan.sessionControl;
  const fixture = plan.peer.kind === "sessionControlFixture";
  if (fixture !== (plan.host.kind === "providerOnlyFixtureHost"))
    throw new Error("the provider-only Host is reserved for the scripted session-control peer");
  if (control === undefined) {
    if (fixture || selected.length > 0) throw new Error("session-control declaration required");
    return;
  }
  if (
    selected.length !== 1 ||
    plan.cases.length !== 1 ||
    plan.continuation !== null ||
    plan.peer.kind === "controlled" ||
    (!fixture &&
      plan.host.kind !== "foregroundRouterHost" &&
      plan.host.kind !== "automationDebugHost" &&
      plan.host.kind !== "authenticatedProviderDebugHost")
  )
    throw new Error("declare one session-control case on its own gated Host connection");
  if (
    (control.restart !== undefined) !==
    (selected[0] === "savedModeRestart" ||
      selected[0] === "cancelRestart" ||
      selected[0] === "settingsReload" ||
      selected[0] === "hostAdmissionSmoke")
  )
    throw new Error("only the restart cases declare seed and reopen lifetimes");
  if (selected[0] === "hostAdmissionSmoke") checkHostAdmissionSmoke(plan, control);
  if (
    control.closeAndLoad &&
    (selected[0] !== "settingsReload" || control.restart?.phase !== "reopen")
  )
    throw new Error("only a reopened settings reload can close and load again");
  const undeclared = concurrentSteerAgentProblem(plan);
  if (undeclared !== null) throw new Error(undeclared);
  if (control.closePrimer === false && selected[0] !== "unansweredClose")
    throw new Error("only the unanswered-close case declares a metadata-only seed");
  checkCursorCancelDeclaration(plan, selected[0], control.cursorCancelLoad);
  checkReapplyDeclaration(plan, selected[0], control.restoreReapply);
  if (
    control.primedCancelGuidance &&
    (selected[0] !== "unconfirmedCancel" ||
      control.cursorCancelLoad !== undefined ||
      plan.peer.kind !== "provider" ||
      plan.endpointId !== "claude-local")
  )
    throw new Error("the primed guidance observation requires a commissioned Claude cancel");
  if (
    control.observeSilentRestorePrompt &&
    (selected[0] !== "savedModeRestart" ||
      control.restart?.phase !== "reopen" ||
      plan.peer.kind !== "provider" ||
      plan.endpointId !== "cursor-local")
  )
    throw new Error("the silence observation requires the reopened Cursor saved-mode case");
  if (plan.host.kind !== "authenticatedProviderDebugHost") checkAutomationContext(plan);
  if (
    control.restart?.phase === "seed" &&
    (dirname(control.restart.record) !== plan.evidence || existsSync(control.restart.record))
  )
    throw new Error("the fresh saved-mode record belongs in seed evidence");
  if (
    control.restart?.phase === "reopen" &&
    sha256File(control.restart.record) !== control.restart.sha256
  )
    throw new Error("the saved-mode record differs from its declared digest");
  checkPrivateSessionControlPaths([
    dirname(plan.serviceDirectory),
    plan.serviceDirectory,
    control.gateDirectory,
  ]);
  if (fixture) {
    const binding = z
      .looseObject({
        kind: z.literal("providerOnlyHostReady"),
        hostPid: z.number().int().positive(),
        serviceDirectory: absolutePath,
        serviceId: z.uuid(),
        serviceEpoch: z.uuid(),
      })
      .parse(JSON.parse(readFileSync(join(control.gateDirectory, "fixture-binding.json"), "utf8")));
    if (
      plan.endpointId !== "claude-local" ||
      binding.hostPid !== plan.host.pid ||
      binding.serviceDirectory !== plan.serviceDirectory ||
      binding.serviceId !== plan.expectedServiceId ||
      binding.serviceEpoch !== plan.expectedServiceEpoch
    )
      throw new Error("scripted mode requires this Host's isolated fixture launch receipt");
  }
}

export function readPrivateBearer(path: string, home = homedir()): string {
  for (const name of [".codex-router", ".codex-router-debug"]) {
    const root = join(home, name);
    if (path === root || path.startsWith(root + sep))
      throw new Error("bearer inside a shared Router home");
  }
  const stat = lstatSync(path);
  if (
    !stat.isFile() ||
    stat.nlink !== 1 ||
    stat.uid !== process.getuid?.() ||
    (stat.mode & 0o7777) !== 0o600 ||
    realpathSync(path) !== path
  )
    throw new Error("expected canonical private bearer file");
  const descriptor = openSync(
    path,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const opened = fstatSync(descriptor);
    if (
      opened.ino !== stat.ino ||
      opened.dev !== stat.dev ||
      opened.mode !== stat.mode ||
      opened.uid !== stat.uid ||
      opened.nlink !== 1
    )
      throw new Error("private bearer changed during admission");
    const token = new TextDecoder("utf-8", { fatal: true }).decode(readFileSync(descriptor)).trim();
    if (!/^[\x21-\x7e]+$/.test(token)) throw new Error("invalid bearer file");
    return token;
  } finally {
    closeSync(descriptor);
  }
}

export const authenticatedContextSchema = z
  .object({
    kind: z.literal("debugHostPrepared"),
    hostPid: z.number().int().positive(),
    runDirectory: absolutePath,
    serviceDirectory: absolutePath,
    workspace: absolutePath,
    routerRoot: absolutePath,
    parentSessionId: z.literal("route-a-parent"),
    parentEndpointId: z.enum(["claude-local", "cursor-local", "antigravity-local"]),
    sessionBearerTokenPath: absolutePath,
  })
  .refine(
    (ctx) =>
      ctx.serviceDirectory === join(ctx.runDirectory, "agent-communication") &&
      ctx.routerRoot === join(ctx.runDirectory, "router-root") &&
      ctx.workspace === join(ctx.runDirectory, "agent-workspace") &&
      dirname(ctx.sessionBearerTokenPath) === join(ctx.routerRoot, "mcp-tokens"),
    "invalid private Host layout",
  );

function checkAutomationContext(plan: ControlPlan): void {
  if (plan.host.kind === "authenticatedProviderDebugHost") {
    if (plan.hostContext === null) throw new Error("missing authenticated Host context");
    const binding = authenticatedContextSchema.parse(
      JSON.parse(readFileSync(plan.hostContext, "utf8")),
    );
    if (
      binding.hostPid !== plan.host.pid ||
      binding.serviceDirectory !== plan.serviceDirectory ||
      binding.workspace !== plan.workingDirectory ||
      binding.sessionBearerTokenPath !== plan.bearerTokenPath ||
      plan.hostContext !== join(binding.runDirectory, "debug-host-context.json") ||
      [plan.actor, plan.approver].some(
        (actor) =>
          actor.kind !== "session" ||
          actor.session.endpoint.serviceId !== plan.expectedServiceId ||
          actor.session.endpoint.endpointId !== binding.parentEndpointId ||
          actor.session.sessionId !== binding.parentSessionId,
      )
    )
      throw new Error("authenticated Host context differs from the plan");
  }
  if (plan.host.kind === "automationDebugHost") {
    if (plan.hostContext === null)
      throw new Error("the automation Host needs its prepared context");
    const prepared = z
      .looseObject({
        kind: z.literal("debugHostPrepared"),
        runDirectory: absolutePath,
        serviceDirectory: absolutePath,
        hostPid: z.number().int().positive(),
      })
      .parse(JSON.parse(readFileSync(plan.hostContext, "utf8")));
    if (
      prepared.hostPid !== plan.host.pid ||
      prepared.serviceDirectory !== plan.serviceDirectory ||
      join(prepared.runDirectory, "agent-communication") !== plan.serviceDirectory
    )
      throw new Error(
        "the automation Host did not publish a private run-local collaboration store",
      );
  }
}

function checkHostAdmissionSmoke(
  plan: ControlPlan,
  control: NonNullable<ControlPlan["sessionControl"]>,
): void {
  if (
    plan.endpointId !== "claude-local" ||
    (plan.host.kind !== "automationDebugHost" &&
      plan.host.kind !== "authenticatedProviderDebugHost") ||
    plan.peer.kind !== "provider" ||
    control.savedMode !== "plan" ||
    control.restore !== "load"
  )
    throw new Error("the admission smoke requires the private Claude Plan route");
}

function checkReapplyDeclaration(
  plan: ControlPlan,
  selected: ControlCase | undefined,
  variant: NonNullable<ControlPlan["sessionControl"]>["restoreReapply"],
): void {
  if (
    variant !== undefined &&
    (selected !== "savedModeRestart" ||
      plan.sessionControl?.restore !== "load" ||
      plan.peer.kind !== "provider" ||
      (variant !== "named" && plan.endpointId !== "claude-local"))
  )
    throw new Error("restore reapply requires the commissioned real saved-mode load");
}

function checkCursorCancelDeclaration(
  plan: ControlPlan,
  selected: ControlCase | undefined,
  variant: NonNullable<ControlPlan["sessionControl"]>["cursorCancelLoad"],
): void {
  if (
    variant !== undefined &&
    (selected !== "unconfirmedCancel" ||
      plan.peer.kind !== "provider" ||
      plan.endpointId !== "cursor-local" ||
      plan.sessionControl?.restore !== "load")
  )
    throw new Error("the lost-session observation requires a real Cursor cancel and load");
}

function checkPrivateSessionControlPaths(paths: readonly string[]): void {
  const uid = process.getuid?.();
  const sharedDebug = join(homedir(), ".codex-router-debug");
  for (const path of paths) {
    const stat = lstatSync(path);
    if (
      realpathSync(path) !== path ||
      !stat.isDirectory() ||
      stat.uid !== uid ||
      (stat.mode & 0o777) !== 0o700
    )
      throw new Error(
        "session control requires canonical owner-private runtime and gate directories",
      );
    if (
      isProductionRouterPath(path, homedir()) ||
      path === sharedDebug ||
      path.startsWith(sharedDebug + sep)
    )
      throw new Error("session control requires a private root outside the shared Router homes");
  }
}

function checkActor(plan: ControlPlan): void {
  for (const identity of [plan.actor, plan.approver]) {
    if (identity.kind !== "human") continue;
    const owner = execFileSync(OWNER_LOOKUP_COMMAND, ["-un"], { encoding: "utf8" }).trim();
    if (owner !== identity.humanId)
      throw new Error("a declared Human is not the owner lookup's identity");
  }
}

function casePromptBudget(plan: ControlPlan, name: ControlCase): number {
  if (name === "hostAdmissionSmoke" && plan.sessionControl?.restart?.phase === "reopen") return 1;
  if (name === "liveQueue" && plan.endpointId === "cursor-local") return 2;
  if (name === "unansweredClose" && plan.sessionControl?.closePrimer === false) return 1;
  if (name === "settingsReload" && plan.sessionControl?.closeAndLoad) return 2;
  if (name === "unconfirmedCancel") {
    const variant = plan.sessionControl?.cursorCancelLoad;
    if (variant === "firstPrompt") return 2;
    if (variant === "afterPrimer" || plan.sessionControl?.primedCancelGuidance) return 4;
  }
  return CASE_EFFECTS[name].prompts;
}

function checkEffectsAndTime(plan: ControlPlan, now: Date): void {
  const needed = plan.cases.reduce(
    (total, name) => ({
      sessions:
        total.sessions +
        ((name === "hostAdmissionSmoke" || name === "settingsReload") &&
        plan.sessionControl?.restart?.phase === "reopen"
          ? 0
          : CASE_EFFECTS[name].sessions),
      prompts:
        total.prompts +
        casePromptBudget(plan, name) +
        (name === "savedModeRestart" && plan.sessionControl?.observeSilentRestorePrompt ? 1 : 0),
    }),
    { sessions: 0, prompts: 0 },
  );
  if (new Set(plan.cases).size !== plan.cases.length) throw new Error("a case is declared twice");
  if (needed.sessions > plan.effects.maxSessions || needed.prompts > plan.effects.maxPrompts)
    throw new Error(
      `the cases need ${needed.sessions} Sessions and ${needed.prompts} prompts, beyond the declared effects`,
    );
  if (Date.parse(plan.deadline) <= now.getTime()) throw new Error("the deadline has passed");
  if (
    plan.holdText === null &&
    (plan.cases.includes("callerLoss") || plan.cases.includes("explicitCancel"))
  )
    throw new Error("callerLoss and explicitCancel need a declared hold text");
  if (plan.cases.includes("wrongRole") && plan.wrongRoleRequester === null)
    throw new Error("wrongRole needs a declared wrong-role requester");
  // A held case needs an actual causal hold, the controlled peer's release gate. A real model
  // is not assumed to obey a prompt that says "hold".
  const held = plan.cases.filter((name) => name === "callerLoss" || name === "explicitCancel");
  if (plan.peer.kind === "provider" && held.length > 0)
    throw new Error(
      `${held.join(" and ")} need an actual causal hold, which a real provider lacks`,
    );
}

function checkInventory(plan: ControlPlan): void {
  const inventory = loadAcpInventory();
  const structural = inventoryDefects(inventory);
  if (structural.length > 0) throw new Error(`inventory: ${structural.join("; ")}`);
  const version = lockedSchemaVersion(
    readFileSync(join(plan.repository, "Cargo.lock"), "utf8"),
    inventory.schemaCrate,
  );
  if (version !== inventory.schemaVersion)
    throw new Error(`Cargo.lock locks ${inventory.schemaCrate} ${version ?? "nothing"}`);
  const source =
    plan.schemaSource ?? registrySource(inventory.schemaCrate, inventory.schemaVersion);
  const v1 = join(source, "src", "v1");
  const locked = [
    ...extractLockedNames(v1),
    ...extractSessionUpdates(readFileSync(join(v1, "client.rs"), "utf8")),
  ];
  const coverage = lockedCoverageDefects(inventory, locked);
  if (coverage.length > 0) throw new Error(`inventory coverage: ${coverage.join("; ")}`);
}

/** The locked crate's source in the local Cargo registry; absent source is a setup gap. */
function registrySource(crate: string, version: string): string {
  const registry = join(process.env["CARGO_HOME"] ?? join(homedir(), ".cargo"), "registry", "src");
  for (const index of existsSync(registry) ? readdirSync(registry) : []) {
    const candidate = join(registry, index, `${crate}-${version}`);
    if (existsSync(candidate)) return candidate;
  }
  throw new Error(
    `${crate} ${version} source is not in the Cargo registry; run cargo fetch --locked first`,
  );
}
