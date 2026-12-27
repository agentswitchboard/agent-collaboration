import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createClientSession } from "./client-runners.ts";
import { DebugHostProcess } from "./host-driver.ts";
import {
  MATRIX_TOOLS,
  harnessEndpointId,
  runClientPostRestartChecks,
  runClientPrimaryJourney,
  runOldCodeProbe,
} from "./journey-steps.ts";
import { runRefusalProbes } from "./refusal-probes.ts";
import { fetchServedToolCatalog, type ServedToolCatalog } from "./schema-validator.ts";
import {
  interactiveChatsPlanSchema,
  type ClientJourneyReport,
  type ClientKind,
  type InteractiveChatsPlan,
  type InteractiveChatsReport,
} from "./types.ts";

const USAGE = [
  "usage: node verification/observations/interactive-chats/run.ts PLAN.json",
  "",
  "Drives real interactive chats (Claude Code, Antigravity, Codex) against an isolated",
  "authenticated-provider-debug-host under /tmp, validates every tool argument against",
  "the host's served tools/list schemas, admits each chat live via --admit-directory,",
  "observes tool calls and results directly from client JSON streams, restarts the Host,",
  "and runs bearerless refusal probes.",
].join("\n");

function resolveClientExecutable(plan: InteractiveChatsPlan, client: ClientKind): string {
  const configured = plan.clientBinaries?.[client];
  if (configured !== undefined) return configured;
  if (client === "claude") return "claude";
  if (client === "antigravity") return "agy";
  return "codex";
}

function collectReportFailures(
  mode: InteractiveChatsPlan["mode"],
  clients: readonly ClientJourneyReport[],
  refusals: readonly InteractiveChatsReport["refusals"][number][],
  allowedNotTried: readonly string[],
): {
  readonly unexpectedNotTried: string[];
  readonly driverFaults: string[];
  readonly failedAdmissions: string[];
  readonly failedCells: string[];
  readonly failedRefusals: string[];
} {
  const allowed = new Set(allowedNotTried);
  const unexpectedNotTried: string[] = [];
  const driverFaults: string[] = [];
  const failedAdmissions: string[] = [];
  const failedCells: string[] = [];
  const failedRefusals: string[] = [];
  const requiredTools: readonly string[] =
    mode === "old-code-probe" ? ["message_address"] : MATRIX_TOOLS;
  for (const report of clients) {
    if (mode === "full" && report.admitResult?.status !== "admitted") {
      failedAdmissions.push(`${report.client}: ${report.admitResult?.status ?? "missing"}`);
    }
    for (const tool of requiredTools) {
      const cell = report.cells[tool];
      const cellId = `${report.client}:${tool}`;
      if (cell === undefined || cell.status === "not-tried") {
        if (!allowed.has(tool) && !allowed.has(cellId)) {
          unexpectedNotTried.push(cellId);
        }
        continue;
      }
      if (cell.status === "driver-fault") {
        driverFaults.push(`${cellId}: ${cell.detail}`);
        continue;
      }
      if (mode !== "full") continue;
      if (tool === "pre_admission_wake_list") {
        if (cell.status !== "refused") {
          failedCells.push(`${cellId}: expected refused, got ${cell.status} (${cell.detail})`);
        }
      } else if (tool === "pre_admission_message_address") {
        if (cell.status !== "worked" && cell.status !== "refused") {
          failedCells.push(`${cellId}: ${cell.status} (${cell.detail})`);
        }
      } else if (cell.status !== "worked") {
        failedCells.push(`${cellId}: ${cell.status} (${cell.detail})`);
      }
    }
  }
  if (mode === "full" || mode === "refusals-only") {
    for (const probe of refusals) {
      if (!probe.passed) {
        failedRefusals.push(`${probe.name}: ${probe.detail}`);
      }
    }
  }
  return { unexpectedNotTried, driverFaults, failedAdmissions, failedCells, failedRefusals };
}

