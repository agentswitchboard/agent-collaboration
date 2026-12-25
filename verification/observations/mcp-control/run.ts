// Entry point: `node verification/observations/mcp-control/run.ts PLAN.json [--check]`.
// --check validates the declared target and apparatus and contacts nothing (control-plan.ts).
// Without it, the run speaks only ordinary MCP to the declared Host: initialize, tools/list and
// the declared cases. It exits 0 only when every case passes; the first case that does not stops
// all later mutating input, and its IDs and known targets stay in the evidence.
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { decodeAuthoredJson, encode } from "../../exact-json.ts";
import { loadAcpInventory, toolCoverageDefects } from "./inventory/acp-inventory.ts";
import {
  checkControlPlan,
  readPrivateBearer,
  controlPlanSchema,
  type ControlCase,
  type ControlPlan,
} from "./admission/control-plan.ts";
import {
  callerLossCase,
  casePassed,
  explicitCancelCase,
  lifecycleCase,
  type CaseInputs,
  type CaseResult,
} from "./journeys/journey-cases.ts";
import {
  loadResumeCase,
  staleCancelCase,
  wrongRoleCase,
} from "./journeys/journey-control-cases.ts";
import {
  continuationReloadCase,
  continuationRetainCase,
} from "./journeys/journey-continuation-cases.ts";
import { openEvidence, record, type JourneyContext } from "./journeys/journey-steps.ts";
import { ProviderStoreReadback } from "./evidence/role-readback.ts";
import { StreamingMcpClient } from "./transport/streaming-mcp-client.ts";
import { z } from "zod";
import { savedModeRestartCase } from "./journeys/saved-mode-restart.ts";
import { hostAdmissionSmokeCase } from "./journeys/host-admission-smoke.ts";
import { unansweredReopenCase } from "./journeys/unanswered-reopen.ts";
import { unansweredCloseCase } from "./journeys/unanswered-close.ts";
import { cancelRestartCase, unconfirmedCancelCase } from "./journeys/unconfirmed-cancel.ts";
import { cancelQueuedCase, refusedSteerCase } from "./journeys/held-turn-controls.ts";
import { concurrentSteerCase, idleSteerCase } from "./journeys/concurrent-steer.ts";
import { routerMcpReachCase } from "./journeys/router-mcp-reach.ts";
import { settingsReloadCase } from "./journeys/settings-reload.ts";
import {
  liveQueueCase,
  liveSteerCase,
  liveOtherSessionCase,
  liveQueueCloseCase,
} from "./journeys/live-admission-placement.ts";

const CASES: Readonly<Record<ControlCase, (inputs: CaseInputs) => Promise<CaseResult>>> = {
  lifecycle: lifecycleCase,
  callerLoss: callerLossCase,
  explicitCancel: explicitCancelCase,
  staleCancel: staleCancelCase,
  wrongRole: wrongRoleCase,
  loadResume: loadResumeCase,
  continuationRetain: continuationRetainCase,
  continuationReload: continuationReloadCase,
  savedModeRestart: savedModeRestartCase,
  hostAdmissionSmoke: hostAdmissionSmokeCase,
  unansweredReopen: unansweredReopenCase,
  unansweredClose: unansweredCloseCase,
  unconfirmedCancel: unconfirmedCancelCase,
  cancelRestart: cancelRestartCase,
  cancelQueued: cancelQueuedCase,
  refusedSteer: refusedSteerCase,
  liveQueue: liveQueueCase,
  liveSteer: liveSteerCase,
  liveOtherSession: liveOtherSessionCase,
  liveQueueClose: liveQueueCloseCase,
  settingsReload: settingsReloadCase,
  concurrentSteer: concurrentSteerCase,
  idleSteer: idleSteerCase,
  routerMcpReach: routerMcpReachCase,
};

async function discover(context: JourneyContext, plan: ControlPlan): Promise<readonly string[]> {
  const initialized = await context.client.initialize(15_000);
  record(context, { step: "initialize", outcome: initialized });
  if (initialized.kind !== "answered") throw new Error(`MCP initialize was ${initialized.kind}`);
  const listed = await context.client.listTools(15_000);
  record(context, { step: "tools/list", outcome: listed });
  if (listed.kind !== "answered") throw new Error(`tools/list was ${listed.kind}`);
  const names = z
    .object({ tools: z.array(z.looseObject({ name: z.string() })) })
    .parse(listed.value)
    .tools.map((tool) => tool.name);
  const missing =
    plan.sessionControl === undefined
      ? toolCoverageDefects(loadAcpInventory(), names)
      : sessionControlTools(plan).filter((name) => !names.includes(name));
  if (missing.length > 0) throw new Error(`inventory: ${missing.join("; ")}`);
  return names;
}

