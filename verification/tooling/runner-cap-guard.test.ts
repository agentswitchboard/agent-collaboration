import assert from "node:assert/strict";
import { linkSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  evaluateGuard,
  githubClient,
  guardSettings,
  loadLedger,
  main,
  measureJobs,
  runGuard,
  type GitHubGuardClient,
  type GuardJob,
  type GuardLedger,
} from "./runner-cap-guard.ts";

const nowMs = Date.parse("2026-12-19T12:00:00Z");
const standard = "ubicloud-standard-8";
const x64Runners = ["ubicloud-standard-2", "ubicloud-standard-4", standard, "ubicloud-standard-16"];
const runnerChange = ["TEST_BUILDER_RUNNER", "ubuntu-latest"];
const monthChange = ["UBICLOUD_CAP_TRIPPED_MONTH", "2026-12"];
const writeEnv = { CAP_GUARD_GH_TOKEN: "variable-fixture", UBICLOUD_TEST_BUILDER_RUNNER: standard };
const apiEnv = { ...writeEnv, GITHUB_REPOSITORY: "example/repo", GITHUB_TOKEN: "actions-fixture" };
const settings = guardSettings(writeEnv);
const priorTrip = {
  ...writeEnv,
  UBICLOUD_TEST_BUILDER_RUNNER: "ubuntu-latest",
  UBICLOUD_PREFERRED_RUNNER: standard,
  UBICLOUD_CAP_TRIPPED_MONTH: "2026-11",
};
const updatedAt = "2026-12-18T12:00:00Z";

function ciRun(id: number, status = "completed", updated_at = updatedAt, event = "pull_request") {
  const path = ".github/workflows/ci.yml";
  return { id, status, event, created_at: updated_at, updated_at, path };
}

function usageFor(jobs: GuardJob[], now = nowMs, config = settings) {
  return {
    ...measureJobs(jobs, now, config),
    stuckMergeGroupRunIds: [],
    ledger: loadLedger(undefined, now),
    partialBackfill: false,
  };
}

function evaluateJobs(jobs: GuardJob[], now: number, config: typeof settings) {
  return evaluateGuard(usageFor(jobs, now, config), now, config);
}