function renderMatrixMarkdown(report: InteractiveChatsReport): string {
  const header = `| Tool / Check | ${report.clients.map((c) => c.client).join(" | ")} |`;
  const sep = `| --- | ${report.clients.map(() => "---").join(" | ")} |`;
  const rows = MATRIX_TOOLS.map((tool) => {
    const cols = report.clients.map((c) => {
      const cell = c.cells[tool];
      if (cell === undefined) return "not tried";
      return cell.evidenceFile === "" ? cell.detail : `${cell.detail} (\`${cell.evidenceFile}\`)`;
    });
    return `| \`${tool}\` | ${cols.join(" | ")} |`;
  });
  const refusalRows = report.refusals.map(
    (r) =>
      `| \`${r.name}\` | ${r.passed ? "passed" : "FAILED"}: ${r.detail} (\`${r.evidenceFile}\`) |`,
  );
  return [
    "# Interactive Chats Verification Matrix",
    "",
    `- Mode: \`${report.mode}\``,
    `- Run directory: \`${report.runDirectory}\``,
    `- Allowed not-tried: ${report.allowedNotTried.length === 0 ? "none" : report.allowedNotTried.join(", ")}`,
    `- Unexpected not-tried: ${report.unexpectedNotTried.length === 0 ? "none" : report.unexpectedNotTried.join(", ")}`,
    `- Driver faults: ${report.driverFaults.length === 0 ? "none" : report.driverFaults.join("; ")}`,
    ...report.clients.map(
      (c) =>
        `- \`${c.client}\`: session \`${c.sessionId ?? "none"}\`, one process all turns: \`${String(c.oneProcessAllTurns)}\``,
    ),
    "",
    header,
    sep,
    ...rows,
    "",
    "## Refusal & Schema Probes",
    "",
    "| Probe | Result |",
    "| --- | --- |",
    ...refusalRows,
    "",
  ].join("\n");
}

async function runClientsBeforeRestart(
  plan: InteractiveChatsPlan,
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
): Promise<ClientJourneyReport[]> {
  const reports: ClientJourneyReport[] = [];
  for (const client of plan.clients) {
    const workDir = join(plan.runDirectory, `work-${client}`);
    const subdir = plan.mode === "old-code-probe" ? `old-${client}` : client;
    const session = createClientSession({
      client,
      executable: resolveClientExecutable(plan, client),
      workDirectory: workDir,
      evidenceDirectory: join(plan.evidenceDirectory, subdir),
      endpoints: host.publication.endpoints,
      turnTimeoutMs: plan.turnTimeoutMs,
    });
    try {
      if (plan.mode === "old-code-probe") {
        reports.push(await runOldCodeProbe(host, catalog, session));
      } else {
        const { report } = await runClientPrimaryJourney(host, catalog, session, workDir);
        reports.push(report);
      }
    } finally {
      await session.close();
    }
  }
  return reports;
}

async function runClientsAfterRestart(
  plan: InteractiveChatsPlan,
  host: DebugHostProcess,
  clientReports: ClientJourneyReport[],
): Promise<ServedToolCatalog> {
  await host.stop();
  const resumedPub = await host.start("resume");
  const resumedCatalog = await fetchServedToolCatalog(resumedPub.endpoints);
  for (let idx = 0; idx < clientReports.length; idx += 1) {
    const current = clientReports[idx];
    if (current === undefined || current.sessionId === null) continue;
    const workDir = join(plan.runDirectory, `work-${current.client}`);
    const mutableCells = { ...current.cells };
    const session = createClientSession({
      client: current.client,
      executable: resolveClientExecutable(plan, current.client),
      workDirectory: workDir,
      evidenceDirectory: join(plan.evidenceDirectory, `${current.client}-post-restart`),
      endpoints: resumedPub.endpoints,
      turnTimeoutMs: plan.turnTimeoutMs,
      resumeSessionId: current.sessionId,
    });
    try {
      const postRestartTurns = await runClientPostRestartChecks(
        resumedPub,
        resumedCatalog,
        session,
        current.sessionId,
        workDir,
        mutableCells,
      );
      clientReports[idx] = { ...current, postRestartTurns, cells: mutableCells };
    } finally {
      await session.close();
    }
  }
  return resumedCatalog;
}

