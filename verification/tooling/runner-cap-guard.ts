import { appendFileSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const fallbackRunner = "ubuntu-latest";
const allowedUbicloudX64Runners = new Set([
  "ubicloud-standard-2",
  "ubicloud-standard-4",
  "ubicloud-standard-8",
  "ubicloud-standard-16",
]);
const x64RunnerList = [...allowedUbicloudX64Runners].join(", ");

function isAllowedUbicloudX64Runner(label: string): boolean {
  return allowedUbicloudX64Runners.has(label);
}

const maxJobFetchesPerTick = 200;
const manualFix = "gh variable set TEST_BUILDER_RUNNER --body ubuntu-latest";
type GuardVariable = "TEST_BUILDER_RUNNER" | "UBICLOUD_CAP_TRIPPED_MONTH";

export interface GuardJob {
  readonly run_id: number;
  readonly labels: readonly string[];
  readonly status: string;
  readonly conclusion: string | null;
  readonly created_at: string;
  readonly started_at: string | null;
  readonly completed_at: string | null;
}

export interface GuardLedgerEntry {
  readonly updatedAt: string;
  readonly microUsd: number;
  readonly warnings: readonly string[];
  readonly incomplete?: true;
}

export interface GuardLedger {
  readonly version: 1;
  readonly month: string;
  readonly settledRuns: Record<string, GuardLedgerEntry>;
}

interface MonthlyUsage {
  readonly ledger: GuardLedger;
  readonly partialBackfill: boolean;
  readonly skippedRunIds: readonly number[];
  readonly microUsd: number;
  readonly stuckRunIds: readonly number[];
  readonly stuckMergeGroupRunIds: readonly number[];
  readonly warnings: readonly string[];
}

export interface GitHubGuardClient {
  listMonthlyUsage(
    nowMs: number,
    settings: GuardSettings,
    ledger: GuardLedger,
  ): Promise<MonthlyUsage>;
  setVariable(name: GuardVariable, value: string): Promise<void>;
  deleteVariable(name: GuardVariable): Promise<void>;
  cancelAndRerun(runId: number): Promise<void>;
}

export function guardSettings(env: NodeJS.ProcessEnv) {
  function positiveNumber(name: string, defaultValue: number): number {
    const raw = env[name];
    if (raw === undefined) return defaultValue;
    const value = Number(raw);
    if (!/^(?:\d+|\d*\.\d+)$/.test(raw) || !Number.isFinite(value) || value <= 0) {
      throw new Error(`Invalid ${name}: expected a positive decimal`);
    }
    return value;
  }
  const monthlyCapUsd = positiveNumber("UBICLOUD_MONTHLY_CAP_USD", 32);
  const guardFraction = positiveNumber("UBICLOUD_GUARD_FRACTION", 0.85);
  const stuckQueueSeconds = positiveNumber("UBICLOUD_STUCK_QUEUE_SECONDS", 300);
  const softDeadlineSeconds = positiveNumber("UBICLOUD_SOFT_DEADLINE_SECONDS", 360);
  const minRateLimitRemaining = positiveNumber("UBICLOUD_MIN_RATELIMIT_REMAINING", 200);
  if (!Number.isSafeInteger(minRateLimitRemaining)) {
    throw new Error("UBICLOUD_MIN_RATELIMIT_REMAINING must be a whole number");
  }
  if (guardFraction > 1) throw new Error("UBICLOUD_GUARD_FRACTION must be at most 1");
  if (!Number.isSafeInteger(stuckQueueSeconds)) {
    throw new Error("UBICLOUD_STUCK_QUEUE_SECONDS must be whole seconds");
  }
  if (!Number.isSafeInteger(softDeadlineSeconds)) {
    throw new Error("UBICLOUD_SOFT_DEADLINE_SECONDS must be whole seconds");
  }
  return {
    monthlyCapUsd,
    guardFraction,
    stuckQueueSeconds,
    softDeadlineSeconds,
    minRateLimitRemaining,
    hasWriteToken: Boolean(env.CAP_GUARD_GH_TOKEN?.trim()),
    currentRunner: env.UBICLOUD_TEST_BUILDER_RUNNER ?? "",
    preferredRunner: env.UBICLOUD_PREFERRED_RUNNER ?? "",
    trippedMonth: env.UBICLOUD_CAP_TRIPPED_MONTH ?? "",
  };
}

type GuardSettings = ReturnType<typeof guardSettings>;

// Accumulate integer microdollars so per-job rounding cannot move the cap boundary.
const standardRates = new Map([
  ["2", 1250],
  ["4", 2500],
  ["8", 5000],
  ["16", 10000],
]);

function utcMonth(nowMs: number): string {
  return new Date(nowMs).toISOString().slice(0, 7);
}

function timestamp(value: string): number {
  const parsed = Date.parse(value);
  if (!Number.isFinite(parsed)) throw new Error("Invalid GitHub job timestamp");
  return parsed;
}

export function measureJobs(jobs: readonly GuardJob[], nowMs: number, settings: GuardSettings) {
  let microUsd = 0;
  const stuck = new Set<number>();
  const warnings = new Set<string>();
  for (const job of jobs) {
    let rate = 0;
    for (const label of job.labels) {
      const normalized = label.toLowerCase();
      if (normalized !== "ubicloud" && !normalized.startsWith("ubicloud-")) continue;
      const size =
        normalized === "ubicloud" ? "2" : /^ubicloud-standard-(\d+)(?:-|$)/.exec(normalized)?.[1];
      const knownRate = standardRates.get(size ?? "");
      if (knownRate === undefined) {
        warnings.add(`Unknown Ubicloud label on run ${job.run_id}. Using $0.010/min.`);
      }
      rate = Math.max(rate, knownRate ?? 10000);
    }
    if (!rate) continue;
    if (job.status === "queued" || job.status === "pending" || job.status === "requested") {
      if ((nowMs - timestamp(job.created_at)) / 1000 >= settings.stuckQueueSeconds) {
        stuck.add(job.run_id);
      }
      continue;
    }
    if (job.started_at === null || job.conclusion === "skipped") continue;
    const endMs = job.completed_at === null ? nowMs : timestamp(job.completed_at);
    const durationSeconds = (endMs - timestamp(job.started_at)) / 1000;
    microUsd += Math.ceil(Math.max(1, durationSeconds) / 60) * rate;
  }

  return { microUsd, stuckRunIds: [...stuck], warnings: [...warnings] };
}

export function evaluateGuard(usage: MonthlyUsage, nowMs: number, settings: GuardSettings) {
  // Report bad settings independently so they cannot interrupt failover.
  const runnerWarnings: string[] = [];
  if (
    settings.currentRunner &&
    settings.currentRunner !== fallbackRunner &&
    !isAllowedUbicloudX64Runner(settings.currentRunner)
  ) {
    runnerWarnings.push(
      `Invalid TEST_BUILDER_RUNNER ${JSON.stringify(settings.currentRunner)}. Use lowercase x64 labels: ${x64RunnerList}. ci.yml ignores case and falls back to ${fallbackRunner} for unrecognized labels.`,
    );
  }
  const preferredAllowed = isAllowedUbicloudX64Runner(settings.preferredRunner);
  if (settings.preferredRunner && !preferredAllowed) {
    runnerWarnings.push(
      `Invalid UBICLOUD_PREFERRED_RUNNER ${JSON.stringify(settings.preferredRunner)}. Clear it or choose an x64 runner: ${x64RunnerList}.`,
    );
  }
  const estimatedMtdUsd = usage.microUsd / 1_000_000;
  const currentMonth = utcMonth(nowMs);
  const overBudget = estimatedMtdUsd >= settings.monthlyCapUsd * settings.guardFraction;
  const tripReason = overBudget
    ? "budget-cap-85pct"
    : usage.stuckRunIds.length
      ? "stuck-queue"
      : null;
  const restore =
    !tripReason &&
    !usage.partialBackfill &&
    usage.skippedRunIds.length === 0 &&
    settings.hasWriteToken &&
    settings.currentRunner === fallbackRunner &&
    preferredAllowed &&
    /^\d{4}-(0[1-9]|1[0-2])$/.test(settings.trippedMonth) &&
    settings.trippedMonth < currentMonth &&
    estimatedMtdUsd < settings.monthlyCapUsd * 0.5;
  return {
    ...usage,
    warnings: [...usage.warnings, ...runnerWarnings],
    invalidRunnerConfig: runnerWarnings.length > 0,
    currentMonth,
    estimatedMtdUsd,
    tripReason,
    restore,
  };
}

export async function runGuard(
  client: GitHubGuardClient,
  nowMs: number,
  settings: GuardSettings,
  ledger = emptyLedger(nowMs),
) {
  const usage = await client.listMonthlyUsage(nowMs, settings, ledger);
  const decision = evaluateGuard(usage, nowMs, settings);
  const { currentMonth, estimatedMtdUsd, tripReason, stuckRunIds, warnings, restore } = decision;
  const remaining = Math.max(0, settings.monthlyCapUsd - estimatedMtdUsd);
  const incomplete = usage.skippedRunIds.length > 0;
  const status = decision.invalidRunnerConfig
    ? "invalid runner configuration"
    : usage.partialBackfill
      ? "partial backfill"
      : incomplete
        ? "incomplete estimate"
        : "healthy";
  const lines = [
    `## Ubicloud runner guard — ${tripReason ?? status}`,
    `UTC ${currentMonth} MTD estimate: $${estimatedMtdUsd.toFixed(5)} of $${settings.monthlyCapUsd}.`,
    usage.partialBackfill
      ? `Warning: Partial backfill: soft deadline (${settings.softDeadlineSeconds}s) or request limit reached. Spend is a lower bound and automatic restoration is paused.`
      : incomplete
        ? `Warning: Unreadable runs (${usage.skippedRunIds.join(", ")}) leave an incomplete estimate. Spend is a lower bound and automatic restoration is paused.`
        : `Remaining: $${remaining.toFixed(5)}.`,
    `Guard threshold: $${(settings.monthlyCapUsd * settings.guardFraction).toFixed(2)}.`,
    ...warnings.map((warning) => `Warning: ${warning}`),
  ];
  let exitCode = decision.invalidRunnerConfig ? 1 : 0;
  if (stuckRunIds.length)
    lines.push(`Stuck queue (≥ ${settings.stuckQueueSeconds}s), runs: ${stuckRunIds.join(", ")}.`);
  if (tripReason && !settings.hasWriteToken) {
    if (
      tripReason === "budget-cap-85pct" &&
      !stuckRunIds.length &&
      (!settings.currentRunner || settings.currentRunner === fallbackRunner)
    ) {
      lines.push(
        "Budget cap reached. TEST_BUILDER_RUNNER is already on ubuntu-latest (no action needed).",
      );
    } else {
      lines.push(`Read-only alert. Switch to GitHub with \`${manualFix}\`.`);
      exitCode = 1;
    }
  } else if (tripReason) {
    await client.setVariable("TEST_BUILDER_RUNNER", fallbackRunner);
    lines.push("Set TEST_BUILDER_RUNNER to ubuntu-latest.");
    if (tripReason === "budget-cap-85pct") {
      try {
        await client.setVariable("UBICLOUD_CAP_TRIPPED_MONTH", currentMonth);
      } catch {
        lines.push(
          "Could not record UBICLOUD_CAP_TRIPPED_MONTH. Check variable permissions before restoring.",
        );
        exitCode = 1;
      }
    }
    const protectedRuns = new Set(usage.stuckMergeGroupRunIds);
    if (protectedRuns.size > 0) {
      exitCode = 1;
      lines.push(
        `Skipped automatic cancellation for merge_group runs ${usage.stuckMergeGroupRunIds.join(", ")}. TEST_BUILDER_RUNNER switched to ubuntu-latest; queued merge_group jobs keep their assigned runner until GitHub Merge Queue times them out or an operator manually re-queues them.`,
      );
    }
    for (const runId of stuckRunIds) {
      if (protectedRuns.has(runId)) continue;
      try {
        await client.cancelAndRerun(runId);
        lines.push(`Requested cancellation and rerun of ${runId}.`);
      } catch {
        lines.push(
          `Recovery incomplete for ${runId}. Check cancellation, then run \`gh run rerun ${runId}\`.`,
        );
        exitCode = 1;
      }
    }
  } else if (restore) {
    await client.setVariable("TEST_BUILDER_RUNNER", settings.preferredRunner);
    await client.deleteVariable("UBICLOUD_CAP_TRIPPED_MONTH");
    lines.push("Restored the preferred runner and cleared the prior budget trip.");
  }
  return { ...decision, exitCode, summary: lines.join("\n\n") + "\n" };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function emptyLedger(nowMs: number): GuardLedger {
  return { version: 1, month: utcMonth(nowMs), settledRuns: {} };
}

function isUtcTimestamp(value: unknown): value is string {
  if (typeof value !== "string" || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z$/.test(value))
    return false;
  const ms = Date.parse(value);
  return Number.isFinite(ms) && new Date(ms).toISOString().slice(0, 19) === value.slice(0, 19);
}

function isLedgerEntry(value: unknown): value is GuardLedgerEntry {
  return (
    isRecord(value) &&
    (Object.hasOwn(value, "incomplete")
      ? value.incomplete === true && Object.keys(value).length === 4
      : Object.keys(value).length === 3) &&
    isUtcTimestamp(value.updatedAt) &&
    typeof value.microUsd === "number" &&
    Number.isSafeInteger(value.microUsd) &&
    value.microUsd >= 0 &&
    Array.isArray(value.warnings) &&
    value.warnings.every((warning) => typeof warning === "string")
  );
}

export function loadLedger(path: string | undefined, nowMs: number): GuardLedger {
  const ledger = emptyLedger(nowMs);
  if (!path) return ledger;
  let data: unknown;
  try {
    data = JSON.parse(readFileSync(path, "utf8"));
  } catch (error) {
    if (error instanceof SyntaxError || (isRecord(error) && error.code === "ENOENT")) return ledger;
    throw error;
  }
  if (
    !isRecord(data) ||
    Object.keys(data).length !== 3 ||
    data.version !== 1 ||
    data.month !== ledger.month ||
    !isRecord(data.settledRuns)
  )
    return ledger;
  for (const [id, entry] of Object.entries(data.settledRuns)) {
    if (!/^[1-9]\d*$/.test(id) || !Number.isSafeInteger(Number(id)) || !isLedgerEntry(entry)) {
      return emptyLedger(nowMs);
    }
    ledger.settledRuns[id] = entry;
  }
  return ledger;
}

function nullableString(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

function readJob(value: unknown, runId: number): GuardJob {
  if (
    !isRecord(value) ||
    value.run_id !== runId ||
    !Array.isArray(value.labels) ||
    !value.labels.every((label) => typeof label === "string") ||
    typeof value.status !== "string" ||
    typeof value.created_at !== "string" ||
    !nullableString(value.started_at) ||
    !nullableString(value.completed_at) ||
    !nullableString(value.conclusion)
  ) {
    throw new Error("Invalid GitHub job inventory");
  }
  return {
    run_id: runId,
    labels: value.labels,
    status: value.status,
    conclusion: value.conclusion,
    created_at: value.created_at,
    started_at: value.started_at,
    completed_at: value.completed_at,
  };
}

type GetJson = (path: string, allowAttempt?: () => boolean) => Promise<unknown>;

async function listPages(
  get: GetJson,
  query: string,
  key: "workflow_runs" | "jobs",
  allowPage?: () => boolean,
) {
  const entries: unknown[] = [];
  for (let page = 1; ; page++) {
    const separator = query.includes("?") ? "&" : "?";
    const data = await get(`${query}${separator}per_page=100&page=${page}`, allowPage);
    if (allowPage && data === undefined) return null;
    if (
      !isRecord(data) ||
      !Array.isArray(data[key]) ||
      typeof data.total_count !== "number" ||
      !Number.isSafeInteger(data.total_count) ||
      data.total_count < 0
    ) {
      throw new Error("Invalid GitHub inventory page");
    }
    if (key === "workflow_runs" && data.total_count >= 1000) return null;
    entries.push(...data[key]);
    if (entries.length >= data.total_count) return entries;
    if (data[key].length === 0) throw new Error("Incomplete GitHub inventory");
  }
}

interface CiRun {
  readonly id: number;
  readonly runAttempt: number;
  readonly event: string;
  readonly status: string;
  readonly updatedAt: string;
}

function isPositiveSafeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

async function listCiRuns(
  get: GetJson,
  startMs: number,
  endMs: number,
  wholeMonth = true,
): Promise<CiRun[]> {
  const iso = (ms: number) => new Date(ms).toISOString().replace(/\.\d{3}Z$/, "Z");
  const created = wholeMonth ? `>=${iso(startMs)}` : `${iso(startMs)}..${iso(endMs)}`;
  const runs = await listPages(
    get,
    `/actions/workflows/ci.yml/runs?created=${encodeURIComponent(created)}`,
    "workflow_runs",
  );
  // Split busy CI windows at GitHub's 1,000-result limit using inclusive whole seconds.
  if (!runs) {
    if (startMs >= endMs) throw new Error("Too many runs in one second");
    const midpoint = Math.floor((startMs + endMs) / 2000) * 1000;
    return [
      ...(await listCiRuns(get, startMs, midpoint, false)),
      ...(await listCiRuns(get, midpoint + 1000, endMs, false)),
    ];
  }
  const summaries: CiRun[] = [];
  for (const run of runs) {
    if (
      !isRecord(run) ||
      !isPositiveSafeInteger(run.id) ||
      (run.run_attempt !== undefined && !isPositiveSafeInteger(run.run_attempt)) ||
      !isUtcTimestamp(run.updated_at) ||
      typeof run.event !== "string" ||
      run.event.length === 0 ||
      typeof run.status !== "string" ||
      !run.status
    ) {
      throw new Error("Invalid workflow run");
    }
    if (run.path && run.path !== ".github/workflows/ci.yml" && run.name !== "Validate changes")
      continue;
    summaries.push({
      id: run.id,
      runAttempt: run.run_attempt ?? 1,
      event: run.event,
      status: run.status,
      updatedAt: run.updated_at,
    });
  }
  return summaries;
}

class ExhaustedGatewayRead extends Error {
  readonly readableJobs: readonly GuardJob[];

  constructor(message: string, readableJobs: readonly GuardJob[] = []) {
    super(message);
    this.readableJobs = readableJobs;
  }
}

async function listHistoricalJobs(
  get: GetJson,
  run: CiRun,
  allowPage: () => boolean,
): Promise<GuardJob[] | null> {
  const base = `/actions/runs/${run.id}`;
  try {
    const rows = await listPages(get, `${base}/jobs?filter=all`, "jobs", allowPage);
    return rows && rows.map((row) => readJob(row, run.id));
  } catch (error) {
    if (!(error instanceof ExhaustedGatewayRead)) throw error;
  }
  // Start over so pages fetched before the gateway failure aren't counted twice.
  const jobs: GuardJob[] = [];
  const seenJobIds = new Set<number>();
  for (let attempt = 1; attempt <= run.runAttempt; attempt++) {
    let rows: unknown[] | null;
    try {
      rows = await listPages(get, `${base}/attempts/${attempt}/jobs`, "jobs", allowPage);
    } catch (error) {
      if (!(error instanceof ExhaustedGatewayRead)) throw error;
      throw new ExhaustedGatewayRead(error.message, jobs);
    }
    if (!rows) return null;
    for (const row of rows) {
      const job = readJob(row, run.id);
      if (isRecord(row) && typeof row.id === "number") {
        if (seenJobIds.has(row.id)) continue;
        seenJobIds.add(row.id);
      }
      jobs.push(job);
    }
  }
  return jobs;
}

class PartialBackfillError extends Error {
  readonly ledger: GuardLedger;
  constructor(ledger: GuardLedger, cause: unknown) {
    super(cause instanceof Error ? cause.message : "Historical jobs unavailable", { cause });
    this.ledger = ledger;
  }
}
async function listMonthlyUsage(
  get: GetJson,
  nowMs: number,
  settings: GuardSettings,
  previous: GuardLedger,
  remaining: () => number,
  clock: () => number,
): Promise<MonthlyUsage> {
  const deadlineMs = clock() + settings.softDeadlineSeconds * 1000;
  const startMs = Date.parse(`${utcMonth(nowMs)}-01T00:00:00Z`);
  const runs = await listCiRuns(get, startMs, Math.floor(nowMs / 1000) * 1000);
  const unique = new Map(runs.map((run) => [run.id, run]));
  const ledger = emptyLedger(nowMs);
  const activeJobs: GuardJob[] = [];
  const activeMergeGroupRunIds = new Set<number>();
  const pending: CiRun[] = [];
  const retrySkipped: CiRun[] = [];
  for (const run of unique.values()) {
    const saved = previous.settledRuns[run.id];
    if (run.status !== "completed") {
      if (run.event === "merge_group") activeMergeGroupRunIds.add(run.id);
      const rows = await listPages(get, `/actions/runs/${run.id}/jobs?filter=all`, "jobs");
      if (!rows) throw new Error("Incomplete active job inventory");
      activeJobs.push(...rows.map((row) => readJob(row, run.id)));
    } else if (previous.month === ledger.month && saved?.updatedAt === run.updatedAt) {
      ledger.settledRuns[run.id] = saved;
      if (saved.incomplete) retrySkipped.push(run);
    } else {
      pending.push(run);
    }
  }

  // Check the last response before each historical request, including later pages.
  // A budget stop must never settle an incomplete inventory.
  let fetches = 0;
  function budgetExhausted(): boolean {
    return (
      clock() >= deadlineMs ||
      remaining() < settings.minRateLimitRemaining ||
      fetches >= maxJobFetchesPerTick
    );
  }
  function allowBackfillPage(): boolean {
    if (budgetExhausted()) return false;
    fetches++;
    return true;
  }
  let partialBackfill = false;
  pending.sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt) || b.id - a.id);
  try {
    for (const run of [...pending, ...retrySkipped]) {
      let jobs: readonly GuardJob[] | null;
      let failure: ExhaustedGatewayRead | undefined;
      try {
        jobs = await listHistoricalJobs(get, run, allowBackfillPage);
      } catch (error) {
        if (!(error instanceof ExhaustedGatewayRead)) throw error;
        failure = error;
        jobs = budgetExhausted() ? null : error.readableJobs;
      }
      if (!jobs) {
        partialBackfill = true;
        break;
      }
      const { microUsd, warnings } = measureJobs(jobs, nowMs, settings);
      if (failure) {
        // A retry may reach fewer attempts. Keep the stronger bound for this unchanged run.
        const saved = ledger.settledRuns[run.id];
        if (saved && saved.microUsd > microUsd) continue;
        warnings.push(
          `Skipped unreadable run ${run.id} after retries: ${failure.message}. Spend is a lower bound.`,
        );
        ledger.settledRuns[run.id] = {
          updatedAt: run.updatedAt,
          microUsd,
          warnings,
          incomplete: true,
        };
      } else {
        ledger.settledRuns[run.id] = { updatedAt: run.updatedAt, microUsd, warnings };
      }
    }
  } catch (error) {
    if (Object.keys(ledger.settledRuns).length > 0) throw new PartialBackfillError(ledger, error);
    throw error;
  }
  const usage = measureJobs(activeJobs, nowMs, settings);
  const skippedRunIds: number[] = [];
  for (const [id, entry] of Object.entries(ledger.settledRuns)) {
    if (entry.incomplete) skippedRunIds.push(Number(id));
    usage.microUsd += entry.microUsd;
    usage.warnings.push(...entry.warnings);
  }
  const stuckMergeGroupRunIds = usage.stuckRunIds.filter((id) => activeMergeGroupRunIds.has(id));
  return { ...usage, stuckMergeGroupRunIds, ledger, partialBackfill, skippedRunIds };
}

export function githubClient(
  env: NodeJS.ProcessEnv,
  clock: () => number,
  request: typeof fetch = fetch,
  pause: () => Promise<void> = () => delay(2000),
): GitHubGuardClient {
  const repository = env.GITHUB_REPOSITORY;
  const actionsToken = env.GITHUB_TOKEN;
  const variableToken = env.CAP_GUARD_GH_TOKEN?.trim();
  if (!repository || !/^[\w.-]+\/[\w.-]+$/.test(repository) || !actionsToken) {
    throw new Error("GITHUB_REPOSITORY and GITHUB_TOKEN are required");
  }
  let remaining = Infinity;
  async function api(
    path: string,
    method = "GET",
    body?: string,
    allowAttempt?: () => boolean,
  ): Promise<Response | undefined> {
    if (method !== "GET" && !variableToken) throw new Error("Guard is read-only");
    const token = path.startsWith("/actions/variables") ? variableToken : actionsToken;
    const init = {
      method,
      redirect: "error",
      headers: {
        Accept: "application/vnd.github+json",
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      ...(body === undefined ? {} : { body }),
    } satisfies RequestInit;
    for (let attempt = 1; ; attempt++) {
      // Charge every historical request, including retries, against the same budget.
      if (allowAttempt && !allowAttempt()) return undefined;
      const response = await request(`https://api.github.com/repos/${repository}${path}`, init);
      const header = response.headers.get("x-ratelimit-remaining");
      if (header !== null) {
        const count = Number(header);
        remaining = Number.isSafeInteger(count) ? Math.min(remaining, count) : 0;
      }
      if (method === "GET" && [502, 503, 504].includes(response.status)) {
        await response.body?.cancel();
        if (attempt === 3)
          throw new ExhaustedGatewayRead(`GitHub GET ${path} returned HTTP ${response.status}`);
        await pause();
        continue;
      }
      const accepted =
        method === "DELETE"
          ? response.status === 204 || response.status === 404
          : response.ok || (method === "PATCH" && response.status === 404);
      if (!accepted) {
        throw new Error(`GitHub ${method} ${path} returned HTTP ${response.status}`);
      }
      return response;
    }
  }
  const get: GetJson = async (path, allowAttempt) =>
    (await api(path, "GET", undefined, allowAttempt))?.json();
  return {
    listMonthlyUsage(nowMs, settings, ledger) {
      remaining = Infinity;
      return listMonthlyUsage(get, nowMs, settings, ledger, () => remaining, clock);
    },
    async setVariable(name, value) {
      const body = JSON.stringify({ name, value });
      const update = await api(`/actions/variables/${name}`, "PATCH", body);
      if (update?.status === 404) await api("/actions/variables", "POST", body);
    },
    async deleteVariable(name) {
      await api(`/actions/variables/${name}`, "DELETE");
    },
    async cancelAndRerun(runId) {
      const path = `/actions/runs/${runId}`;
      await api(`${path}/cancel`, "POST");
      // Cancellation is asynchronous. Never rerun a job that finished normally.
      for (let attempt = 0; attempt < 10; attempt++) {
        if (attempt) await pause();
        const run = await get(path);
        if (isRecord(run) && run.status === "completed") {
          if (run.conclusion !== "cancelled") throw new Error("Run completed before cancellation");
          await api(`${path}/rerun`, "POST");
          return;
        }
      }
      throw new Error("Cancellation pending");
    },
  };
}

export async function main(
  env: NodeJS.ProcessEnv,
  clock: () => number,
  request: typeof fetch = fetch,
  pause?: () => Promise<void>,
): Promise<number> {
  const nowMs = clock();
  let summary: string;
  let exitCode: number;
  let ledger: GuardLedger | undefined;
  let partial = false;
  try {
    const settings = guardSettings(env);
    const previous = loadLedger(env.UBICLOUD_GUARD_LEDGER_IN, nowMs);
    const outcome = await runGuard(
      githubClient(env, clock, request, pause),
      nowMs,
      settings,
      previous,
    );
    summary = outcome.summary;
    ledger = outcome.ledger;
    partial = outcome.partialBackfill;
    exitCode = outcome.exitCode;
  } catch (error) {
    if (error instanceof PartialBackfillError) {
      ledger = error.ledger;
      partial = true;
    }
    const diagnostic = error instanceof Error ? error.message : "Unknown guard failure";
    summary = `## Ubicloud guard failed\n\n${diagnostic}\n\nCheck the runner setting. Manual fallback: \`${manualFix}\`.\n`;
    exitCode = 1;
  }
  const output = env.UBICLOUD_GUARD_LEDGER_OUT;
  if (output && ledger) {
    try {
      mkdirSync(dirname(output), { recursive: true });
      const tempPath = `${output}.tmp.${process.pid}`;
      writeFileSync(tempPath, JSON.stringify(ledger));
      renameSync(tempPath, output);
      if (partial) summary += "\nSaved partial ledger for next tick.\n";
    } catch (error) {
      summary += "\nFailed to save guard ledger: " + String(error) + "\n";
      exitCode = 1;
    }
  }
  for (const token of [env.GITHUB_TOKEN, env.CAP_GUARD_GH_TOKEN]) {
    if (token) summary = summary.replaceAll(token, "[redacted]");
  }
  console.log(summary);
  if (env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY, summary);
  return exitCode;
}

if (import.meta.main) process.exitCode = await main(process.env, Date.now);