function job(seconds: number, overrides: Partial<GuardJob> = {}): GuardJob {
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

function queued(age: number, runId = 17): GuardJob {
  return job(age, {
    run_id: runId,
    status: "queued",
    started_at: null,
    completed_at: null,
    conclusion: null,
    labels: ["linux", standard],
  });
}

async function exercise(
  source: GuardJob[] | typeof fetch,
  env: NodeJS.ProcessEnv = writeEnv,
  failOn?: "UBICLOUD_CAP_TRIPPED_MONTH" | number,
) {
  const calls: (string | number)[][] = [];
  const client: GitHubGuardClient = {
    listMonthlyUsage:
      typeof source === "function"
        ? githubClient(apiEnv, () => nowMs, source).listMonthlyUsage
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
  const result = await runGuard(client, nowMs, guardSettings(env));
  return { ...result, calls };
}

test("rounds each started job up separately, including partial minutes and active jobs", () => {
  const cost = (...jobs: GuardJob[]) => evaluateJobs(jobs, nowMs, settings).estimatedMtdUsd;
  for (const seconds of [0, 1, 60]) assert.equal(cost(job(seconds)), 0.005);
  assert.equal(cost(job(61)), 0.01);
  assert.equal(cost(job(1), job(1)), 0.01);
  const active = job(61, { status: "in_progress", completed_at: null, conclusion: null });
  assert.equal(cost(active), 0.01);
  assert.equal(evaluateJobs([active], nowMs - 1000, settings).estimatedMtdUsd, 0.005);
  assert.equal(cost(job(61, { conclusion: "cancelled" })), 0.01);
  assert.equal(
    cost(
      job(61, { started_at: null }),
      job(61, { started_at: null, conclusion: "cancelled" }),
      job(61, { conclusion: "skipped" }),
      queued(20),
    ),
    0,
  );
});

test("prices standard sizes and suffixes, ignores GitHub, warns on unknown Ubicloud labels", () => {
  for (const [size, rate] of [
    [2, 0.00125],
    [4, 0.0025],
    [8, 0.005],
    [16, 0.01],
  ] as const) {
    for (const suffix of ["", "-arm"]) {
      const labels = ["linux", `ubicloud-standard-${size}${suffix}`];
      const result = evaluateJobs([job(60, { labels })], nowMs, settings);
      assert.equal(result.estimatedMtdUsd, rate);
      assert.deepEqual(result.warnings, []);
    }
  }
  const unknown = evaluateJobs([job(60, { labels: ["ubicloud-standard-80"] })], nowMs, settings);
  assert.equal(unknown.estimatedMtdUsd, 0.01);
  assert.match(unknown.warnings.join(" "), /Unknown Ubicloud.*0\.010/);
  const hosted = evaluateJobs(
    [{ ...queued(900), labels: ["ubuntu-latest"] }, job(80, { labels: ["ubuntu-latest"] })],
    nowMs,
    settings,
  );
  assert.equal(hosted.estimatedMtdUsd, 0);
  assert.equal(hosted.tripReason, null);
});

test("mixed-case job labels count toward spend and queue recovery", async (): Promise<void> => {
  const labels = ["UBICLOUD-STANDARD-8"];
  const result = await exercise([
    job(60, { labels }),
    { ...queued(299, 18), labels },
    { ...queued(300, 19), labels },
  ]);

  assert.equal(result.estimatedMtdUsd, 0.005);
  assert.equal(result.tripReason, "stuck-queue");
  assert.deepEqual(result.calls, [runnerChange, ["recover", 19]]);
  assert.deepEqual(result.warnings, []);
  assert.equal(result.exitCode, 0);
});

test("a mixed-case builder alerts without losing spend or recovery", async (): Promise<void> => {
  const runner = "UBICLOUD-STANDARD-8";
  const labels = [runner];
  const result = await exercise([job(60, { labels }), { ...queued(301, 42), labels }], {
    ...writeEnv,
    UBICLOUD_TEST_BUILDER_RUNNER: runner,
  });

  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /Warning: .*TEST_BUILDER_RUNNER.*UBICLOUD-STANDARD-8.*lowercase/);
  assert.equal(result.tripReason, "stuck-queue");
  assert.deepEqual(result.calls, [runnerChange, ["recover", 42]]);
  assert.equal(result.estimatedMtdUsd, 0.005);
});

const atCap = job(5440 * 60);

test("budget boundary preserves $27.19 and flips at exactly $27.20 on a $32 cap", async () => {
  const below = await exercise([job(5438 * 60)]);
  assert.equal(below.estimatedMtdUsd, 27.19);
  assert.equal(below.tripReason, null);
  assert.deepEqual(below.calls, []);
  assert.match(below.summary, /Remaining: \$4\.81/);
  const exact = await exercise([atCap]);
  assert.equal(exact.estimatedMtdUsd, 27.2);
  assert.equal(exact.tripReason, "budget-cap-85pct");
  assert.equal(exact.exitCode, 0);
  assert.deepEqual(exact.calls, [runnerChange, monthChange]);
});

test("299s is healthy, 300s fails over before recovering each stuck run once", async () => {
  const below = await exercise([queued(299)]);
  assert.equal(below.tripReason, null);
  assert.deepEqual(below.calls, []);
  const result = await exercise([queued(300), queued(301), queued(400, 20), queued(1, 21)]);
  assert.equal(result.tripReason, "stuck-queue");
  assert.deepEqual(result.stuckRunIds, [17, 20]);
  assert.deepEqual(result.calls, [runnerChange, ["recover", 17], ["recover", 20]]);
  assert.equal(result.exitCode, 0);
  const both = await exercise([atCap, queued(300, 42)]);
  assert.deepEqual(both.calls, [runnerChange, monthChange, ["recover", 42]]);
});

for (const status of ["pending", "requested"]) {
  test(`${status} jobs trigger queue recovery at 300s without accruing spend`, async (): Promise<void> => {
    const result = await exercise([
      { ...queued(299, 16), status },
      { ...queued(300, 17), status },
      { ...queued(301, 18), status },
    ]);
    assert.equal(result.tripReason, "stuck-queue");
    assert.deepEqual(result.calls, [runnerChange, ["recover", 17], ["recover", 18]]);
    assert.equal(result.microUsd, 0);
  });
}

test("started and completed jobs never trigger queue recovery", async (): Promise<void> => {
  const result = await exercise([
    job(300, { status: "in_progress", completed_at: null, conclusion: null }),
    job(301, { run_id: 18 }),
  ]);
  assert.equal(result.tripReason, null);
  assert.deepEqual(result.calls, []);
  assert.equal(result.microUsd, 55_000);
});

test("read-only mode alerts on either trip, never mutates, and reports healthy spend", async () => {
  for (const trigger of [atCap, queued(300)]) {
    const result = await exercise([trigger], { UBICLOUD_TEST_BUILDER_RUNNER: standard });
    assert.equal(result.exitCode, 1);
    assert.deepEqual(result.calls, []);
    assert.ok(result.summary.includes(trigger === atCap ? "budget-cap-85pct" : "stuck-queue"));
    assert.match(result.summary, /MTD estimate: \$/);
    assert.match(result.summary, /gh variable set TEST_BUILDER_RUNNER --body ubuntu-latest/);
  }
  const healthy = await exercise([job(60)], {});
  assert.deepEqual(healthy.calls, []);
  assert.equal(healthy.exitCode, 0);
  assert.match(healthy.summary, /healthy.*0\.005.*Remaining/s);
});

test("each allowlisted x64 runner is valid and restores below half the cap", async (): Promise<void> => {
  for (const runner of x64Runners) {
    const current = await exercise([], { ...writeEnv, UBICLOUD_TEST_BUILDER_RUNNER: runner });
    assert.deepEqual(current.calls, []);
    assert.equal(current.exitCode, 0);
    assert.deepEqual(current.warnings, []);

    const restored = await exercise([job(3199 * 60)], {
      ...priorTrip,
      UBICLOUD_PREFERRED_RUNNER: runner,
    });
    assert.equal(restored.restore, true);
    assert.equal(restored.exitCode, 0);
    assert.deepEqual(restored.warnings, []);
    assert.deepEqual(restored.calls, [
      ["TEST_BUILDER_RUNNER", runner],
      ["delete", "UBICLOUD_CAP_TRIPPED_MONTH"],
    ]);
  }
});

test("only a prior UTC budget trip restores the preferred runner below half the cap", async (): Promise<void> => {
  for (const override of [
    { UBICLOUD_CAP_TRIPPED_MONTH: "" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "2026-12" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "2027-01" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "invalid" },
    { CAP_GUARD_GH_TOKEN: "" },
    { UBICLOUD_PREFERRED_RUNNER: "" },
  ]) {
    const result = await exercise([], { ...priorTrip, ...override });
    assert.deepEqual(result.calls, []);
    assert.equal(result.exitCode, 0);
  }
  assert.deepEqual((await exercise([job(3200 * 60)], priorTrip)).calls, []);
  assert.deepEqual((await exercise([queued(300)], priorTrip)).calls, [
    runnerChange,
    ["recover", 17],
  ]);
  const rollover = evaluateJobs(
    [],
    Date.parse("2026-12-31T19:00:00-05:00"),
    guardSettings({ ...priorTrip, UBICLOUD_CAP_TRIPPED_MONTH: "2026-12" }),
  );
  assert.equal(rollover.currentMonth, "2027-01");
  assert.equal(rollover.restore, true);
});

for (const runner of [
  "other",
  "UBICLOUD-STANDARD-8",
  "ubicloud-standard-8-arm",
  "ubicloud",
  "ubicloud-standard-32",
  "ubuntu-latest",
]) {
  test(`a prior trip never restores invalid preference ${runner}`, async (): Promise<void> => {
    const result = await exercise([], { ...priorTrip, UBICLOUD_PREFERRED_RUNNER: runner });
    assert.equal(result.restore, false);
    assert.deepEqual(result.calls, []);
    assert.equal(result.exitCode, 1);
    assert.match(result.summary, /Warning: .*UBICLOUD_PREFERRED_RUNNER.*x64/);
    for (const label of x64Runners) assert.ok(result.summary.includes(label));
  });
}

test("a manual runner blocks restoration and alerts on the current setting", async (): Promise<void> => {
  const result = await exercise([], { ...priorTrip, UBICLOUD_TEST_BUILDER_RUNNER: "manual" });
  assert.deepEqual(result.calls, []);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /Warning: .*TEST_BUILDER_RUNNER.*manual.*x64.*ubuntu-latest/);
});

