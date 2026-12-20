import assert from "node:assert/strict";
import { test } from "node:test";
import {
  evaluateGuard,
  githubClient,
  guardSettings,
  runGuard,
  type GitHubGuardClient,
  type GuardJob,
} from "./runner-cap-guard.ts";

const nowMs = Date.parse("2026-12-19T12:00:00Z");
const standard = "ubicloud-standard-8";
const runnerChange = ["TEST_BUILDER_RUNNER", "ubuntu-latest"];
const monthChange = ["UBICLOUD_CAP_TRIPPED_MONTH", "2026-12"];
const writeEnv = { CAP_GUARD_GH_TOKEN: "variable-fixture", UBICLOUD_TEST_BUILDER_RUNNER: standard };
const apiEnv = { ...writeEnv, GITHUB_REPOSITORY: "example/repo", GITHUB_TOKEN: "actions-fixture" };
const settings = guardSettings(writeEnv);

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

async function exercise(jobs: GuardJob[], env: NodeJS.ProcessEnv = writeEnv) {
  const calls: (string | number)[][] = [];
  const client: GitHubGuardClient = {
    async listJobs(now) {
      assert.equal(now, nowMs);
      return jobs;
    },
    async setVariable(name, value) {
      calls.push([name, value]);
    },
    async deleteVariable(name) {
      calls.push(["delete", name]);
    },
    async cancelAndRerun(runId) {
      calls.push(["recover", runId]);
    },
  };
  const result = await runGuard(client, nowMs, guardSettings(env));
  return { ...result, calls };
}

test("rounds each started job up separately, including partial minutes and active jobs", () => {
  const cost = (...jobs: GuardJob[]) => evaluateGuard(jobs, nowMs, settings).estimatedMtdUsd;
  for (const seconds of [0, 1, 60]) assert.equal(cost(job(seconds)), 0.005);
  assert.equal(cost(job(61)), 0.01);
  assert.equal(cost(job(1), job(1)), 0.01);
  const active = job(61, { status: "in_progress", completed_at: null, conclusion: null });
  assert.equal(cost(active), 0.01);
  assert.equal(evaluateGuard([active], nowMs - 1000, settings).estimatedMtdUsd, 0.005);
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
      const result = evaluateGuard([job(60, { labels })], nowMs, settings);
      assert.equal(result.estimatedMtdUsd, rate);
      assert.deepEqual(result.warnings, []);
    }
  }
  const unknown = evaluateGuard([job(60, { labels: ["ubicloud-standard-80"] })], nowMs, settings);
  assert.equal(unknown.estimatedMtdUsd, 0.01);
  assert.match(unknown.warnings.join(" "), /Unknown Ubicloud.*0\.010/);
  const hosted = evaluateGuard(
    [{ ...queued(900), labels: ["ubuntu-latest"] }, job(80, { labels: ["ubuntu-latest"] })],
    nowMs,
    settings,
  );
  assert.equal(hosted.estimatedMtdUsd, 0);
  assert.equal(hosted.tripReason, null);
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

