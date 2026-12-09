// Supporting readback for one Codex ACP TUI journey step (J1 skills, J2 commands,
// J3 history): binds the committed build and owning Host, retains raw native and
// public responses in the plan fresh evidence directory, and checks each declared
// C1-C3/U4 outcome.
// Usage: node verification/observations/providers/acp/acp-journey-observation.ts PLAN.json. See --help.
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { decode, decodeAuthoredJson } from "../../../exact-json.ts";
import { prettyEvidenceJson, evidenceJson } from "../../../evidence-json.ts";
import {
  hostManifestSchema,
  observedObject,
  readObservedJson,
  type JsonObject,
} from "../../shared/evidence-models.ts";
import { normalBuildManifestSchema } from "./acp-metadata-models.ts";
import { qualifyMetadataSource, saveRaw } from "./acp-metadata-observation.ts";
import {
  historyDigest,
  readManagedInventory,
  requireHistoryBefore,
} from "../claude/claude-route-isolation.ts";
import { UnixWebSocketObserver } from "./unix-websocket-observer.ts";
import {
  INFORMATION_REFUSALS,
  informationRequestParams,
  journeyObservationPlanSchema,
  nativeErrorEnvelopeSchema,
  nativeModelListSchema,
  nativeSkillsListSchema,
  nativeThreadSchema,
  providerJourneyEventsSchema,
  sessionInspectOutputSchema,
  type ActiveJourneyReadback,
  type InformationReadback,
  type InformationRefusal,
  type ClaudeRouteReadback,
  type JourneyCheckResult,
  type JourneyObservationPlan,
  type ModelReadback,
  type NativeModelList,
  type NativeSkillsList,
  type ProviderSettingsCatalog,
  type NativeThread,
  type ProviderJourneyEvents,
  type ProviderToolItem,
} from "./acp-journey-models.ts";
import { checkActiveJourney, checkIdleJourney, nativeThreadAlias } from "./acp-journey-oracle.ts";
import { claudeRouteBaselineSchema, readClaudeRouteWindow } from "../claude/claude-route-window.ts";

interface NativeReadback {
  readonly unboundSkills: NativeSkillsList;
  readonly boundSkills: NativeSkillsList;
  readonly threadRead: NativeThread;
  readonly threadResume: NativeThread;
  readonly resumedModel: string;
  // Native model reads, only when the plan checks the model catalogue.
  readonly nativeModels: {
    readonly unbound: NativeModelList;
    readonly bound: NativeModelList;
    readonly resumedEffort: string | null;
  } | null;
  // Refused information requests, only when the plan checks one.
  readonly information: InformationReadback | null;
}

