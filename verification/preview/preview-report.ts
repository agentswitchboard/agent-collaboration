import { writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  previewReportSchema,
  walkReportSchema,
  type Addresses,
  type Checkout,
  type PreviewReport,
  type PreviewState,
  type PreviewRow,
  type ReadyState,
  type TeardownReceipt,
  type WalkReport,
  type WalkRow,
} from "./preview-schemas.ts";
import { missingRequiredChecks, notTestedSummary } from "./preview-required.ts";
import { renderTeardown } from "./preview-down.ts";

/** The first walk through the app, in the order the Advisor asked for. */
export const walkSteps = [
  "start until the chats are listed",
  "a new chat with Claude: one prompt, the answer read on screen",
  "a new chat with Antigravity",
  "a new chat with Codex",
  "switch to another chat and back",
  "a small picture and one of about 3 MB",
  "an approval: allow one, refuse one, and see whether the command ran",
  "a question with two text fields, both filled in",
  "the Router restarts in the middle of an answer",
] as const;

/** A walk that nobody made is reported step by step, so no step can go missing. */
export function walkNotRun(because: string): WalkReport {
  return walkReportSchema.parse({
    startToChatListSeconds: null,
    chatSwitchRoundtripSeconds: null,
    rows: walkSteps.map((title, index) => ({
      step: index + 1,
      title,
      status: "notRun",
      observed: because,
    })),
  });
}

/** Steps that a walk left out become `notRun` rows. */
export function completeWalk(walk: WalkReport): WalkReport {
  const missing = walkNotRun("the walk did not report this step").rows.filter(
    (step) => !walk.rows.some((row) => row.step === step.step),
  );
  return {
    ...walk,
    rows: [...walk.rows, ...missing].toSorted((one, other) => one.step - other.step),
  };
}

export interface ReportInput {
  readonly state: ReadyState;
  readonly requiredChecks?: readonly string[];
  readonly rows: readonly PreviewRow[];
  readonly walk: WalkReport;
  readonly createdAt: string;
  readonly teardown?: TeardownReceipt;
}

function rowName(row: PreviewRow | WalkRow): string {
  return "step" in row
    ? `app ${row.step}: ${row.title}`
    : `${row.feature} / ${row.subject}: ${row.check}`;
}

/** Only private restart state needs the path to the proxy token. */
export function reportedAddresses(addresses: Addresses): Addresses {
  const result = structuredClone(addresses);
  for (const mac of result.macs) delete mac.codexProxy;
  return result;
}

export function reportedState(state: PreviewState): PreviewState {
  return state.phase === "ready"
    ? { ...state, addresses: reportedAddresses(state.addresses) }
    : state;
}

export function buildReport(input: ReportInput): PreviewReport {
  const { state } = input;
  const duration = (name: string): number | null => {
    const row = input.rows.find((item) => item.check === name);
    if (!row || !("durationMs" in row) || row.durationMs === undefined) return null;
    return row.durationMs / 1000;
  };
  const started = Date.parse(state.startedAt);
  const walk = completeWalk(input.walk);
  const all = [...input.rows, ...walk.rows];
  const count = (status: PreviewRow["status"]): number =>
    all.filter((row) => row.status === status).length;
  return previewReportSchema.parse({
    schemaVersion: 1,
    commits: state.checkouts,
    missingRequired: missingRequiredChecks(
      { rows: [...input.rows], walk: walk.rows },
      input.requiredChecks ?? [],
    ),
    counts: { passed: count("passed"), failed: count("failed"), notRun: count("notRun") },
    failedRows: all
      .filter((row) => row.status === "failed")
      .map((row) => ({
        row: rowName(row),
        observed: row.observed,
        ...("lastScreen" in row && row.lastScreen !== undefined
          ? { lastScreen: row.lastScreen }
          : {}),
      })),
    times: {
      up_s: (Date.parse(state.readyAt) - started) / 1000,
      total_s: (Date.parse(input.createdAt) - started) / 1000,
      claude_prompt_s: duration("claude-live-prompt"),
      antigravity_prompt_s: duration("antigravity-live-prompt"),
      start_to_chat_list_s: walk.startToChatListSeconds,
      chat_switch_roundtrip_s: walk.chatSwitchRoundtripSeconds,
    },
    createdAt: input.createdAt,
    addresses: reportedAddresses(state.addresses),
    isolation: state.isolation,
    rows: input.rows,
    walk: walk.rows,
    ...(input.teardown === undefined ? {} : { teardown: input.teardown }),
  });
}

/** Every check that ran passed, at least one did, and production was not touched. */
export function reportSucceeded(report: PreviewReport): boolean {
  return (
    report.missingRequired.length === 0 &&
    report.counts.failed === 0 &&
    report.counts.passed > 0 &&
    report.isolation.connectionsToProduction.length === 0 &&
    (report.teardown === undefined ||
      (report.teardown.productionUnchanged && report.teardown.stateRemoved))
  );
}