for (const runner of ["ubicloud-standard-8-arm", "ubicloud-standrad-8"]) {
  test(`invalid builder ${runner} still allows budget and queue recovery`, async (): Promise<void> => {
    // Both historical labels must count to reach the cap, even though neither can be restored.
    const history = [
      job(5439 * 60, { labels: ["ubicloud-standard-8-arm"] }),
      job(4 * 60, { labels: ["ubicloud"], run_id: 18 }),
    ];
    const result = await exercise([...history, queued(300, 42)], {
      ...writeEnv,
      UBICLOUD_TEST_BUILDER_RUNNER: runner,
    });
    assert.equal(result.estimatedMtdUsd, 27.2);
    assert.deepEqual(result.calls, [runnerChange, monthChange, ["recover", 42]]);
    assert.equal(result.exitCode, 1);
    assert.match(result.summary, /Warning: .*TEST_BUILDER_RUNNER.*x64.*ubuntu-latest/);
    assert.ok(result.summary.includes(runner));
    for (const label of x64Runners) assert.ok(result.summary.includes(label));
  });
}

test("invalid preference still permits queue-only failover", async (): Promise<void> => {
  const result = await exercise([queued(300)], { ...writeEnv, UBICLOUD_PREFERRED_RUNNER: "other" });
  assert.deepEqual(result.calls, [runnerChange, ["recover", 17]]);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /Warning: .*UBICLOUD_PREFERRED_RUNNER/);
});

test("numeric overrides are validated before decisions", () => {
  for (const name of [
    "UBICLOUD_MONTHLY_CAP_USD",
    "UBICLOUD_GUARD_FRACTION",
    "UBICLOUD_STUCK_QUEUE_SECONDS",
    "UBICLOUD_SOFT_DEADLINE_SECONDS",
    "UBICLOUD_MIN_RATELIMIT_REMAINING",
  ]) {
    const invalid = ["", " ", "0", "-1", "NaN", "Infinity", "0x10", "5seconds", "9".repeat(400)];
    for (const value of invalid) {
      assert.throws(() => guardSettings({ [name]: value }), new RegExp(name));
    }
  }
  assert.throws(() => guardSettings({ UBICLOUD_GUARD_FRACTION: "1.1" }), /FRACTION/);
  assert.throws(() => guardSettings({ UBICLOUD_STUCK_QUEUE_SECONDS: "0.1" }), /SECONDS/);
  assert.throws(() => guardSettings({ UBICLOUD_SOFT_DEADLINE_SECONDS: "0.1" }), /SOFT_DEADLINE/);
  assert.equal(guardSettings({}).softDeadlineSeconds, 360);
  assert.throws(() => guardSettings({ UBICLOUD_MIN_RATELIMIT_REMAINING: "1.5" }), /REMAINING/);
  const custom = guardSettings({
    UBICLOUD_MONTHLY_CAP_USD: "1",
    UBICLOUD_GUARD_FRACTION: "0.5",
    UBICLOUD_STUCK_QUEUE_SECONDS: "20",
  });
  assert.equal(evaluateJobs([job(100 * 60)], nowMs, custom).tripReason, "budget-cap-85pct");
  assert.equal(evaluateJobs([queued(20)], nowMs, custom).tripReason, "stuck-queue");
});

