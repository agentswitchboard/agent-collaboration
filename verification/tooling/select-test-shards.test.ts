import assert from "node:assert/strict";
import { test } from "node:test";
import {
  countMatchingTestsByPackage,
  type NextestList,
  parseRequestedPackages,
  resolveCargoRunner,
  selectTestShards,
} from "./select-test-shards.ts";

const compileOnly = new Set(["codex-router-ux-prototype"]);

test("Cargo runner defaults to cargo and accepts only exact executable names", () => {
  for (const value of [undefined, "", "cargo"]) assert.equal(resolveCargoRunner(value), "cargo");
  assert.equal(resolveCargoRunner("mbx"), "mbx");
  for (const value of ["rustc", " mbx ", "MBX"])
    assert.throws(() => resolveCargoRunner(value), /CI_CARGO_RUNNER/, value);
});

function suite(
  packageName: string,
  matches: number,
  mismatches = 0,
): NextestList["rust-suites"][string] {
  const testcases: NextestList["rust-suites"][string]["testcases"] = {};
  for (let index = 0; index < matches; index += 1) {
    testcases[`case_${index}`] = { "filter-match": { status: "matches" } };
  }
  for (let index = 0; index < mismatches; index += 1) {
    testcases[`skipped_${index}`] = { "filter-match": { status: "mismatch" } };
  }
  return { "package-name": packageName, testcases };
}

test("matching tests are counted per package across binaries, keeping empty packages", (): void => {
  const counts = countMatchingTestsByPackage({
    "rust-suites": {
      "codex-router-cli": suite("codex-router-cli", 2, 3),
      "codex-router-cli::integration": suite("codex-router-cli", 1),
      "codex-router-ux-prototype::bin": suite("codex-router-ux-prototype", 0),
    },
  });
  assert.deepEqual(Object.fromEntries(counts), {
    "codex-router-cli": 3,
    "codex-router-ux-prototype": 0,
  });
});

test("shards never outnumber the matching tests", (): void => {
  for (const [total, maxShards, expected] of [
    [1, 2, [1]],
    [2, 3, [1, 2]],
    [5, 3, [1, 2, 3]],
    [400, 2, [1, 2]],
    [400, 4, [1, 2, 3, 4]],
    [3, 4, [1, 2, 3]],
  ] as const) {
    const selection = selectTestShards({
      mode: "scoped",
      maxShards,
      matchingTestsByPackage: new Map([["codex-router-cli", total]]),
      cutoverTestCount: undefined,
      compileOnly,
    });
    assert.deepEqual(selection, {
      kind: "shards",
      shards: expected,
      shardCount: expected.length,
      cutoverShard: undefined,
    });
  }
});

test("full runs select up to six non-empty shards and keep the cutover on shard 2", (): void => {
  for (const [total, expected] of [
    [5, [1, 2, 3, 4, 5]],
    [6, [1, 2, 3, 4, 5, 6]],
    [7, [1, 2, 3, 4, 5, 6]],
  ] as const) {
    const selection = selectTestShards({
      mode: "full",
      maxShards: 6,
      matchingTestsByPackage: new Map([["codex-router-cli", total]]),
      cutoverTestCount: 1,
      compileOnly,
    });
    assert.deepEqual(selection, {
      kind: "shards",
      shards: expected,
      shardCount: expected.length,
      cutoverShard: 2,
    });
  }
});

test("variants-cycles owns architecture even when nextest omits the filtered suite", (): void => {
  const architecture = "workspace-architecture-check";
  const input = {
    mode: "scoped",
    maxShards: 4,
    requestedPackages: [architecture],
    cutoverTestCount: undefined,
    compileOnly,
  } as const;
  for (const counts of [new Map<string, number>(), new Map([[architecture, 0]])]) {
    assert.deepEqual(selectTestShards({ ...input, matchingTestsByPackage: counts }), {
      kind: "no_runnable_tests",
    });
  }
  assert.equal(
    selectTestShards({ ...input, matchingTestsByPackage: new Map([[architecture, 1]]) }).kind,
    "refused",
  );
});