function commitLine(name: string, checkout: Checkout | undefined): string {
  if (checkout === undefined) return `- ${name}: not part of this run`;
  const marks = [
    ...(checkout.dirty ? ["uncommitted changes"] : []),
    ...(checkout.note === undefined ? [] : [checkout.note]),
  ];
  return `- ${name}: \`${checkout.commit}\`${marks.length > 0 ? ` (**${marks.join("; ")}**)` : ""}`;
}

function seconds(value: number | null): string {
  return value === null ? "not measured" : `${value.toFixed(1)} s`;
}

function cell(text: string): string {
  return text.replaceAll(/\s+/gu, " ").replaceAll("|", "\\|").trim();
}

function table(rows: readonly (PreviewRow | WalkRow)[]): string[] {
  if (rows.length === 0) return ["None."];
  return [
    "| Check | Result | Observed |",
    "| --- | --- | --- |",
    ...rows.map((row) => `| ${cell(rowName(row))} | ${row.status} | ${cell(row.observed)} |`),
  ];
}

/** What a reader needs first: which code, how many, what failed, and how fast. */
export function renderPreviewReport(report: PreviewReport): string {
  const { commits, counts, times, isolation } = report;
  return [
    "# Preview report",
    notTestedSummary(report),
    "",
    commitLine("Router", commits.router),
    commitLine("Website", commits.website),
    commitLine("App", commits.tui),
    "",
    `**passed ${counts.passed}, failed ${counts.failed}, notRun ${counts.notRun}**`,
    "",
    "## Failed",
    "",
    ...(report.failedRows.length === 0
      ? ["None."]
      : report.failedRows.flatMap(({ row, observed, lastScreen }) => {
          const bullet = `- ${cell(row)}: ${cell(observed)}`;
          if (lastScreen === undefined) return [bullet];
          const fence = lastScreen.includes("```") ? "````" : "```";
          const screen = lastScreen.trim() === "" ? "(blank screen)" : lastScreen.trimEnd();
          return [bullet, fence + "text", screen, fence];
        })),
    "",
    ...(report.missingRequired.length
      ? [
          "## Missing required checks (run ended red)",
          "",
          ...report.missingRequired.map((name) => "- " + cell(name)),
          "",
        ]
      : []),
    "## Times",
    "",
    `- up_s: ${seconds(times.up_s)}`,
    `- claude_prompt_s: ${seconds(times.claude_prompt_s)}`,
    `- antigravity_prompt_s: ${seconds(times.antigravity_prompt_s)}`,
    `- total_s: ${seconds(times.total_s)}`,
    `- Start until the chats are listed: ${seconds(times.start_to_chat_list_s)}`,
    `- To another chat and back: ${seconds(times.chat_switch_roundtrip_s)}`,
    "",
    "## Isolation",
    "",
    `- Connections to the production Router's port 19742: ${isolation.connectionsToProduction.length}, from ${isolation.inspectedProcesses.length} live processes`,
    `- Tool settings without a production port: ${isolation.scannedConfigurations.length} files`,
    "",
    "## Router and website",
    "",
    ...table(report.rows),
    "",
    "## The app",
    "",
    ...table(report.walk),
    "",
    "## Addresses",
    "",
    "```text",
    renderAddresses(report.addresses).trimEnd(),
    "```",
    ...(report.teardown === undefined
      ? []
      : ["", "## Taken down", "", "```text", renderTeardown(report.teardown).trimEnd(), "```"]),
    "",
  ].join("\n");
}

export function renderAddresses(addresses: Addresses): string {
  const lines: [string, string][] = [
    ["Central", `${addresses.centralOrigin}  (${addresses.centralLinkOrigin})`],
    ["Website / Sign-in", addresses.signInOrigin],
    ["Organization", addresses.organizationId],
    ["Workspace", addresses.workspaceId],
    ["Board area", addresses.areaId],
    ["Admitted chat", addresses.callerSessionId],
  ];
  for (const mac of addresses.macs)
    lines.push(
      [
        mac.label,
        `${mac.machineId}  (${mac.accounts.kind === "none" ? "no accounts" : "lasting accounts"})`,
      ],
      ["  tools", `http://127.0.0.1:${mac.mcpPort}/mcp/session`],
      ["  proxy", `http://127.0.0.1:${mac.proxyPort}`],
      ["  service", mac.serviceDirectory],
      ["  folder", mac.folder],
    );
  if (addresses.tui)
    lines.push(["App socket", addresses.tui.gatewaySocket], ["App", addresses.tui.launchCommand]);
  const width = Math.max(...lines.map(([name]) => name.length));
  return lines.map(([name, value]) => `${name.padEnd(width)}  ${value}\n`).join("");
}

export function writeReport(evidence: string, report: PreviewReport): string {
  const text = renderPreviewReport(report);
  writeFileSync(join(evidence, "preview-report.json"), `${JSON.stringify(report, null, 2)}\n`, {
    mode: 0o600,
  });
  const file = join(evidence, "preview-report.md");
  writeFileSync(file, text, { mode: 0o600 });
  return file;
}