test("transient GitHub reads can recover on either retry and stop after three attempts", async (): Promise<void> => {
  for (const statuses of [[502, 200], [503, 504, 200], [504, 502, 503], [429], [500]]) {
    let attempts = 0;
    let pauses = 0;
    const client = githubClient(
      apiEnv,
      () => nowMs,
      async (_, init): Promise<Response> => {
        assert.equal(init?.method, "GET");
        const status = statuses[attempts++];
        assert.ok(status);
        return Response.json({ total_count: 0, workflow_runs: [] }, { status });
      },
      async (): Promise<void> => {
        pauses++;
      },
    );
    const outcome = runGuard(client, nowMs, settings);
    if (statuses.at(-1) === 200) assert.equal((await outcome).exitCode, 0);
    else await assert.rejects(outcome, new RegExp(`HTTP ${statuses.at(-1)}$`));
    assert.equal(attempts, statuses.length);
    assert.equal(pauses, statuses.length - 1);
  }
});

test("a gateway failure never replays a GitHub mutation", async (): Promise<void> => {
  const methods: string[] = [];
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (_, init): Promise<Response> => {
      methods.push(String(init?.method));
      return new Response(null, { status: 502 });
    },
    async (): Promise<void> => assert.fail("Unexpected retry"),
  );
  await assert.rejects(client.setVariable("TEST_BUILDER_RUNNER", standard), /PATCH .*HTTP 502/);
  await assert.rejects(client.deleteVariable("UBICLOUD_CAP_TRIPPED_MONTH"), /DELETE .*HTTP 502/);
  await assert.rejects(client.cancelAndRerun(17), /POST .*HTTP 502/);
  assert.deepEqual(methods, ["PATCH", "DELETE", "POST"]);
});

test("GitHub paginates UTC run and all-attempt job inventories, skipping unrelated workflows", async () => {
  const pages: string[] = [];
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (input, init) => {
      const url = new URL(String(input));
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer actions-fixture");
      assert.equal(url.searchParams.get("per_page"), "100");
      const page = url.searchParams.get("page");
      pages.push(`${url.pathname}:${page}`);
      if (url.pathname.endsWith("/actions/workflows/ci.yml/runs")) {
        assert.equal(url.searchParams.get("created"), ">=2026-12-01T00:00:00Z");
        const workflow_runs =
          page === "1"
            ? Array.from({ length: 100 }, (_, i) => ({
                ...ciRun(i + 100),
                path: ".github/workflows/other.yml",
              }))
            : [ciRun(17, "in_progress")];
        return Response.json({ total_count: 101, workflow_runs });
      }
      assert.equal(url.searchParams.get("filter"), "all");
      return Response.json({
        total_count: 101,
        jobs: page === "1" ? Array(100).fill(job(1)) : [queued(300)],
      });
    },
  );
  const result = await runGuard(client, nowMs, guardSettings({}));
  assert.deepEqual(
    pages,
    ["workflows/ci.yml/runs", "runs/17/jobs"].flatMap((path) =>
      [1, 2].map((page) => `/repos/example/repo/actions/${path}:${page}`),
    ),
  );
  assert.equal(result.estimatedMtdUsd, 0.5);
  assert.deepEqual(result.stuckRunIds, [17]);
});

test("large months are split into disjoint search windows instead of losing older runs", async () => {
  const windows: (string | null)[] = [];
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (input) => {
      const url = new URL(String(input));
      if (url.pathname.endsWith("/jobs")) return Response.json({ total_count: 1, jobs: [atCap] });
      assert.equal(url.pathname, "/repos/example/repo/actions/workflows/ci.yml/runs");
      windows.push(url.searchParams.get("created"));
      if (windows.length === 1) return Response.json({ total_count: 1001, workflow_runs: [] });
      const workflow_runs = windows.length === 2 ? [ciRun(17)] : [];
      return Response.json({ total_count: workflow_runs.length, workflow_runs });
    },
  );
  assert.equal((await runGuard(client, nowMs, guardSettings({}))).estimatedMtdUsd, 27.2);
  assert.deepEqual(windows, [
    ">=2026-12-01T00:00:00Z",
    "2026-12-01T00:00:00Z..2026-12-10T06:00:00Z",
    "2026-12-10T06:00:01Z..2026-12-19T12:00:00Z",
  ]);
});

