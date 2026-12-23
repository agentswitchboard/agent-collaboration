import assert from "node:assert/strict";
import { test } from "node:test";
import {
  assertQueryPlanHasNoForbiddenScan,
  assertScalingWithinBudget,
  assertRowBudget,
  runBoardInboxProbeOnSyntheticSchema,
  runBenchmarks,
} from "./nightly-sqlite-perf-do-cost.ts";

test("real migration histories and shipped queries run locally without workerd", async (): Promise<void> => {
  const report = await runBenchmarks({ smallRows: 20, rows: 200, skipWorkerd: true });
  assert.deepEqual(report.violations, []);
  assert.deepEqual(report.rowsReadRatios, {});
  assert.deepEqual(
    report.samples.map((sample) => sample.rows),
    [20, 200],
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
    assert.equal(native.probes.prune?.rowsWritten, Math.min(64, native.rows));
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