test("read-only mode alerts on either trip, never mutates, and reports healthy spend", async () => {
  for (const trigger of [atCap, queued(300)]) {
    const result = await exercise([trigger], {});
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

test("only a prior UTC budget trip restores the preferred runner below half the cap", async () => {
  const prior = {
    ...writeEnv,
    UBICLOUD_TEST_BUILDER_RUNNER: "ubuntu-latest",
    UBICLOUD_PREFERRED_RUNNER: standard,
    UBICLOUD_CAP_TRIPPED_MONTH: "2026-11",
  };
  const restored = await exercise([job(3199 * 60)], prior);
  assert.deepEqual(restored.calls, [
    ["TEST_BUILDER_RUNNER", standard],
    ["delete", "UBICLOUD_CAP_TRIPPED_MONTH"],
  ]);
  for (const override of [
    { UBICLOUD_CAP_TRIPPED_MONTH: "" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "2026-12" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "2027-01" },
    { UBICLOUD_CAP_TRIPPED_MONTH: "invalid" },
    { CAP_GUARD_GH_TOKEN: "" },
    { UBICLOUD_PREFERRED_RUNNER: "" },
    { UBICLOUD_PREFERRED_RUNNER: "other" },
    { UBICLOUD_TEST_BUILDER_RUNNER: "manual" },
  ]) {
    assert.deepEqual((await exercise([], { ...prior, ...override })).calls, []);
  }
  assert.deepEqual((await exercise([job(3200 * 60)], prior)).calls, []);
  assert.deepEqual((await exercise([queued(300)], prior)).calls, [runnerChange, ["recover", 17]]);
  const rollover = evaluateGuard(
    [],
    Date.parse("2026-12-31T19:00:00-05:00"),
    guardSettings({ ...prior, UBICLOUD_CAP_TRIPPED_MONTH: "2026-12" }),
  );
  assert.equal(rollover.currentMonth, "2027-01");
  assert.equal(rollover.restore, true);
});

test("numeric overrides are validated before decisions", () => {
  for (const name of [
    "UBICLOUD_MONTHLY_CAP_USD",
    "UBICLOUD_GUARD_FRACTION",
    "UBICLOUD_STUCK_QUEUE_SECONDS",
  ]) {
    for (const value of [
      "",
      " ",
      "0",
      "-1",
      "NaN",
      "Infinity",
      "0x10",
      "5seconds",
      "9".repeat(400),
    ]) {
      assert.throws(() => guardSettings({ [name]: value }), new RegExp(name));
    }
  }
  assert.throws(() => guardSettings({ UBICLOUD_GUARD_FRACTION: "1.1" }), /FRACTION/);
  assert.throws(() => guardSettings({ UBICLOUD_STUCK_QUEUE_SECONDS: "0.1" }), /SECONDS/);
  const custom = guardSettings({
    UBICLOUD_MONTHLY_CAP_USD: "1",
    UBICLOUD_GUARD_FRACTION: "0.5",
    UBICLOUD_STUCK_QUEUE_SECONDS: "20",
  });
  assert.equal(evaluateGuard([job(100 * 60)], nowMs, custom).tripReason, "budget-cap-85pct");
  assert.equal(evaluateGuard([queued(20)], nowMs, custom).tripReason, "stuck-queue");
});

test("GitHub paginates UTC run and all-attempt job inventories, skipping unrelated workflows", async () => {
  const pages: string[] = [];
  const client = githubClient(apiEnv, async (input, init) => {
    const url = new URL(String(input));
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer actions-fixture");
    assert.equal(url.searchParams.get("per_page"), "100");
    const page = url.searchParams.get("page");
    pages.push(`${url.pathname}:${page}`);
    if (url.pathname.endsWith("/actions/workflows/ci.yml/runs")) {
      assert.equal(url.searchParams.get("created"), ">=2026-12-01T00:00:00Z");
      const workflow_runs =
        page === "1"
          ? Array.from({ length: 100 }, (_, i) => ({ id: i + 100, name: "Other" }))
          : [{ id: 17, path: ".github/workflows/ci.yml" }];
      return Response.json({ total_count: 101, workflow_runs });
    }
    assert.equal(url.searchParams.get("filter"), "all");
    return Response.json({
      total_count: 101,
      jobs: page === "1" ? Array(100).fill(job(1)) : [queued(300)],
    });
  });
  const jobs = await client.listJobs(nowMs);
  assert.deepEqual(
    pages,
    ["workflows/ci.yml/runs", "runs/17/jobs"].flatMap((path) =>
      [1, 2].map((page) => `/repos/example/repo/actions/${path}:${page}`),
    ),
  );
  const result = evaluateGuard(jobs, nowMs, settings);
  assert.equal(result.estimatedMtdUsd, 0.5);
  assert.deepEqual(result.stuckRunIds, [17]);
});

test("large months are split into disjoint search windows instead of losing older runs", async () => {
  const windows: (string | null)[] = [];
  const client = githubClient(apiEnv, async (input) => {
    const url = new URL(String(input));
    if (url.pathname.endsWith("/jobs")) return Response.json({ total_count: 1, jobs: [atCap] });
    assert.equal(url.pathname, "/repos/example/repo/actions/workflows/ci.yml/runs");
    windows.push(url.searchParams.get("created"));
    if (windows.length === 1) return Response.json({ total_count: 1001, workflow_runs: [] });
    const workflow_runs = windows.length === 2 ? [{ id: 17, name: "Validate changes" }] : [];
    return Response.json({ total_count: workflow_runs.length, workflow_runs });
  });
  assert.deepEqual(await client.listJobs(nowMs), [atCap]);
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
  const client = githubClient(apiEnv, async (input, init) => {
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
  });
  const removeMarker = () => client.deleteVariable("UBICLOUD_CAP_TRIPPED_MONTH");
  await removeMarker();
  await removeMarker();
  await assert.rejects(removeMarker(), /DELETE .* returned HTTP 403/);
  assert.deepEqual(statuses, []);
});

test("failed reads or writes cannot trigger a blind cancellation or disclose credentials", async () => {
  const methods: string[] = [];
  const client = githubClient(apiEnv, async (_, init) => {
    methods.push(String(init?.method));
    return new Response("variable-fixture actions-fixture", { status: 403 });
  });
  await assert.rejects(runGuard(client, nowMs, settings), {
    message: /^GitHub GET [^ ]+ returned HTTP 403$/,
  });
  await assert.rejects(
    runGuard({ ...client, listJobs: async () => [queued(300)] }, nowMs, settings),
    { message: /^GitHub PATCH [^ ]+ returned HTTP 403$/ },
  );
  assert.deepEqual(methods, ["GET", "PATCH"]);
  const invalid = githubClient(apiEnv, async () =>
    Response.json({ total_count: 1, workflow_runs: [] }),
  );
  await assert.rejects(invalid.listJobs(nowMs), /Incomplete/);
  assert.throws(
    () => evaluateGuard([job(1, { started_at: "invalid" })], nowMs, settings),
    /timestamp/,
  );
});

test("a failed month marker alerts but still recovers a stuck run after failover", async () => {
  const calls: string[] = [];
  const result = await runGuard(
    {
      async listJobs() {
        return [atCap, queued(300, 19)];
      },
      async setVariable(name) {
        calls.push(name);
        if (name === "UBICLOUD_CAP_TRIPPED_MONTH") throw new Error("unavailable");
      },
      async deleteVariable() {
        assert.fail("Failover must not delete the budget marker");
      },
      async cancelAndRerun(id) {
        calls.push(`rerun ${id}`);
      },
    },
    nowMs,
    settings,
  );
  assert.deepEqual(calls, ["TEST_BUILDER_RUNNER", "UBICLOUD_CAP_TRIPPED_MONTH", "rerun 19"]);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /Could not record UBICLOUD_CAP_TRIPPED_MONTH/);
});

test("the API never reruns a completed success or a still-pending cancellation", async () => {
  for (const run of [{ status: "completed", conclusion: "success" }, { status: "in_progress" }]) {
    const posts: string[] = [];
    const client = githubClient(
      apiEnv,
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
  const attempted: number[] = [];
  const result = await runGuard(
    {
      async listJobs() {
        return [queued(300), queued(310, 21)];
      },
      async setVariable() {},
      async deleteVariable() {
        assert.fail("Queue recovery must not delete the budget marker");
      },
      async cancelAndRerun(id) {
        attempted.push(id);
        if (id === 17) throw new Error("pending cancellation");
      },
    },
    nowMs,
    settings,
  );
  assert.deepEqual(attempted, [17, 21]);
  assert.equal(result.exitCode, 1);
  assert.match(result.summary, /gh run rerun 17/);
});