function sessionControlTools(plan: ControlPlan): string[] {
  const common = [
    "conversation_create",
    "conversation_prompt",
    "conversation_operation_wait",
    "conversation_operation_show",
    "provider_session_inspect",
  ];
  if (plan.cases.includes("hostAdmissionSmoke")) {
    return plan.sessionControl?.restart?.phase === "seed"
      ? [...common, "events_observe", "conversation_cancel", "conversation_close"]
      : [...common, "conversation_load"];
  }
  if (
    plan.cases.includes("liveQueue") ||
    plan.cases.includes("liveSteer") ||
    plan.cases.includes("liveOtherSession")
  )
    return common;
  if (plan.cases.includes("liveQueueClose") || plan.cases.includes("idleSteer"))
    return [...common, "conversation_close"];
  if (plan.cases.includes("settingsReload"))
    return plan.sessionControl?.restart?.phase === "seed"
      ? common
      : [
          ...common,
          "conversation_load",
          ...(plan.sessionControl?.closeAndLoad ? ["conversation_close"] : []),
        ];
  if (plan.cases.includes("cancelQueued"))
    return [...common, "events_observe", "conversation_cancel"];
  if (
    plan.cases.includes("refusedSteer") ||
    plan.cases.includes("concurrentSteer") ||
    plan.cases.includes("routerMcpReach")
  )
    return [...common, "events_observe"];
  if (plan.cases.includes("unconfirmedCancel") || plan.cases.includes("cancelRestart"))
    return [
      ...common,
      "events_observe",
      "conversation_cancel",
      "conversation_close",
      "conversation_operation_reconcile",
      "conversation_" + plan.sessionControl?.restore,
    ];
  if (plan.sessionControl?.observeSilentRestorePrompt)
    common.push("events_observe", "conversation_cancel");
  const restore = "conversation_" + plan.sessionControl?.restore;
  return [
    ...common,
    restore,
    ...(plan.cases.includes("savedModeRestart") ? [] : ["conversation_close"]),
  ];
}

/** Runs the declared cases in order and stops all later input after the first that does not pass. */
export async function runCases(
  plan: ControlPlan,
  context: JourneyContext,
  store: ProviderStoreReadback,
): Promise<CaseResult[]> {
  const results: CaseResult[] = [];
  for (const [index, name] of plan.cases.entries()) {
    const inputs: CaseInputs = {
      context,
      plan,
      store,
      promptText: plan.promptText,
      holdText: plan.holdText ?? "",
      knownTargets: [],
    };
    let result: CaseResult;
    try {
      result = await CASES[name](inputs);
    } catch (error) {
      // A case that cannot reach its deciding observation is a finding, never retried. The
      // Session its validated create returned stays named, so its owner can find it.
      result = {
        name,
        target: inputs.knownTargets.at(-1) ?? null,
        verdict: { kind: "failed", reason: String(error) },
      };
    }
    results.push(result);
    record(context, { step: `verdict-${name}`, result });
    if (!casePassed(result.verdict)) {
      // An unconfirmed or failed case may leave admitted work or a held turn behind, so no later
      // case sends mutating input. Its operation IDs and target stay in exchanges.jsonl.
      record(context, { step: "stopped", after: name, notRun: plan.cases.slice(index + 1) });
      break;
    }
  }
  return results;
}

async function main(): Promise<number> {
  const [planPath, flag] = process.argv.slice(2);
  const usage = "usage: run.ts PLAN.json [--check]\n";
  if (planPath === "--help" || planPath === "-h") {
    process.stdout.write(usage);
    return 0;
  }
  if (planPath === undefined || (flag !== undefined && flag !== "--check")) {
    process.stderr.write(usage);
    return 2;
  }
  const plan = controlPlanSchema.parse(decodeAuthoredJson(readFileSync(planPath, "utf8")));
  const target = checkControlPlan(plan, new Date());
  if (flag === "--check") {
    process.stdout.write(
      `${encode({ checked: true, mcpEndpoint: target.mcpEndpoint, cases: plan.cases })}\n`,
    );
    return 0;
  }
  openEvidence(plan.evidence);
  const context: JourneyContext = {
    client: new StreamingMcpClient(
      target.mcpEndpoint,
      plan.bearerTokenPath === undefined ? undefined : readPrivateBearer(plan.bearerTokenPath),
    ),
    evidence: plan.evidence,
    deadline: Date.parse(plan.deadline),
  };
  const store = new ProviderStoreReadback(target.providerStore);
  try {
    await discover(context, plan);
    const results = await runCases(plan, context, store);
    const summary = {
      results,
      notRun: plan.cases.slice(results.length),
      knownTargets: results.flatMap((result) => (result.target === null ? [] : [result.target])),
      nonTerminalOperations: store.nonTerminalCount(),
    };
    writeFileSync(join(plan.evidence, "verdicts.json"), `${encode(summary)}\n`, {
      flag: "wx",
      mode: 0o600,
    });
    process.stdout.write(`${encode(summary)}\n`);
    const allPassed =
      summary.notRun.length === 0 && results.every((result) => casePassed(result.verdict));
    return allPassed && summary.nonTerminalOperations === 0 ? 0 : 1;
  } finally {
    store.close();
  }
}

if (import.meta.main) process.exitCode = await main();