/** One native request/response exchange on a fresh connection, with every raw response retained. */
class NativeExchange {
  private readonly plan: JourneyObservationPlan;
  private readonly threadId: string;
  private readonly client: UnixWebSocketObserver;
  private nextId = 1n;
  constructor(plan: JourneyObservationPlan, threadId: string) {
    this.plan = plan;
    this.threadId = threadId;
    this.client = new UnixWebSocketObserver(
      join(plan.service_directory, "router-sessions", `${plan.endpoint_id}.sock`),
    );
  }
  async open(): Promise<void> {
    await this.client.opened();
    await this.call("initialize", { clientInfo: { name: "journey-verifier", version: "1" } });
  }
  /** Sends one request and returns the response correlated by its ID, retaining the raw frame. */
  private async exchange(
    method: string,
    params: Record<string, unknown>,
  ): Promise<{ readonly id: bigint; readonly response: JsonObject }> {
    const id = this.nextId;
    this.nextId += 1n;
    await this.client.send(evidenceJson({ id, method, params }));
    let raw: string;
    let response;
    for (;;) {
      raw = await this.client.receive();
      response = readObservedJson(raw);
      if (response.id === id) break;
    }
    saveRaw(join(this.plan.evidence, `app-server-${id}.json`), raw);
    return { id, response };
  }
  async call(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>> {
    const { response } = await this.exchange(method, params);
    if (Object.hasOwn(response, "error"))
      throw new Error(`${method} failed; raw response retained`);
    return observedObject(response.result);
  }
  /** One request the endpoint must refuse: its well-formed error, never a result. */
  async refused(
    method: string,
    params: Record<string, unknown>,
  ): Promise<{ readonly id: bigint; readonly error: InformationRefusal["error"] }> {
    const { id, response } = await this.exchange(method, params);
    if (Object.hasOwn(response, "result") && !Object.hasOwn(response, "error"))
      throw new Error(`${method} succeeded where a refusal was expected; raw response retained`);
    const envelope = nativeErrorEnvelopeSchema.safeParse(response);
    if (!envelope.success)
      throw new Error(`${method} refusal envelope is malformed; raw response retained`);
    return { id, error: envelope.data.error };
  }
  async readThread(): Promise<NativeThread> {
    return this.thread(
      await this.call("thread/read", { threadId: this.threadId, includeTurns: true }),
    );
  }
  thread(result: Record<string, unknown>): NativeThread {
    const view = nativeThreadSchema.parse(observedObject(result.thread));
    if (view.id !== this.threadId) throw new Error("app-server returned the wrong thread");
    if (view.cwd !== this.plan.cwd)
      throw new Error("thread cwd differs from the declared Session cwd; raw response retained");
    return view;
  }
  async close(): Promise<void> {
    await this.client.close();
  }
}

/**
 * Each declared information command's native request, once and in plan order, on this already
 * bound connection, then one supported thread/read on the same connection. No request is retried.
 */
async function readInformationRefusals(
  native: NativeExchange,
  plan: JourneyObservationPlan,
  threadId: string,
): Promise<InformationReadback | null> {
  const commands = plan.checks.flatMap((check) =>
    check.kind === "information-refused" ? [check.command] : [],
  );
  if (commands.length === 0) return null;
  const refusals = await commands.reduce<Promise<InformationRefusal[]>>(
    async (previous, command) => {
      const sent = await previous;
      const { method } = INFORMATION_REFUSALS[command];
      const params = informationRequestParams(command, { cwd: plan.cwd, threadId });
      const { id, error } = await native.refused(method, params);
      return [...sent, { command, requestId: id, method, params, error }];
    },
    Promise.resolve([]),
  );
  return { refusals, threadAfter: await native.readThread() };
}

/**
 * idle-bind: read the thread, refuse unless it is idle, then list skills before and after this
 * connection's own resume binds the cwd. The resume has lifecycle effects, so it never runs while
 * a turn is active. Declared information refusals follow on the same bound connection.
 */
export async function readNativeJourney(
  plan: JourneyObservationPlan,
  threadId: string,
): Promise<NativeReadback> {
  const native = new NativeExchange(plan, threadId);
  try {
    await native.open();
    const threadRead = await native.readThread();
    if (threadRead.status.type !== "idle")
      throw new Error(`thread is ${threadRead.status.type}, not idle; refusing to resume it`);
    const unboundSkills = nativeSkillsListSchema.parse(
      await native.call("skills/list", { cwds: [plan.cwd] }),
    );
    // Codex sends model/list with includeHidden (app_server_session.rs:698-735).
    const readsModels = plan.checks.some((check) => check.kind === "model-catalogue");
    const unboundModels = readsModels
      ? nativeModelListSchema.parse(await native.call("model/list", { includeHidden: true }))
      : null;
    const resumed = await native.call("thread/resume", {
      threadId,
      cwd: plan.cwd,
      excludeTurns: false,
    });
    if (typeof resumed.model !== "string")
      throw new Error("thread/resume lacks an effective model");
    const boundSkills = nativeSkillsListSchema.parse(
      await native.call("skills/list", { cwds: [plan.cwd] }),
    );
    let nativeModels: NativeReadback["nativeModels"] = null;
    if (unboundModels !== null) {
      const effort = resumed.reasoningEffort;
      if (effort !== null && typeof effort !== "string")
        throw new Error("thread/resume reasoningEffort is neither a value nor null");
      nativeModels = {
        unbound: unboundModels,
        bound: nativeModelListSchema.parse(
          await native.call("model/list", { includeHidden: true }),
        ),
        resumedEffort: effort,
      };
    }
    const information = await readInformationRefusals(native, plan, threadId);
    return {
      unboundSkills,
      threadRead,
      threadResume: native.thread(resumed),
      resumedModel: resumed.model,
      boundSkills,
      nativeModels,
      information,
    };
  } finally {
    await native.close();
  }
}

/** active-read-only: initialize and read history only; no resume, no skills/list, no binding. */
export async function readActiveJourney(
  plan: JourneyObservationPlan,
  threadId: string,
): Promise<ActiveJourneyReadback> {
  const native = new NativeExchange(plan, threadId);
  try {
    await native.open();
    return { threadRead: await native.readThread() };
  } finally {
    await native.close();
  }
}

/** Latest provider item per ID, split into agent prose and typed tool items. */
export function providerJourneyItems(observation: ProviderJourneyEvents): {
  readonly agentTexts: string[];
  readonly toolItems: ProviderToolItem[];
} {
  if (observation.endReason !== "deadlineReached")
    throw new Error("observation incomplete: page, reset or disconnect needs reconciliation");
  const latest = new Map<
    string,
    NonNullable<ProviderJourneyEvents["events"][number]["event"]["item"]>
  >();
  for (const { event } of observation.events)
    if ((event.kind === "itemStarted" || event.kind === "itemUpdated") && event.item !== null)
      latest.set(event.item.itemId, event.item);
  const items = [...latest.values()];
  return {
    agentTexts: items.flatMap((item) =>
      item.kind.kind === "agentMessage" && item.text !== null ? [item.text] : [],
    ),
    toolItems: items.flatMap((item) =>
      item.kind.kind === "toolCall"
        ? [
            {
              itemId: item.itemId,
              toolKind: item.kind.toolKind ?? "",
              status: item.kind.status ?? "",
            },
          ]
        : [],
    ),
  };
}

function observeProviderEvents(
  plan: JourneyObservationPlan,
  serviceId: string,
): ProviderJourneyEvents {
  const completed = spawnSync(
    plan.collaboration_cli,
    [
      "events",
      "observe",
      "--endpoint",
      plan.endpoint_id,
      "--session",
      plan.session_id,
      "--attach",
      "--timeout-seconds",
      "2",
      "--max-events",
      "4096",
      "--max-bytes",
      "1048576",
      "--service-directory",
      plan.service_directory,
    ],
    { encoding: "utf8", timeout: 20_000 },
  );
  if (completed.error !== undefined) throw completed.error;
  saveRaw(join(plan.evidence, "provider-observation.json"), completed.stdout);
  saveRaw(join(plan.evidence, "provider-observation.stderr"), completed.stderr);
  if (completed.status !== 0)
    throw new Error("public provider observation failed; raw response retained");
  const observation = providerJourneyEventsSchema.parse(decode(completed.stdout));
  if (
    observation.target.sessionId !== plan.session_id ||
    observation.target.endpoint.endpointId !== plan.endpoint_id ||
    observation.target.endpoint.serviceId !== serviceId
  )
    throw new Error("public observation returned a different Session");
  return observation;
}

/** The provider Session's own settings catalogue from the last JSON line of public session inspect. */
export function parseSessionInspectOutput(
  stdout: string,
  target: { readonly serviceId: string; readonly endpointId: string; readonly sessionId: string },
): ProviderSettingsCatalog {
  const last = stdout
    .split("\n")
    .filter((line) => line.trim().length > 0)
    .at(-1);
  if (last === undefined) throw new Error("session inspect printed nothing");
  const output = sessionInspectOutputSchema.parse(decode(last));
  const record = observedObject(output.result.record);
  const addressed = observedObject(record.target);
  const endpoint = observedObject(addressed.endpoint);
  if (
    addressed.sessionId !== target.sessionId ||
    endpoint.endpointId !== target.endpointId ||
    endpoint.serviceId !== target.serviceId
  )
    throw new Error("session inspect returned a different Session");
  return output.result.record.settingsCatalog;
}

function readProviderSettingsCatalog(
  plan: JourneyObservationPlan,
  serviceId: string,
): ProviderSettingsCatalog {
  const target = {
    endpoint: { serviceId, endpointId: plan.endpoint_id },
    sessionId: plan.session_id,
  };
  const completed = spawnSync(
    plan.collaboration_cli,
    [
      "session",
      "inspect",
      "--to",
      JSON.stringify(target),
      "--service-directory",
      plan.service_directory,
      "--json",
    ],
    { encoding: "utf8", timeout: 20_000 },
  );
  if (completed.error !== undefined) throw completed.error;
  saveRaw(join(plan.evidence, "session-inspect.json"), completed.stdout);
  saveRaw(join(plan.evidence, "session-inspect.stderr"), completed.stderr);
  if (completed.status !== 0)
    throw new Error("public session inspect failed; raw response retained");
  return parseSessionInspectOutput(completed.stdout, {
    serviceId,
    endpointId: plan.endpoint_id,
    sessionId: plan.session_id,
  });
}

/** Joins the native model reads with the provider's catalogue, or none when no check needs them. */
function modelReadback(
  plan: JourneyObservationPlan,
  serviceId: string,
  native: NativeReadback,
): ModelReadback | null {
  if (native.nativeModels === null) return null;
  return {
    unboundModels: native.nativeModels.unbound,
    boundModels: native.nativeModels.bound,
    providerCatalog: readProviderSettingsCatalog(plan, serviceId),
    resumedEffort: native.nativeModels.resumedEffort,
  };
}

/**
 * The Claude route window, read once after this plan's own same-session reply readback. The
 * runner's baseline must name this plan's Host, service, raw Session and native alias. Only the
 * categorical summary and the baseline record are retained, never raw audit rows.
 */
export function readPlanClaudeRoute(plan: JourneyObservationPlan): ClaudeRouteReadback | null {
  const check = plan.checks.find((candidate) => candidate.kind === "claude-route");
  if (check === undefined) return null;
  const baseline = claudeRouteBaselineSchema.parse(
    JSON.parse(readFileSync(check.baseline, "utf8")),
  );
  if (
    baseline.host_pid !== plan.host_pid ||
    baseline.service_directory !== plan.service_directory ||
    baseline.provider_session_id !== plan.session_id ||
    baseline.native_thread_id !== plan.native_thread_id
  )
    throw new Error("the route baseline was recorded for another Host or Session");
  // The same normal-build collaboration CLI the runner bound, and this plan's own CLI.
  const built = normalBuildManifestSchema.parse(decode(readFileSync(plan.build_manifest, "utf8")))
    .binaries["agent-collaboration"];
  if (
    plan.collaboration_cli !== baseline.collaboration_cli.path ||
    built?.path !== baseline.collaboration_cli.path ||
    built.sha256 !== baseline.collaboration_cli.sha256
  )
    throw new Error("the route reads use another collaboration CLI than the normal build");
  saveRaw(
    join(plan.evidence, "claude-route-baseline.json"),
    prettyEvidenceJson(baseline, false, false),
  );
  const historyBefore = retainedThreadRead(check.before_thread_read);
  requireHistoryBefore(historyBefore, plan.native_thread_id, plan.cwd);
  const window = readClaudeRouteWindow(baseline, {
    hostRunDirectory: baseline.host_run_directory,
    hostPid: plan.host_pid,
    serviceDirectory: plan.service_directory,
    serviceId: baseline.service_id,
    serviceEpoch: baseline.service_epoch,
    collaborationCli: baseline.collaboration_cli,
    maxPrefixBytes: baseline.max_prefix_bytes,
    maxSegmentBytes: baseline.max_segment_bytes,
  });
  // Close the inventory after fixing the audit segment's end, so another managed Session
  // cannot add a row between the last inventory observation and that segment's open-time size.
  const inventoryAfter = readManagedInventory({
    collaborationCli: baseline.collaboration_cli,
    serviceDirectory: plan.service_directory,
    serviceId: baseline.service_id,
    serviceEpoch: baseline.service_epoch,
    sessionId: plan.session_id,
  });
  const route = {
    serviceId: baseline.service_id,
    window,
    inventoryBefore: baseline.inventory_before,
    inventoryAfter,
    historyBefore,
  };
  saveRaw(
    join(plan.evidence, "claude-route-window.json"),
    prettyEvidenceJson(
      {
        window,
        inventory_before: route.inventoryBefore,
        inventory_after: inventoryAfter,
        prior_turns: historyBefore.turns.length,
        history_before_sha256: historyDigest(historyBefore),
      },
      false,
      false,
    ),
  );
  return route;
}

/** A thread/read response an earlier run retained, as the before-state of a refused command. */
export function retainedThreadRead(path: string): NativeThread {
  const response = readObservedJson(readFileSync(path));
  return nativeThreadSchema.parse(observedObject(observedObject(response.result).thread));
}

/**
 * The native thread this observation reads. Public events address the raw provider Session; the
 * native face addresses its alias, so the declared native thread ID must be exactly that alias.
 */
export function observedThreadId(plan: JourneyObservationPlan, serviceId: string): string {
  const alias = nativeThreadAlias(serviceId, plan.endpoint_id, plan.session_id);
  if (alias !== plan.native_thread_id)
    throw new Error("declared native thread ID is not the alias of this provider Session");
  return alias;
}

export async function runJourneyObservation(
  plan: JourneyObservationPlan,
): Promise<JourneyCheckResult[]> {
  qualifyMetadataSource(plan);
  mkdirSync(plan.evidence, { mode: 0o700 });
  saveRaw(join(plan.evidence, "binding.json"), prettyEvidenceJson(plan, false, false));
  saveRaw(join(plan.evidence, "build-manifest.json"), readFileSync(plan.build_manifest, "utf8"));
  const { serviceId } = hostManifestSchema.parse(
    decode(readFileSync(join(plan.service_directory, "service.json"), "utf8")),
  );
  const threadId = observedThreadId(plan, serviceId);
  const provider = providerJourneyItems(observeProviderEvents(plan, serviceId));
  let results: JourneyCheckResult[];
  if (plan.mode === "active-read-only")
    results = checkActiveJourney(await readActiveJourney(plan, threadId), plan.checks);
  else {
    const native = await readNativeJourney(plan, threadId);
    // After the reply readback has completed, never before.
    const claudeRoute = readPlanClaudeRoute(plan);
    results = checkIdleJourney(
      {
        unboundSkills: native.unboundSkills,
        boundSkills: native.boundSkills,
        threadRead: native.threadRead,
        threadResume: native.threadResume,
        resumedModel: native.resumedModel,
        models: modelReadback(plan, serviceId, native),
        information: native.information,
        claudeRoute,
        providerAgentTexts: provider.agentTexts,
        providerToolItems: provider.toolItems,
      },
      { endpointId: plan.endpoint_id, sessionId: plan.session_id, cwd: plan.cwd },
      plan.checks,
      retainedThreadRead,
    );
  }
  saveRaw(join(plan.evidence, "result.json"), prettyEvidenceJson(results, false, false));
  return results;
}

/** The author-written plan file the CLI is given, validated before any socket is touched. */
export function readJourneyObservationPlan(path: string): JourneyObservationPlan {
  return journeyObservationPlanSchema.parse(decodeAuthoredJson(readFileSync(path, "utf8")));
}

export async function main(): Promise<void> {
  if (process.argv.slice(2).some((argument) => argument === "--help" || argument === "-h")) {
    console.log(
      "usage: acp-journey-observation.ts PLAN.json\n" +
        "Supporting readback for one Codex ACP TUI journey step (J1 skills, J2 commands, J3 history).\n" +
        "Binds the committed build and owning Host, retains raw native and public responses in\n" +
        "the plan's fresh evidence directory, and checks each declared C1-C3/U4 outcome.",
    );
    return;
  }
  const path = process.argv[2];
  if (process.argv.length !== 3 || path === undefined)
    throw new Error("usage: acp-journey-observation.ts PLAN.json");
  const plan = readJourneyObservationPlan(path);
  console.log(prettyEvidenceJson(await runJourneyObservation(plan), false, false));
}

if (import.meta.main)
  main().catch((error: unknown): void => {
    console.error(error);
    process.exitCode = 1;
  });