test("variable upsert uses the write credential, cancellation completes before full rerun", async () => {
  const calls: string[] = [];
  let polls = 0;
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (input, init) => {
      const path = new URL(String(input)).pathname.replace("/repos/example/repo/actions/", "");
      calls.push(`${init?.method} ${path}`);
      if (path.startsWith("variables")) {
        assert.equal(new Headers(init?.headers).get("authorization"), "Bearer variable-fixture");
        assert.deepEqual(JSON.parse(String(init?.body)), {
          name: "TEST_BUILDER_RUNNER",
          value: "ubuntu-latest",
        });
        return new Response(null, { status: init?.method === "PATCH" ? 404 : 201 });
      }
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer actions-fixture");
      if (init?.method === "GET")
        return Response.json(
          ++polls === 1
            ? { status: "in_progress" }
            : { status: "completed", conclusion: "cancelled" },
        );
      return new Response(null, { status: 202 });
    },
    async () => {
      calls.push("wait");
    },
  );
  await client.setVariable("TEST_BUILDER_RUNNER", "ubuntu-latest");
  await client.cancelAndRerun(17);
  assert.deepEqual(calls, [
    "PATCH variables/TEST_BUILDER_RUNNER",
    "POST variables",
    "POST runs/17/cancel",
    "GET runs/17",
    "wait",
    "GET runs/17",
    "POST runs/17/rerun",
  ]);
});

test("deleting the budget marker accepts 204 and 404 and surfaces permission failures", async () => {
  const statuses = [204, 404, 403];
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (input, init) => {
      assert.equal(
        new URL(String(input)).pathname,
        "/repos/example/repo/actions/variables/UBICLOUD_CAP_TRIPPED_MONTH",
      );
      assert.equal(init?.method, "DELETE");
      assert.equal(init.body, undefined);
      assert.equal(new Headers(init.headers).get("authorization"), "Bearer variable-fixture");
      const status = statuses.shift();
      assert.ok(status);
      return new Response(null, { status });
    },
  );
  const removeMarker = () => client.deleteVariable("UBICLOUD_CAP_TRIPPED_MONTH");
  await removeMarker();
  await removeMarker();
  await assert.rejects(removeMarker(), /DELETE .* returned HTTP 403/);
  assert.deepEqual(statuses, []);
});

test("failed reads or writes cannot trigger a blind cancellation or disclose credentials", async () => {
  const methods: string[] = [];
  const client = githubClient(
    apiEnv,
    () => nowMs,
    async (_, init) => {
      methods.push(String(init?.method));
      return new Response("variable-fixture actions-fixture", { status: 403 });
    },
  );
  await assert.rejects(runGuard(client, nowMs, settings), {
    message: /^GitHub GET [^ ]+ returned HTTP 403$/,
  });
  await assert.rejects(
    runGuard({ ...client, listMonthlyUsage: async () => usageFor([queued(300)]) }, nowMs, settings),
    { message: /^GitHub PATCH [^ ]+ returned HTTP 403$/ },
  );
  assert.deepEqual(methods, ["GET", "PATCH"]);
  const invalid = githubClient(
    apiEnv,
    () => nowMs,
    async () => Response.json({ total_count: 1, workflow_runs: [] }),
  );
  await assert.rejects(runGuard(invalid, nowMs, settings), /Incomplete/);
  assert.throws(
    () => evaluateJobs([job(1, { started_at: "invalid" })], nowMs, settings),
    /timestamp/,
  );
});

test("a failed month marker alerts but still recovers a stuck run after failover", async () => {
  const result = await exercise([atCap, queued(300, 19)], writeEnv, "UBICLOUD_CAP_TRIPPED_MONTH");
  assert.deepEqual(result.calls, [runnerChange, monthChange, ["recover", 19]]);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /Could not record UBICLOUD_CAP_TRIPPED_MONTH/);
});

test("the API never reruns a completed success or a still-pending cancellation", async () => {
  for (const run of [{ status: "completed", conclusion: "success" }, { status: "in_progress" }]) {
    const posts: string[] = [];
    const client = githubClient(
      apiEnv,
      () => nowMs,
      async (input, init) => {
        if (init?.method === "POST") posts.push(new URL(String(input)).pathname);
        return Response.json(run);
      },
      async () => {},
    );
    await assert.rejects(client.cancelAndRerun(17), /cancellation/i);
    assert.deepEqual(posts, ["/repos/example/repo/actions/runs/17/cancel"]);
  }
});

test("a failed rerun alerts with manual recovery and does not strand the other stuck runs", async () => {
  const result = await exercise([queued(300), queued(310, 21)], writeEnv, 17);
  assert.deepEqual(result.calls, [runnerChange, ["recover", 17], ["recover", 21]]);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /gh run rerun 17/);
});

test("bare ubicloud bills as Standard 2 and participates in queue failover", async () => {
  const labels = ["ubicloud"];
  const result = await exercise([job(60, { labels }), { ...queued(300, 21), labels }]);
  assert.equal(result.microUsd, 1250);
  assert.equal(result.estimatedMtdUsd, 0.00125);
  assert.deepEqual(result.warnings, []);
  assert.deepEqual(result.stuckRunIds, [21]);
  assert.equal(result.tripReason, "stuck-queue");
});

test("read-only budget alerts stop on fallback unless a job is stuck", async () => {
  for (const runner of ["", "ubuntu-latest", standard]) {
    const env = { UBICLOUD_TEST_BUILDER_RUNNER: runner };
    const result = await exercise([atCap], env);
    assert.equal(result.exitCode, runner === standard ? 1 : 0);
    assert.deepEqual(result.calls, []);
    if (runner !== standard)
      assert.match(result.summary, /already on ubuntu-latest.*no action needed/);
    assert.equal((await exercise([atCap, queued(300, 18)], env)).exitCode, 1);
  }
});