async function executePlan(plan: InteractiveChatsPlan): Promise<InteractiveChatsReport> {
  const deadlineMs = Date.parse(plan.deadline);
  if (Date.now() >= deadlineMs) {
    throw new Error("plan deadline already expired");
  }
  mkdirSync(plan.evidenceDirectory, { recursive: true, mode: 0o700 });
  const host = new DebugHostProcess({
    hostBinary: plan.hostBinary,
    runDirectory: plan.runDirectory,
    evidenceDirectory: join(plan.evidenceDirectory, "host"),
    providerExecutable: plan.providerExecutable,
    providerArguments: plan.providerArguments,
    deadlineMs,
  });

  let clientReports: ClientJourneyReport[] = [];
  let refusals: InteractiveChatsReport["refusals"] = [];
  try {
    const pub = await host.start("fresh");
    let catalog = await fetchServedToolCatalog(pub.endpoints);
    if (plan.mode === "old-code-probe" || plan.mode === "full") {
      clientReports = await runClientsBeforeRestart(plan, host, catalog);
    }
    if (plan.mode === "full") {
      catalog = await runClientsAfterRestart(plan, host, clientReports);
    }
    if (plan.mode === "full" || plan.mode === "refusals-only") {
      const firstAdmitted = clientReports.find((r) => r.sessionId !== null);
      const refChatId = firstAdmitted?.sessionId ?? host.publication.parentSessionId;
      const refEndpointId =
        firstAdmitted !== undefined
          ? harnessEndpointId(firstAdmitted.client)
          : host.publication.parentEndpointId;
      refusals = await runRefusalProbes(
        host,
        catalog,
        refChatId,
        refEndpointId,
        join(plan.runDirectory, "agent-workspace"),
        join(plan.evidenceDirectory, "refusals"),
      );
    }
  } finally {
    await host.stop();
  }

  const { unexpectedNotTried, driverFaults, failedAdmissions, failedCells, failedRefusals } =
    collectReportFailures(plan.mode, clientReports, refusals, plan.allowedNotTried);
  const report: InteractiveChatsReport = {
    mode: plan.mode,
    hostBinary: plan.hostBinary,
    runDirectory: plan.runDirectory,
    evidenceDirectory: plan.evidenceDirectory,
    allowedNotTried: plan.allowedNotTried,
    unexpectedNotTried,
    driverFaults,
    failedAdmissions,
    failedCells,
    failedRefusals,
    clients: clientReports,
    refusals,
  };
  writeFileSync(
    join(plan.evidenceDirectory, "report.json"),
    `${JSON.stringify(report, null, 2)}\n`,
    { mode: 0o600 },
  );
  writeFileSync(join(plan.evidenceDirectory, "matrix.md"), renderMatrixMarkdown(report), {
    mode: 0o600,
  });
  if (
    unexpectedNotTried.length > 0 ||
    driverFaults.length > 0 ||
    failedAdmissions.length > 0 ||
    failedCells.length > 0 ||
    failedRefusals.length > 0
  ) {
    throw new Error(
      `interactive-chats run failed (unexpectedNotTried=[${unexpectedNotTried.join(", ")}], driverFaults=[${driverFaults.join("; ")}], failedAdmissions=[${failedAdmissions.join("; ")}], failedCells=[${failedCells.join("; ")}], failedRefusals=[${failedRefusals.join("; ")}])`,
    );
  }
  return report;
}

async function main(): Promise<void> {
  const arg = process.argv[2];
  if (arg === undefined || arg === "--help" || arg === "-h") {
    process.stdout.write(`${USAGE}\n`);
    return;
  }
  const plan = interactiveChatsPlanSchema.parse(JSON.parse(readFileSync(arg, "utf8")));
  await executePlan(plan);
}

await main();
