import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { TestContext } from "node:test";
import {
  evaluateGuard,
  githubClient,
  guardSettings,
  loadLedger,
  measureJobs,
  runGuard,
  type GitHubGuardClient,
  type GuardJob,
  type GuardLedger,
} from "./runner-cap-guard.ts";

export const nowMs = Date.parse("2026-12-19T12:00:00Z");
export const standard = "ubicloud-standard-8";
export const updatedAt = "2026-12-18T12:00:00Z";

export function ledgerFiles(context: TestContext): { root: string; path: string; summary: string } {
  const root = mkdtempSync(join(tmpdir(), "guard-ledger-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "ledger.json");
  const summary = join(root, "summary.md");
  return { root, path, summary };
}

export function invalidLedgerInputs(): readonly string[] {
  const entry = { updatedAt, microUsd: 1250, warnings: [] };
  const valid = { version: 1, month: "2026-12", settledRuns: { 1: entry } };
  return [
    "{",
    "null",
    JSON.stringify({ ...valid, month: "2026-11" }),
    JSON.stringify({ ...valid, version: 2 }),
    JSON.stringify({ ...valid, settledRuns: [] }),
    JSON.stringify({ ...valid, settledRuns: { "01": entry } }),
    ...[
      { microUsd: -1 },
      { microUsd: 1.1 },
      { microUsd: 2 ** 53 },
      { updatedAt: "invalid" },
      { warnings: [123] },
      { incomplete: false },
      { incomplete: "true" },
      { incomplete: true, extra: 1 },
      { extra: 1 },
    ].map((bad) =>
      JSON.stringify({ ...valid, settledRuns: { 1: entry, 2: { ...entry, ...bad } } }),
    ),
  ];
}

export function ciRun(
  id: number,
  status = "completed",
  updated_at = updatedAt,
  event = "pull_request",
) {
  const path = ".github/workflows/ci.yml";
  return { id, status, event, created_at: updated_at, updated_at, path };
}

export function job(seconds: number, overrides: Partial<GuardJob> = {}): GuardJob {
  const start = new Date(nowMs - seconds * 1000).toISOString();
  return {
    run_id: 17,
    labels: [standard],
    status: "completed",
    conclusion: "success",
    created_at: start,
    started_at: start,
    completed_at: new Date(nowMs).toISOString(),
    ...overrides,
  };
}

export function queued(age: number, runId = 17): GuardJob {
  return job(age, {
    run_id: runId,
    status: "queued",
    started_at: null,
    completed_at: null,
    conclusion: null,
    labels: ["linux", standard],
  });
}

export function inventory(
  runs: ReturnType<typeof ciRun>[],
  jobs: (id: number, attempt: number | undefined, page: number) => Response,
  remaining = 1000,
) {
  const fetched: number[] = [];
  const request: typeof fetch = async (input, init) => {
    const url = new URL(String(input));
    assert.equal(init?.method, "GET");
    const page = Number(url.searchParams.get("page"));
    if (url.pathname.endsWith("/actions/workflows/ci.yml/runs")) {
      const created = url.searchParams.get("created") ?? "";
      const [from, to] = created.replace(/^>=/, "").split("..");
      const window = runs.filter(
        (run) => run.created_at >= (from ?? "") && (!to || run.created_at <= to),
      );
      const workflow_runs = window.slice((page - 1) * 100, page * 100);
      return inventoryPage({ total_count: window.length, workflow_runs }, remaining);
    }
    const match = /\/actions\/runs\/(\d+)(?:\/attempts\/(\d+))?\/jobs$/.exec(url.pathname);
    assert.ok(match);
    const attempt = match[2] === undefined ? undefined : Number(match[2]);
    assert.equal(url.searchParams.get("filter"), attempt === undefined ? "all" : null);
    const id = Number(match[1]);
    fetched.push(id);
    return jobs(id, attempt, page);
  };
  return { request, fetched };
}

function inventoryPage(body: object, remaining: number): Response {
  return Response.json(body, { headers: { "x-ratelimit-remaining": String(remaining) } });
}

export function jobPage(jobs: GuardJob[], remaining = 1000, total = jobs.length): Response {
  return inventoryPage({ total_count: total, jobs }, remaining);
}

export const writeEnv = {
  CAP_GUARD_GH_TOKEN: "variable-fixture",
  UBICLOUD_TEST_BUILDER_RUNNER: standard,
};
export const apiEnv = {
  ...writeEnv,
  GITHUB_REPOSITORY: "example/repo",
  GITHUB_TOKEN: "actions-fixture",
};
export const settings = guardSettings(writeEnv);
export const priorTrip = {
  ...writeEnv,
  UBICLOUD_TEST_BUILDER_RUNNER: "ubuntu-latest",
  UBICLOUD_PREFERRED_RUNNER: standard,
  UBICLOUD_CAP_TRIPPED_MONTH: "2026-11",
};

export function evaluateJobs(jobs: GuardJob[], now: number, config: typeof settings) {
  return evaluateGuard(usageFor(jobs, now, config), now, config);
}

export function usageFor(jobs: GuardJob[], now = nowMs, config = settings) {
  return {
    ...measureJobs(jobs, now, config),
    stuckMergeGroupRunIds: [],
    skippedRunIds: [],
    ledger: loadLedger(undefined, now),
    partialBackfill: false,
  };
}

export async function exercise(
  source: GuardJob[] | typeof fetch,
  env: NodeJS.ProcessEnv = writeEnv,
  {
    failOn,
    previous,
  }: {
    readonly failOn?: "UBICLOUD_CAP_TRIPPED_MONTH" | number;
    readonly previous?: GuardLedger;
  } = {},
) {
  const calls: (string | number)[][] = [];
  const client: GitHubGuardClient = {
    listMonthlyUsage:
      typeof source === "function"
        ? githubClient(
            apiEnv,
            () => nowMs,
            source,
            async () => {},
          ).listMonthlyUsage
        : async (now, config) => {
            assert.equal(now, nowMs);
            return usageFor(source, now, config);
          },
    async setVariable(name, value) {
      calls.push([name, value]);
      if (name === failOn) throw new Error("unavailable");
    },
    async deleteVariable(name) {
      calls.push(["delete", name]);
    },
    async cancelAndRerun(runId) {
      calls.push(["recover", runId]);
      if (runId === failOn) throw new Error("pending cancellation");
    },
  };
  const result = await runGuard(client, nowMs, guardSettings(env), previous);
  return { ...result, calls };
}