function inventory(
  runs: ReturnType<typeof ciRun>[],
  jobs: (id: number) => Response,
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
    const match = /\/actions\/runs\/(\d+)\/jobs$/.exec(url.pathname);
    assert.ok(match);
    assert.equal(url.searchParams.get("filter"), "all");
    const id = Number(match[1]);
    fetched.push(id);
    return jobs(id);
  };
  return { request, fetched };
}

function inventoryPage(body: object, remaining: number): Response {
  return Response.json(body, { headers: { "x-ratelimit-remaining": String(remaining) } });
}

function jobPage(jobs: GuardJob[], remaining = 1000, total = jobs.length): Response {
  return inventoryPage({ total_count: total, jobs }, remaining);
}

test("workflow runs require a non-empty string event before recovery", async (): Promise<void> => {
  for (const event of [undefined, "", 42]) {
    const run = { ...ciRun(17, "queued"), event };
    const request = async (): Promise<Response> =>
      Response.json({ total_count: 1, workflow_runs: [run] });
    await assert.rejects(exercise(request), /Invalid workflow run/);
  }
});

const mergeGroup = ciRun(17, "in_progress", updatedAt, "merge_group");
const skippedGroup =
  "Skipped automatic cancellation for merge_group runs 17. TEST_BUILDER_RUNNER switched to ubuntu-latest; queued merge_group jobs keep their assigned runner until GitHub Merge Queue times them out or an operator manually re-queues them.";
test("a budget-cap trip records the month without cancelling a stuck merge_group", async () => {
  const { request } = inventory([mergeGroup], () => jobPage([atCap, queued(300)]));
  const result = await exercise(request);
  assert.equal(result.tripReason, "budget-cap-85pct");
  assert.deepEqual(result.calls, [runnerChange, monthChange]);
  assert.deepEqual(result.stuckMergeGroupRunIds, [17]);
  assert.ok(result.summary.includes(skippedGroup));
  assert.equal(result.exitCode, 1);
});

test("a stuck merge_group counts toward spend and fails over without cancellation", async (): Promise<void> => {
  const { request } = inventory([mergeGroup], () => jobPage([job(60), queued(300)]));
  const result = await exercise(request);
  assert.equal(result.microUsd, 5000);
  assert.equal(result.tripReason, "stuck-queue");
  assert.deepEqual(result.stuckRunIds, [17]);
  assert.deepEqual(result.calls, [runnerChange]);
  assert.deepEqual(result.stuckMergeGroupRunIds, [17]);
  assert.ok(result.summary.includes(skippedGroup));
  assert.equal(result.exitCode, 1);

  const alert = await exercise(request, {});
  assert.equal(alert.tripReason, "stuck-queue");
  assert.equal(alert.microUsd, 5000);
  assert.deepEqual(alert.calls, []);
  assert.match(alert.summary, /runs: 17.*Read-only alert/su);
  assert.equal(alert.exitCode, 1);
});

test("only the stuck pull_request is recovered alongside a stuck merge_group", async (): Promise<void> => {
  const runs = [mergeGroup, ciRun(18, "queued")];
  const { request } = inventory(runs, (id) => jobPage([queued(300, id)]));
  const result = await exercise(request);
  assert.equal(result.tripReason, "stuck-queue");
  assert.deepEqual(result.stuckRunIds, [17, 18]);
  assert.deepEqual(result.calls, [runnerChange, ["recover", 18]]);
  assert.deepEqual(result.stuckMergeGroupRunIds, [17]);
  assert.ok(result.summary.includes(skippedGroup));
  assert.equal(result.exitCode, 1);
});

test("1,000 settled CI runs need only two job reads for two new runs and one for a later rerun", async () => {
  const ledger: GuardLedger = loadLedger(undefined, nowMs);
  const runs = Array.from({ length: 1002 }, (_, i) =>
    ciRun(i + 1, "completed", i < 500 ? "2026-12-04T01:00:00Z" : updatedAt),
  );
  for (const run of runs.slice(0, 1000)) {
    ledger.settledRuns[run.id] = {
      updatedAt: run.updated_at,
      microUsd: 1250,
      warnings: run.id === 1 ? ["cached warning"] : [],
    };
  }
  const { request, fetched } = inventory(runs, (id) =>
    jobPage(Array.from({ length: id === 1 ? 2 : 1 }, () => job(60, { run_id: id }))),
  );
  const client = githubClient(apiEnv, () => nowMs, request);
  const first = await runGuard(client, nowMs, settings, ledger);
  assert.deepEqual(fetched, [1002, 1001]);
  assert.equal(first.microUsd, 1_260_000);
  assert.equal(first.estimatedMtdUsd, 1.26);
  assert.deepEqual(first.warnings, ["cached warning"]);
  assert.equal(first.partialBackfill, false);
  assert.equal(Object.keys(first.ledger.settledRuns).length, 1002);
  const unchanged = await runGuard(client, nowMs, settings, first.ledger);
  assert.deepEqual(fetched, [1002, 1001]);
  assert.ok(runs[0]);
  runs[0].updated_at = "2026-12-19T01:00:00Z";
  const rerun = await runGuard(client, nowMs, settings, unchanged.ledger);
  assert.deepEqual(fetched, [1002, 1001, 1]);
  assert.equal(rerun.microUsd, 1_268_750);
  assert.deepEqual(rerun.warnings, []);
  assert.deepEqual(rerun.ledger.settledRuns[1], {
    updatedAt: runs[0].updated_at,
    microUsd: 10000,
    warnings: [],
  });
});

