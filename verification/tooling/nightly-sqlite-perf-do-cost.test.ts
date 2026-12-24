import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  assertQueryPlanHasNoForbiddenScan,
  assertScalingWithinBudget,
  assertRowBudget,
  runBoardInboxProbeOnSyntheticSchema,
  runBenchmarks,
  evaluateSamples,
  postsByThreadSql,
  requestLogPruneSql,
  runBoundedPruneProbeOnSyntheticSql,
} from "./nightly-sqlite-perf-do-cost.ts";

const fixture = runBenchmarks({
  smallRows: 20,
  rows: 200,
  skipWorkerd: true,
  enforceLatencyBudget: false,
});

test("real migration histories and shipped queries run locally without workerd", async (): Promise<void> => {
  const report = await fixture;
  assert.deepEqual(report.violations, []);
  assert.deepEqual(report.rowsReadRatios, {});
  assert.deepEqual(
    report.samples.map((sample) => sample.rows),
    [20, 200],
  );
  const requestLog = readFileSync(
    new URL("../../crates/fleet-runtime/src/workspace_request_log.rs", import.meta.url),
    "utf8",
  );
  for (const { native, workerd, state_5 } of report.samples) {
    assert.equal(workerd, undefined);
    assert.equal(state_5.lookups, 200);
    assert.equal(native.probes.drain?.rowCount, 22);
    assert.equal(native.probes.threads_after_cursor?.rowCount, 10);
    assert.ok(native.migrations.central.length >= 37);
    assert.ok(native.migrations.kek_ledger.length >= 2);
    assert.ok(native.migrations.workspace.length >= 3);
    assert.equal(native.probes.posts_by_thread?.rowCount, 10);
    if (requestLog.includes("DELETE FROM workspace_request_log WHERE created_at<=?")) {
      assert.equal(
        native.workspace_request_log_prune_probe,
        "pending_pr1_bounded_request_log_prune",
      );
      assert.equal(native.probes.prune, undefined);
    } else {
      assert.equal(native.workspace_request_log_prune_probe, "measured");
      assert.equal(native.probes.prune?.rowsWritten, Math.min(64, native.rows));
    }
    assert.equal(native.probes.threads_by_activity?.rowCount, 10);
    assert.equal(
      native.probes.board_inbox !== undefined,
      native.board_inbox_indexed_probe === "measured",
    );
  }
});

test("overlapping inbox targets seek each page without sorting their histories", async (): Promise<void> => {
  const { first, cursor } = await runBoardInboxProbeOnSyntheticSchema(200);
  for (const page of [first, cursor]) {
    assert.equal(page.rowCount, 10);
    assert.equal(page.plan.filter((line) => line.includes("post_addressees_by_target")).length, 2);
    assert.ok(page.plan.every((line) => !/^SCAN (?:p|workspace_posts)\b/.test(line)));
  }
});

test("table and full index scans fail even when the table has an alias", (): void => {
  for (const step of [
    "SCAN workspace_posts",
    "SCAN threads",
    "SCAN p USING INDEX posts_by_thread",
    "SCAN a",
    "SCAN json_each VIRTUAL TABLE INDEX 1:",
  ]) {
    assert.throws(() => assertQueryPlanHasNoForbiddenScan([step]), /SCAN/);
  }
  assert.doesNotThrow(() =>
    assertQueryPlanHasNoForbiddenScan([
      "SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)",
    ]),
  );
  assert.throws(() => assertQueryPlanHasNoForbiddenScan([]));
});

test("the scaling budget rejects linear work, a doubled cost and a missing baseline", (): void => {
  assert.equal(assertScalingWithinBudget(100, 125), 1.25);
  for (const [small, large] of [
    [100, 5000],
    [100, 200],
    [0, 1],
    [1, Number.NaN],
  ] as const) {
    assert.throws(() => assertScalingWithinBudget(small, large));
  }
});

test("the prune allowance cannot mask a read regression", (): void => {
  assert.doesNotThrow(() => assertRowBudget("prune", 256, 64));
  assert.doesNotThrow(() => assertRowBudget("prune", 320, 256));
  assert.doesNotThrow(() => assertRowBudget("board_inbox_cursor", 400, 0));
  assert.throws(() => assertRowBudget("prune", 321, 64));
  assert.throws(() => assertRowBudget("prune", 256, 257));
  assert.throws(() => assertRowBudget("posts_by_thread", 251, 0));
  assert.throws(() => assertRowBudget("board_inbox", 401, 0));
});