test("shard limits above six are refused even for a small selection", (): void => {
  const selection = selectTestShards({
    mode: "full",
    maxShards: 7,
    matchingTestsByPackage: new Map([["codex-router-cli", 1]]),
    cutoverTestCount: undefined,
    compileOnly,
  });
  assert.deepEqual(selection, { kind: "refused", reason: "invalid shard limit 7" });
});

test("the cutover keeps shard 2 when it exists and moves to shard 1 otherwise", (): void => {
  const cutoverShardFor = (total: number): number | undefined => {
    const selection = selectTestShards({
      mode: "scoped",
      maxShards: 3,
      matchingTestsByPackage: new Map([["codex-router-cli", total]]),
      cutoverTestCount: 1,
      compileOnly,
    });
    assert.equal(selection.kind, "shards");
    return selection.kind === "shards" ? selection.cutoverShard : undefined;
  };
  assert.equal(cutoverShardFor(1), 1);
  assert.equal(cutoverShardFor(50), 2);
});

test("a compile-only selection skips the shards; a full run never may", (): void => {
  const matchingTestsByPackage = new Map([["codex-router-ux-prototype", 0]]);
  assert.deepEqual(
    selectTestShards({
      mode: "scoped",
      maxShards: 2,
      matchingTestsByPackage,
      cutoverTestCount: undefined,
      compileOnly,
    }),
    { kind: "no_runnable_tests" },
  );
  assert.equal(
    selectTestShards({
      mode: "full",
      maxShards: 2,
      matchingTestsByPackage,
      cutoverTestCount: undefined,
      compileOnly,
    }).kind,
    "refused",
  );
});

test("an unexpected empty suite, a stale compile-only entry or an empty cutover is refused", (): void => {
  const refusals = [
    {
      matchingTestsByPackage: new Map([
        ["agent-session-inventory", 0],
        ["codex-router-cli", 4],
      ]),
    },
    { matchingTestsByPackage: new Map([["codex-router-ux-prototype", 1]]) },
    { matchingTestsByPackage: new Map([["codex-router-cli", 4]]), cutoverTestCount: 0 },
    { matchingTestsByPackage: new Map([["codex-router-ux-prototype", 0]]), cutoverTestCount: 1 },
  ];
  for (const refusal of refusals) {
    const selection = selectTestShards({
      mode: "scoped",
      maxShards: 2,
      cutoverTestCount: undefined,
      compileOnly,
      ...refusal,
    });
    assert.equal(selection.kind, "refused", JSON.stringify([...refusal.matchingTestsByPackage]));
  }
  assert.equal(
    selectTestShards({
      mode: "scoped",
      maxShards: 0,
      matchingTestsByPackage: new Map([["codex-router-cli", 4]]),
      cutoverTestCount: undefined,
      compileOnly,
    }).kind,
    "refused",
  );
  assert.equal(
    selectTestShards({
      mode: "scoped",
      maxShards: 2,
      matchingTestsByPackage: new Map(),
      requestedPackages: ["unlisted-empty-binary-crate"],
      cutoverTestCount: undefined,
      compileOnly,
    }).kind,
    "refused",
  );
  assert.equal(
    selectTestShards({
      mode: "scoped",
      maxShards: 2,
      matchingTestsByPackage: new Map([["codex-router-cli", 4]]),
      requestedPackages: ["codex-router-cli", "unlisted-empty-binary-crate"],
      cutoverTestCount: undefined,
      compileOnly,
    }).kind,
    "refused",
  );
  assert.deepEqual(
    selectTestShards({
      mode: "scoped",
      maxShards: 2,
      matchingTestsByPackage: new Map(),
      requestedPackages: ["codex-router-ux-prototype"],
      cutoverTestCount: undefined,
      compileOnly,
    }),
    { kind: "no_runnable_tests" },
  );
});

test("parseRequestedPackages extracts -p crate names", () => {
  assert.deepEqual(parseRequestedPackages(["-p", "alpha", "-p", "beta", "-p"]), ["alpha", "beta"]);
});