test("active runs precede newest backfill, the floor stops reads, and an alert saves progress", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "guard-ledger-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "guard-ledger", "ledger.json");
  const summary = join(root, "summary.md");
  const runs = [
    ciRun(21, "completed", "2026-12-02T00:00:00Z"),
    ciRun(5),
    ciRun(6, "queued"),
    ciRun(7, "in_progress"),
  ];
  const { request, fetched } = inventory(runs, (id) => {
    if (id === 6) return jobPage([queued(300, id)], 201);
    if (id === 7)
      return jobPage(
        [job(61, { run_id: id, status: "in_progress", completed_at: null, conclusion: null })],
        200,
      );
    return jobPage([job(60, { run_id: id })], 199);
  });
  const env = {
    ...apiEnv,
    CAP_GUARD_GH_TOKEN: "",
    UBICLOUD_GUARD_LEDGER_IN: path,
    UBICLOUD_GUARD_LEDGER_OUT: path,
    GITHUB_STEP_SUMMARY: summary,
  };
  assert.equal(await main(env, () => nowMs, request), 1);
  assert.deepEqual(fetched, [6, 7, 5]);
  assert.match(readFileSync(summary, "utf8"), /stuck-queue.*0\.01500.*Partial backfill.*runs: 6/s);
  const saved = loadLedger(path, nowMs);
  assert.deepEqual(saved.settledRuns, { 5: { updatedAt, microUsd: 5000, warnings: [] } });
  const next = inventory(runs, (id) => jobPage([job(60, { run_id: id })]));
  const resumed = await runGuard(
    githubClient(env, () => nowMs, next.request),
    nowMs,
    guardSettings(env),
    saved,
  );
  assert.deepEqual(next.fetched, [6, 7, 21]);
  assert.equal(resumed.partialBackfill, false);
  assert.deepEqual(Object.keys(resumed.ledger.settledRuns), ["5", "21"]);
});