test("ordinary Rust literals retain the shipped numbered bindings", (): void => {
  const owner = "const POSTS_DESCENDING_FIRST_PAGE_SQL: &str = ";
  const continued = [
    '"\\',
    "  SELECT post_id \\",
    '    FROM workspace_posts WHERE thread_id=?1 LIMIT ?2";',
  ].join("\n");
  assert.equal(
    postsByThreadSql(owner + continued),
    "SELECT post_id FROM workspace_posts WHERE thread_id=?1 LIMIT ?2",
  );
  assert.throws(() => postsByThreadSql(owner + '"";'));
  assert.throws(() => postsByThreadSql([owner + continued, owner + continued].join("\n")));
  assert.throws(() => postsByThreadSql('const SOMETHING_ELSE: &str = "SELECT 1";'));
});

test("only the known unbounded prune is pending and a bounded fixture deletes at most 64 rows", async (): Promise<void> => {
  const rust = (sql: string): string =>
    `pub fn retain_workspace_request() {\n    sql: "${sql}",\n}`;
  const legacy = "DELETE FROM workspace_request_log WHERE created_at<=?";
  assert.equal(requestLogPruneSql(rust(legacy)), undefined);
  assert.throws(() => requestLogPruneSql(""));
  const bounded = `DELETE FROM workspace_request_log WHERE rowid IN (
    SELECT rowid FROM workspace_request_log WHERE created_at <= ?
    ORDER BY created_at ASC LIMIT 64
  )`;
  assert.throws(() => requestLogPruneSql(rust(bounded.replace("LIMIT 64", "LIMIT 640"))));
  const sql = requestLogPruneSql(rust(bounded));
  assert.equal(sql, bounded);
  const result = await runBoundedPruneProbeOnSyntheticSql(sql, 200);
  assert.equal(result.rowsWritten, 64);
  assert.ok(result.plan.some((step) => step.includes("COVERING INDEX request_log_age")));
  await assert.rejects(runBoundedPruneProbeOnSyntheticSql(legacy, 200), /prune count/);
});

test("disabling latency enforcement leaves the observation and all other violations intact", async (): Promise<void> => {
  const [small, large] = (await fixture).samples;
  const query = small.native.probes.posts_by_thread;
  assert.ok(query);
  const baseline = {
    ...small,
    state_5: { ...small.state_5, elapsedMs: 1 },
    workerd: { ...small.native, probes: { posts_by_thread: { ...query, rowsRead: 10 } } },
  };
  const slow = {
    ...large,
    state_5: { ...large.state_5, elapsedMs: 7 },
    workerd: { ...large.native, probes: { posts_by_thread: { ...query, rowsRead: 10 } } },
  };
  const latency = "Active-thread latency exceeded its budget";
  const timed = evaluateSamples([baseline, slow], true);
  assert.deepEqual(timed.violations, [latency]);
  const untimed = evaluateSamples([baseline, slow], false);
  assert.deepEqual(untimed.violations, []);
  assert.equal(untimed.lookupLatencyRatio, 7);
  assert.equal(untimed.lookupBudgetMs, 2);
  assert.deepEqual(untimed.samples, timed.samples);

  const broken = {
    ...query,
    plan: ["SCAN workspace_posts", "SCAN m USING INDEX slow_path"],
    rowCount: 1,
    rowsRead: 500,
    rowsWritten: 1,
    elapsedMs: 5,
  };
  const report = evaluateSamples(
    [baseline, { ...slow, workerd: { ...slow.workerd, probes: { posts_by_thread: broken } } }],
    false,
  );
  assert.ok(!report.violations.includes(latency));
  for (const reason of [
    "Unexplained SCAN workspace_posts",
    "SCAN m USING INDEX slow_path",
    "Missing SEARCH",
    "Expected 10 rows",
    "read 500",
    "Scaling budget failed",
  ]) {
    assert.ok(
      report.violations.some((message) => message.includes(reason)),
      reason,
    );
  }
  assert.equal(report.rowsReadRatios.posts_by_thread, 50);
  assert.deepEqual(report.samples[1].workerd?.probes.posts_by_thread, broken);
  assert.deepEqual(report.samples[0], baseline);
  assert.deepEqual(report.samples[1].native, large.native);
});
