import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";

const fallbackRunner = "ubuntu-latest";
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

export interface GitHubGuardClient {
  listJobs(nowMs: number): Promise<readonly GuardJob[]>;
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
  if (guardFraction > 1) throw new Error("UBICLOUD_GUARD_FRACTION must be at most 1");
  if (!Number.isSafeInteger(stuckQueueSeconds)) {
    throw new Error("UBICLOUD_STUCK_QUEUE_SECONDS must be whole seconds");
  }
  return {
    monthlyCapUsd,
    guardFraction,
    stuckQueueSeconds,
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

export function evaluateGuard(jobs: readonly GuardJob[], nowMs: number, settings: GuardSettings) {
  let microUsd = 0;
  const stuck = new Set<number>();
  const warnings = new Set<string>();
  for (const job of jobs) {
    let rate = 0;
    for (const label of job.labels) {
      if (!label.startsWith("ubicloud-")) continue;
      const size = /^ubicloud-standard-(\d+)(?:-|$)/.exec(label)?.[1];
      const knownRate = standardRates.get(size ?? "");
      if (knownRate === undefined) {
        warnings.add(`Unknown Ubicloud label on run ${job.run_id}. Using $0.010/min.`);
      }
      rate = Math.max(rate, knownRate ?? 10000);
    }
    if (!rate) continue;
    if (job.status === "queued") {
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

  const estimatedMtdUsd = microUsd / 1_000_000;
  const currentMonth = utcMonth(nowMs);
  const overBudget = estimatedMtdUsd >= settings.monthlyCapUsd * settings.guardFraction;
  const tripReason = overBudget ? "budget-cap-85pct" : stuck.size ? "stuck-queue" : null;
  const restore =
    !tripReason &&
    settings.hasWriteToken &&
    settings.currentRunner === fallbackRunner &&
    settings.preferredRunner.startsWith("ubicloud-") &&
    /^\d{4}-(0[1-9]|1[0-2])$/.test(settings.trippedMonth) &&
    settings.trippedMonth < currentMonth &&
    estimatedMtdUsd < settings.monthlyCapUsd * 0.5;
  return {
    currentMonth,
    estimatedMtdUsd,
    tripReason,
    stuckRunIds: [...stuck],
    warnings: [...warnings],
    restore,
  };
}

export async function runGuard(client: GitHubGuardClient, nowMs: number, settings: GuardSettings) {
  const decision = evaluateGuard(await client.listJobs(nowMs), nowMs, settings);
  const { currentMonth, estimatedMtdUsd, tripReason, stuckRunIds, warnings, restore } = decision;
  const remaining = Math.max(0, settings.monthlyCapUsd - estimatedMtdUsd);
  const lines = [
    `## Ubicloud runner guard — ${tripReason ?? "healthy"}`,
    `UTC ${currentMonth} MTD estimate: $${estimatedMtdUsd.toFixed(5)} of $${settings.monthlyCapUsd}. Remaining: $${remaining.toFixed(5)}.`,
    `Guard threshold: $${(settings.monthlyCapUsd * settings.guardFraction).toFixed(2)}.`,
    ...warnings.map((warning) => `Warning: ${warning}`),
  ];
  let exitCode = 0;
  if (stuckRunIds.length)
    lines.push(`Stuck queue (≥ ${settings.stuckQueueSeconds}s), runs: ${stuckRunIds.join(", ")}.`);
  if (tripReason && !settings.hasWriteToken) {
    lines.push(`Read-only alert. Switch to GitHub with \`${manualFix}\`.`);
    exitCode = 1;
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
    for (const runId of stuckRunIds) {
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

type GetJson = (path: string) => Promise<unknown>;

async function listPages(get: GetJson, query: string, key: "workflow_runs" | "jobs") {
  const entries: unknown[] = [];
  for (let page = 1; ; page++) {
    const data = await get(`${query}&per_page=100&page=${page}`);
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

async function listCiRuns(
  get: GetJson,
  startMs: number,
  endMs: number,
  wholeMonth = true,
): Promise<number[]> {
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
  const ids: number[] = [];
  for (const run of runs) {
    if (
      !isRecord(run) ||
      typeof run.id !== "number" ||
      !Number.isSafeInteger(run.id) ||
      run.id <= 0 ||
      (typeof run.path !== "string" && typeof run.name !== "string")
    ) {
      throw new Error("Invalid workflow run");
    }
    if (run.path === ".github/workflows/ci.yml" || run.name === "Validate changes")
      ids.push(run.id);
  }
  return ids;
}

async function listMonthlyJobs(get: GetJson, nowMs: number): Promise<GuardJob[]> {
  const startMs = Date.parse(`${utcMonth(nowMs)}-01T00:00:00Z`);
  const ids = [...new Set(await listCiRuns(get, startMs, Math.floor(nowMs / 1000) * 1000))];
  const jobs: GuardJob[] = [];
  // Bound concurrent requests and include billed attempts superseded by reruns.
  for (let offset = 0; offset < ids.length; offset += 5) {
    const batch = await Promise.all(
      ids.slice(offset, offset + 5).map(async (id) => {
        const rows = await listPages(get, `/actions/runs/${id}/jobs?filter=all`, "jobs");
        if (!rows) throw new Error("Incomplete job inventory");
        return rows.map((row) => readJob(row, id));
      }),
    );
    jobs.push(...batch.flat());
  }
  return jobs;
}

export function githubClient(
  env: NodeJS.ProcessEnv,
  request: typeof fetch = fetch,
  pause: () => Promise<void> = () => delay(2000),
): GitHubGuardClient {
  const repository = env.GITHUB_REPOSITORY;
  const actionsToken = env.GITHUB_TOKEN;
  const variableToken = env.CAP_GUARD_GH_TOKEN?.trim();
  if (!repository || !/^[\w.-]+\/[\w.-]+$/.test(repository) || !actionsToken) {
    throw new Error("GITHUB_REPOSITORY and GITHUB_TOKEN are required");
  }
  async function api(path: string, method = "GET", body?: string) {
    if (method !== "GET" && !variableToken) throw new Error("Guard is read-only");
    const token = path.startsWith("/actions/variables") ? variableToken : actionsToken;
    const response = await request(`https://api.github.com/repos/${repository}${path}`, {
      method,
      redirect: "error",
      headers: {
        Accept: "application/vnd.github+json",
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      ...(body === undefined ? {} : { body }),
    });
    const accepted =
      method === "DELETE"
        ? response.status === 204 || response.status === 404
        : response.ok || (method === "PATCH" && response.status === 404);
    if (!accepted) {
      throw new Error(`GitHub ${method} ${path} returned HTTP ${response.status}`);
    }
    return response;
  }
  const get: GetJson = async (path) => (await api(path)).json();
  return {
    listJobs: (nowMs) => listMonthlyJobs(get, nowMs),
    async setVariable(name, value) {
      const body = JSON.stringify({ name, value });
      const update = await api(`/actions/variables/${name}`, "PATCH", body);
      if (update.status === 404) await api("/actions/variables", "POST", body);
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

async function main(env: NodeJS.ProcessEnv): Promise<number> {
  let summary: string;
  let exitCode: number;
  try {
    const settings = guardSettings(env);
    const outcome = await runGuard(githubClient(env), Date.now(), settings);
    summary = outcome.summary;
    exitCode = outcome.exitCode;
  } catch (error) {
    const diagnostic = error instanceof Error ? error.message : "Unknown guard failure";
    summary = `## Ubicloud guard failed\n\n${diagnostic}\n\nCheck the runner setting. Manual fallback: \`${manualFix}\`.\n`;
    exitCode = 1;
  }
  for (const token of [env.GITHUB_TOKEN, env.CAP_GUARD_GH_TOKEN]) {
    if (token) summary = summary.replaceAll(token, "[redacted]");
  }
  console.log(summary);
  if (env.GITHUB_STEP_SUMMARY) appendFileSync(env.GITHUB_STEP_SUMMARY, summary);
  return exitCode;
}

if (import.meta.main) process.exitCode = await main(process.env);