test("the soft deadline atomically saves settled runs and the next tick finishes the ledger", async (t): Promise<void> => {
  const root = mkdtempSync(join(tmpdir(), "guard-ledger-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "ledger.json");
  const original = join(root, "original.json");
  const summary = join(root, "summary.md");
  const initial = JSON.stringify(loadLedger(undefined, nowMs));
  writeFileSync(path, initial);
  // In-place writes would also overwrite the previous ledger through this hard link.
  linkSync(path, original);
  const env = {
    ...apiEnv,
    ...priorTrip,
    UBICLOUD_SOFT_DEADLINE_SECONDS: "1",
    UBICLOUD_GUARD_LEDGER_IN: path,
    UBICLOUD_GUARD_LEDGER_OUT: path,
    GITHUB_STEP_SUMMARY: summary,
  };
  let elapsed = 0;
  const runs = [ciRun(1), ciRun(2)];
  const first = inventory(runs, (id) => {
    elapsed += 1000;
    return jobPage([job(60, { run_id: id })]);
  });
  assert.equal(await main(env, () => nowMs + elapsed, first.request), 0);
  assert.deepEqual(first.fetched, [2]);
  assert.equal(readFileSync(original, "utf8"), initial);
  assert.match(
    readFileSync(summary, "utf8"),
    /Partial backfill.*soft deadline.*1s.*restoration is paused/s,
  );
  const saved = loadLedger(path, nowMs);
  assert.deepEqual(saved.settledRuns, { 2: { updatedAt, microUsd: 5000, warnings: [] } });

  const next = inventory(runs, (id) => jobPage([job(60, { run_id: id })]));
  const resumed = await runGuard(
    githubClient(apiEnv, () => nowMs, next.request),
    nowMs,
    settings,
    saved,
  );
  assert.deepEqual(next.fetched, [1]);
  assert.equal(resumed.partialBackfill, false);
  assert.equal(resumed.microUsd, 10000);
  assert.deepEqual(Object.keys(resumed.ledger.settledRuns), ["1", "2"]);
});

test("a deadline between job pages leaves the run unsettled and blocks restoration", async (): Promise<void> => {
  let elapsed = 0;
  const { request, fetched } = inventory([ciRun(9)], (id) => {
    elapsed = 360000;
    return jobPage([job(60, { run_id: id })], 1000, 2);
  });
  const client = githubClient(apiEnv, () => nowMs + elapsed, request);
  const result = await runGuard(client, nowMs, guardSettings(priorTrip));
  assert.deepEqual(fetched, [9]);
  assert.equal(result.partialBackfill, true);
  assert.equal(result.restore, false);
  assert.deepEqual(result.ledger.settledRuns, {});
});

test("low quota on the summary still checks active reruns and reuses unchanged costs", async () => {
  const previous = loadLedger(undefined, nowMs);
  const entry = { updatedAt, microUsd: 1250, warnings: [] };
  previous.settledRuns[1] = entry;
  previous.settledRuns[2] = entry;
  const { request, fetched } = inventory(
    [ciRun(1), ciRun(2, "in_progress"), ciRun(3)],
    (id) => Response.json({ total_count: 1, jobs: [queued(300, id)] }),
    199,
  );
  const result = await runGuard(
    githubClient(apiEnv, () => nowMs, request),
    nowMs,
    guardSettings({}),
    previous,
  );
  assert.deepEqual(fetched, [2]);
  assert.deepEqual(result.stuckRunIds, [2]);
  assert.equal(result.microUsd, 1250);
  assert.deepEqual(result.ledger.settledRuns, { 1: entry });
  assert.equal(result.partialBackfill, true);
});

test("the 200-request backfill cap pauses restoration and resumes on the next tick", async () => {
  const runs = Array.from({ length: 201 }, (_, i) => ciRun(i + 1));
  const { request, fetched } = inventory(runs, (id) => jobPage([job(60, { run_id: id })]));
  const prior = guardSettings(priorTrip);
  const client = githubClient(apiEnv, () => nowMs, request);
  const result = await runGuard(client, nowMs, prior);
  assert.equal(fetched.length, 200);
  assert.equal(result.exitCode, 0);
  assert.equal(result.partialBackfill, true);
  assert.equal(result.restore, false);
  assert.match(result.summary, /Partial backfill/);
  assert.equal(Object.keys(result.ledger.settledRuns).length, 200);
  const resumed = await runGuard(client, nowMs, settings, result.ledger);
  assert.equal(fetched.length, 201);
  assert.equal(resumed.partialBackfill, false);
  assert.equal(resumed.microUsd, 1_005_000);
});

test("backfill retries respect the deadline, quota floor and 200-request cap", async (): Promise<void> => {
  for (const limit of ["deadline", "quota", "requests"]) {
    let elapsed = 0;
    const count = limit === "requests" ? 200 : 1;
    const runs = Array.from({ length: count }, (_, index) => ciRun(index + 1));
    const { request, fetched } = inventory(runs, (id) => {
      if (id > 1) return jobPage([job(60, { run_id: id })]);
      return new Response(null, {
        status: 503,
        headers: { "x-ratelimit-remaining": limit === "quota" ? "199" : "500" },
      });
    });
    const client = githubClient(
      apiEnv,
      () => nowMs + elapsed,
      request,
      async (): Promise<void> => {
        if (limit === "deadline") elapsed += 360000;
      },
    );
    const result = await runGuard(client, nowMs, settings);
    assert.equal(fetched.length, count, limit);
    assert.equal(result.partialBackfill, true, limit);
    assert.equal(Object.keys(result.ledger.settledRuns).length, count - 1, limit);
    assert.equal(result.ledger.settledRuns[1], undefined, limit);
  }
});

test("configured floor prevents another page without settling a partial job inventory", async () => {
  const { request, fetched } = inventory([ciRun(9)], (id) =>
    jobPage([job(60, { run_id: id })], 249, 2),
  );
  const config = guardSettings({ UBICLOUD_MIN_RATELIMIT_REMAINING: "250" });
  const client = githubClient(apiEnv, () => nowMs, request);
  const result = await runGuard(client, nowMs, config);
  assert.deepEqual(fetched, [9]);
  assert.equal(result.partialBackfill, true);
  assert.deepEqual(result.ledger.settledRuns, {});
});

test("invalid, corrupt or prior-month ledgers reset as a whole", (t) => {
  const root = mkdtempSync(join(tmpdir(), "guard-ledger-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const path = join(root, "ledger.json");
  const entry = { updatedAt, microUsd: 1250, warnings: [] };
  const valid = { version: 1, month: "2026-12", settledRuns: { 1: entry } };
  const empty = { version: 1, month: "2026-12", settledRuns: {} };
  for (const raw of [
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
      { extra: 1 },
    ].map((bad) =>
      JSON.stringify({ ...valid, settledRuns: { 1: entry, 2: { ...entry, ...bad } } }),
    ),
  ]) {
    writeFileSync(path, raw);
    assert.deepEqual(loadLedger(path, nowMs), empty);
  }
});

test("three historical 503 responses fail the guard but atomically retain the first settled run", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "guard-retry-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const output = join(root, "ledger.json"),
    original = join(root, "original"),
    summary = join(root, "summary");
  writeFileSync(output, "prior");
  linkSync(output, original);
  const { request, fetched } = inventory(
    [ciRun(1, "completed", "2026-12-19T00:00:00Z"), ciRun(2)],
    (id) => (id === 1 ? jobPage([job(60, { run_id: id })]) : new Response(null, { status: 503 })),
  );
  const code = await main(
    { ...apiEnv, UBICLOUD_GUARD_LEDGER_OUT: output, GITHUB_STEP_SUMMARY: summary },
    () => nowMs,
    request,
    async () => {},
  );
  assert.equal(code, 1);
  assert.deepEqual(fetched, [1, 2, 2, 2]);
  assert.equal(readFileSync(original, "utf8"), "prior");
  assert.deepEqual(Object.keys(loadLedger(output, nowMs).settledRuns), ["1"]);
  assert.match(readFileSync(summary, "utf8"), /guard failed.*HTTP 503.*Saved partial ledger/s);
});
