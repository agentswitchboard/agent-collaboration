import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import {
  approvalGuardGroupCount,
  guardGroupId,
  parseGuardManifest,
  selectGuards,
  type GuardRemoval,
  type SealedSite,
} from "./approval-guard-manifest.ts";
import {
  parsePorcelainStatus,
  prepareScratch,
  verifyScratchUnchanged,
} from "./approval-guard-scratch.ts";
import {
  checkSealedSite,
  classifyBaseline,
  classifyRemoval,
  discoverRemoval,
  failingTests,
  groupStatus,
  witnessGroup,
  witnessRemoval,
  type Baseline,
  type RemovalOutcome,
  type WitnessWorkspace,
} from "./approval-guard-witness.ts";
import type { CommandOptions, CommandResult, CommandRunner } from "./process-command.ts";
import { runProcess } from "./process-command.ts";
import {
  buildReceipt,
  cargoEnvironment,
  parseArguments,
  runExitCode,
} from "./verify-approval-guards.ts";

const guardedSource = "fn admit(organization: u8) -> bool {\n    organization == 1\n}\n";

function removal(overrides: Partial<GuardRemoval> = {}): GuardRemoval {
  return {
    site: "organization check",
    file: "src/guard.rs",
    find: "organization == 1",
    replace: "true",
    package: "fleet-approvals",
    testTarget: "integration",
    testSelector: "scope::other_organization_is_refused",
    expectedFailureSignal: "RunNotRegistered",
    ...overrides,
  };
}

function sealed(overrides: Partial<SealedSite> = {}): SealedSite {
  return {
    kind: "sealed",
    site: "admitted organization",
    file: "src/guard.rs",
    find: "fn admit(organization: u8) -> bool",
    sealedBy: ["src/admission.rs:10-14"],
    rationale: "admission already refuses every other organization",
    ...overrides,
  };
}

const passed: CommandResult = {
  status: 0,
  stdout: "        PASS [   0.1s] fleet-approvals::integration scope::x\n",
  stderr: "     Summary [   0.1s] 1 test run: 1 passed, 0 skipped\n",
};

const failedWithSignal: CommandResult = {
  status: 100,
  stdout: "        FAIL [   0.1s] fleet-approvals::integration scope::x\n",
  stderr:
    "thread 'scope::x' panicked at tests/scope.rs:9:5:\nexpected RunNotRegistered, got Registered\n" +
    "     Summary [   0.1s] 1 test run: 0 passed, 1 failed, 0 skipped\n",
};

const compileFailure: CommandResult = {
  status: 101,
  stdout: "",
  stderr:
    "error[E0308]: mismatched types RunNotRegistered\nerror: could not compile `fleet-approvals`\n",
};

const zeroMatch: CommandResult = { status: 4, stdout: "", stderr: "error: no tests to run\n" };

interface ScriptedRunner {
  readonly runner: CommandRunner;
  readonly calls: { readonly command: readonly string[]; readonly source: string }[];
}

/** Answers nextest calls in order, recording the guarded file's contents at each call. */
function scriptedRunner(root: string, answers: readonly (CommandResult | Error)[]): ScriptedRunner {
  const calls: { command: readonly string[]; source: string }[] = [];
  let next = 0;
  const runner: CommandRunner = (command: readonly string[], _options: CommandOptions) => {
    calls.push({ command, source: readFileSync(join(root, "src/guard.rs"), "utf8") });
    const answer = answers[next++];
    if (answer === undefined) throw new Error(`unexpected command ${command.join(" ")}`);
    if (answer instanceof Error) throw answer;
    return answer;
  };
  return { runner, calls };
}

function workspaceFixture(context: TestContext, source: string = guardedSource): string {
  const root = mkdtempSync(join(tmpdir(), "guard-witness-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src/guard.rs"), source);
  return root;
}

function workspace(root: string, runner: CommandRunner): WitnessWorkspace {
  let tick = 0;
  return { root, runner, env: {}, elapsedMilliseconds: () => (tick += 5) };
}

function completeManifest(): unknown {
  return {
    guardMap: "evidence/guard-map.md",
    guards: Array.from({ length: approvalGuardGroupCount }, (_, index) => ({
      id: guardGroupId(index + 1),
      title: `guard ${index + 1}`,
      removals: [removal()],
    })),
  };
}

test("manifest validation refuses duplicates, disorder, unchanged anchors and unknown fields", () => {
  // Arrange
  const valid = completeManifest() as { guards: Record<string, unknown>[] };
  const swapped = structuredClone(valid);
  [swapped.guards[0], swapped.guards[1]] = [swapped.guards[1]!, swapped.guards[0]!];
  const duplicated = structuredClone(valid);
  duplicated.guards[1] = { ...duplicated.guards[0] };
  const unchanged = structuredClone(valid);
  unchanged.guards[0] = {
    id: "G01",
    title: "x",
    removals: [removal({ replace: "organization == 1" })],
  };
  const extra = structuredClone(valid);
  extra.guards[0] = { id: "G01", title: "x", removals: [{ ...removal(), extra: true }] };
  const repeatedSite = structuredClone(valid);
  repeatedSite.guards[0] = { id: "G01", title: "x", removals: [removal(), removal()] };
  const outOfRange = { guardMap: "m", guards: [{ id: "G97", title: "x", removals: [removal()] }] };

  // Act
  const parsed = parseGuardManifest(valid);

  // Assert
  assert.equal(parsed.guards.length, approvalGuardGroupCount);
  assert.throws(() => parseGuardManifest(swapped), /out of order/);
  assert.throws(() => parseGuardManifest(duplicated), /duplicated or out of order/);
  assert.throws(() => parseGuardManifest(unchanged), /must change its anchor/);
  assert.throws(() => parseGuardManifest(extra), /extra/);
  assert.throws(() => parseGuardManifest(repeatedSite), /repeats site/);
  assert.throws(() => parseGuardManifest(outOfRange), /outside G01-G96/);
});

test("--all refuses a manifest that leaves any guard group unwitnessed", () => {
  // Arrange
  const complete = parseGuardManifest(completeManifest());
  const partial = parseGuardManifest({
    guardMap: "m",
    guards: [{ id: "G02", title: "x", removals: [removal()] }],
  });

  // Act
  const all = selectGuards(complete, { kind: "all" });

  // Assert
  assert.equal(all.length, approvalGuardGroupCount);
  assert.throws(() => selectGuards(partial, { kind: "all" }), /missing G01,G03/);
  assert.throws(
    () => selectGuards(partial, { kind: "ids", ids: ["G01"] }),
    /G01 is not in the manifest/,
  );
  assert.deepEqual(
    selectGuards(partial, { kind: "ids", ids: ["G02"] }).map((guard) => guard.id),
    ["G02"],
  );
});

test("a stale or repeated anchor is refused before any test runs", (context) => {
  // Arrange
  const root = workspaceFixture(context, `${guardedSource}${guardedSource}`);
  const scripted = scriptedRunner(root, []);

  // Act
  const repeated = witnessRemoval(workspace(root, scripted.runner), removal(), new Map());
  const stale = witnessRemoval(
    workspace(root, scripted.runner),
    removal({ find: "organization == 2" }),
    new Map(),
  );
  const missing = witnessRemoval(
    workspace(root, scripted.runner),
    removal({ file: "src/missing.rs" }),
    new Map(),
  );

  // Assert
  assert.equal(repeated.status, "anchor_error");
  assert.match(repeated.excerpt, /occurs 2 times/);
  assert.equal(stale.status, "anchor_error");
  assert.match(stale.excerpt, /occurs 0 times/);
  assert.equal(missing.status, "anchor_error");
  assert.equal(scripted.calls.length, 0);
});

test("a selector that matches no test is zero_match, at baseline or after removal", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const atBaseline = scriptedRunner(root, [zeroMatch]);
  const afterRemoval = scriptedRunner(root, [passed, zeroMatch]);

  // Act
  const baselineOutcome = witnessRemoval(workspace(root, atBaseline.runner), removal(), new Map());
  const removalOutcome = witnessRemoval(workspace(root, afterRemoval.runner), removal(), new Map());

  // Assert
  assert.equal(baselineOutcome.status, "zero_match");
  assert.equal(atBaseline.calls.length, 1);
  assert.equal(removalOutcome.status, "zero_match");
  assert.ok(atBaseline.calls[0]!.command.includes("--no-tests=fail"));
  assert.ok(atBaseline.calls[0]!.command.includes("test(=scope::other_organization_is_refused)"));
});

test("only a compiled, failing run carrying the expected signal is proven", () => {
  // Arrange
  const passedAfterRemoval = passed;
  const unrelatedFailure: CommandResult = {
    ...failedWithSignal,
    stderr: failedWithSignal.stderr.replace("RunNotRegistered", "connection reset"),
  };

  // Act
  const statuses = [
    classifyRemoval(failedWithSignal, "RunNotRegistered"),
    classifyRemoval(unrelatedFailure, "RunNotRegistered"),
    classifyRemoval(passedAfterRemoval, "RunNotRegistered"),
    classifyRemoval(compileFailure, "RunNotRegistered"),
    classifyRemoval({ status: 100, stdout: "", stderr: "" }, "RunNotRegistered"),
  ];

  // Assert
  assert.deepEqual(statuses, [
    "proven",
    "wrong_signal",
    "failed_to_catch",
    "compile_error",
    "runner_error",
  ]);
  assert.equal(classifyBaseline(passed), undefined);
  assert.equal(classifyBaseline(failedWithSignal), "baseline_failed");
  assert.equal(classifyBaseline(compileFailure), "compile_error");
});

test("the mutation is applied for the run and restored afterwards, even when the run throws", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const succeeding = scriptedRunner(root, [passed, failedWithSignal]);
  const throwing = scriptedRunner(root, [passed, new Error("nextest crashed")]);

  // Act
  const outcome = witnessRemoval(workspace(root, succeeding.runner), removal(), new Map());
  assert.throws(
    () => witnessRemoval(workspace(root, throwing.runner), removal(), new Map()),
    /nextest crashed/,
  );

  // Assert
  assert.equal(outcome.status, "proven");
  assert.match(outcome.excerpt, /expected RunNotRegistered/);
  assert.equal(succeeding.calls[0]!.source, guardedSource);
  assert.equal(succeeding.calls[1]!.source, guardedSource.replace("organization == 1", "true"));
  assert.equal(throwing.calls[1]!.source, guardedSource.replace("organization == 1", "true"));
  assert.equal(readFileSync(join(root, "src/guard.rs"), "utf8"), guardedSource);
});

test("a baseline runs once per named test and a failing baseline blocks the removal", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const scripted = scriptedRunner(root, [passed, failedWithSignal, failedWithSignal]);
  const baselines = new Map<string, Baseline>();
  const guard = {
    id: "G01",
    title: "scope organization",
    removals: [removal(), removal({ site: "second", find: "bool", replace: "bool " })],
  };
  const broken = scriptedRunner(root, [failedWithSignal]);

  // Act
  const group = witnessGroup(workspace(root, scripted.runner), guard, baselines);
  const blocked = witnessRemoval(workspace(root, broken.runner), removal(), new Map());

  // Assert
  assert.equal(scripted.calls.length, 3);
  assert.equal(group.status, "proven");
  assert.equal(blocked.status, "baseline_failed");
  assert.equal(broken.calls.length, 1);
});

test("the receipt counts groups by their most severe removal", () => {
  // Arrange
  const outcome = (status: RemovalOutcome["status"]): RemovalOutcome => ({
    kind: "witness",
    site: status,
    file: "src/guard.rs",
    package: "fleet-approvals",
    testSelector: "scope::x",
    status,
    durationMs: 5,
    excerpt: "",
  });
  const proven = [outcome("proven"), outcome("proven")];
  const mixed = [outcome("proven"), outcome("failed_to_catch"), outcome("compile_error")];

  // Act
  const receipt = buildReceipt(
    { sourceCommit: "abc", overlayPaths: [], manifest: "m.json", selection: "all" },
    [
      { id: "G01", title: "a", status: groupStatus(proven), removals: proven },
      { id: "G02", title: "b", status: groupStatus(mixed), removals: mixed },
    ],
  );

  // Assert
  assert.equal(receipt.groupCounts.proven, 1);
  assert.equal(receipt.groupCounts.compile_error, 1);
  assert.equal(receipt.removalCounts.proven, 3);
  assert.equal(receipt.removalCounts.failed_to_catch, 1);
  assert.equal(receipt.removalCounts.compile_error, 1);
  assert.equal(receipt.guards[1]!.status, "compile_error");
});

test("a sealed site needs its anchors and rationale and takes no removal fields", () => {
  // Arrange
  const withSealed = completeManifest() as { guards: Record<string, unknown>[] };
  withSealed.guards[0] = { id: "G01", title: "x", removals: [sealed(), removal()] };
  const variants = [
    { ...sealed(), sealedBy: [] },
    { ...sealed(), rationale: "" },
    { ...sealed(), replace: "true" },
    { kind: "sealed", site: "s", file: "f", find: "x", rationale: "r" },
  ].map((site) => {
    const manifest = structuredClone(withSealed);
    manifest.guards[0] = { id: "G01", title: "x", removals: [site] };
    return manifest;
  });

  // Act
  const parsed = parseGuardManifest(withSealed);

  // Assert
  assert.equal(parsed.guards[0]!.removals[0]!.kind, "sealed");
  for (const manifest of variants) assert.throws(() => parseGuardManifest(manifest));
});

test("a sealed site is sealed_by_invariant, runs no test and is counted apart from proven", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const scripted = scriptedRunner(root, [passed, failedWithSignal]);
  const guard = { id: "G01", title: "sealed and witnessed", removals: [sealed(), removal()] };

  // Act
  const group = witnessGroup(workspace(root, scripted.runner), guard, new Map());
  const receipt = buildReceipt(
    { sourceCommit: "abc", overlayPaths: [], manifest: "m.json", selection: ["G01"] },
    [group],
  );

  // Assert
  assert.deepEqual(
    group.removals.map((outcome) => outcome.status),
    ["sealed_by_invariant", "proven"],
  );
  assert.equal(group.status, "sealed_by_invariant");
  assert.equal(scripted.calls.length, 2);
  assert.equal(receipt.groupCounts.sealed_by_invariant, 1);
  assert.equal(receipt.groupCounts.proven, 0);
  assert.equal(receipt.removalCounts.sealed_by_invariant, 1);
  assert.equal(receipt.removalCounts.proven, 1);
  assert.equal(runExitCode([group]), 0);
});

test("a sealed site whose anchor is missing or repeated is an anchor_error", (context) => {
  // Arrange
  const root = workspaceFixture(context, `${guardedSource}${guardedSource}`);
  const scripted = scriptedRunner(root, []);
  const check = (site: SealedSite) => checkSealedSite(workspace(root, scripted.runner), site);

  // Act
  const repeated = check(sealed());
  const moved = check(sealed({ find: "fn refuse(" }));
  const missing = check(sealed({ file: "src/missing.rs" }));
  const group = {
    id: "G01",
    title: "moved",
    status: groupStatus([repeated]),
    removals: [repeated],
  };

  // Assert
  assert.equal(repeated.status, "anchor_error");
  assert.match(repeated.excerpt, /occurs 2 times/);
  assert.equal(moved.status, "anchor_error");
  assert.match(moved.excerpt, /occurs 0 times/);
  assert.equal(missing.status, "anchor_error");
  assert.equal(scripted.calls.length, 0);
  assert.equal(runExitCode([group]), 1);
});

test("a run with any unproven witness fails, whatever its sealed sites", () => {
  // Arrange
  const outcome = (status: RemovalOutcome["status"]): RemovalOutcome => ({
    kind: "witness",
    site: status,
    file: "src/guard.rs",
    package: "fleet-approvals",
    testSelector: "scope::x",
    status,
    durationMs: 5,
    excerpt: "",
  });
  const sealedOutcome: RemovalOutcome = {
    kind: "sealed",
    site: "sealed",
    file: "src/guard.rs",
    sealedBy: ["src/admission.rs:10"],
    status: "sealed_by_invariant",
    durationMs: 0,
    excerpt: "",
  };
  const group = (removals: RemovalOutcome[]) => ({
    id: "G01",
    title: "g",
    status: groupStatus(removals),
    removals,
  });

  // Act
  const exits = [
    runExitCode([group([sealedOutcome, outcome("proven")])]),
    runExitCode([group([sealedOutcome, outcome("zero_match")])]),
    runExitCode([group([outcome("proven"), outcome("failed_to_catch")])]),
    runExitCode([group([outcome("wrong_signal")])]),
    runExitCode([group([outcome("proven")]), group([outcome("baseline_failed")])]),
  ];

  // Assert
  assert.deepEqual(exits, [0, 1, 1, 1, 1]);
  assert.equal(groupStatus([sealedOutcome, outcome("zero_match")]), "zero_match");
});

test("arguments choose exactly one mode and keep their values", () => {
  // Act
  const subset = parseArguments(["--guard", "G01,G02", "--receipt", "out.json"]);
  const all = parseArguments(["--all", "--scratch-root", "scratch", "--target-dir", "target"]);

  // Assert
  assert.deepEqual(subset.selection, { kind: "ids", ids: ["G01", "G02"] });
  assert.equal(subset.receiptPath, "out.json");
  assert.equal(all.mode, "run");
  assert.equal(all.scratchRoot, "scratch");
  assert.equal(parseArguments(["--list"]).mode, "list");
  assert.throws(() => parseArguments(["--all", "--list"]), /choose one/);
  assert.throws(() => parseArguments([]), /choose one/);
  assert.throws(() => parseArguments(["--guard"]), /needs a value/);
  assert.throws(() => parseArguments(["--all", "--bogus"]), /unknown argument/);
});

test("discovery lists each failing test once with the lines after its panic", (context) => {
  // Arrange
  const output =
    "        PASS [   0.1s] (1/3) fleet-approvals::integration scope::kept\n" +
    "        FAIL [   0.2s] (2/3) fleet-approvals::integration scope::caught\n" +
    "thread 'scope::caught' (81234) panicked at tests/integration/scope.rs:9:5:\n" +
    "assertion `left == right` failed\n  left: Receipt\n right: AuthorityRefused\nnote: backtrace\n" +
    "     Summary [   0.3s] 3 tests run: 2 passed, 1 failed, 0 skipped\n" +
    "        FAIL [   0.2s] (2/3) fleet-approvals::integration scope::caught\n";
  const root = workspaceFixture(context);
  const scripted = scriptedRunner(root, [{ status: 100, stdout: output, stderr: "" }]);

  // Act
  const outcome = discoverRemoval(workspace(root, scripted.runner), removal());

  // Assert
  assert.equal(outcome.status, "caught");
  assert.deepEqual(outcome.failures, [
    {
      test: "scope::caught",
      panic:
        "assertion `left == right` failed\n  left: Receipt\n right: AuthorityRefused\nnote: backtrace",
    },
  ]);
  assert.equal(scripted.calls[0]!.source, guardedSource.replace("organization == 1", "true"));
  assert.ok(!scripted.calls[0]!.command.some((argument) => argument.startsWith("test(=")));
  assert.equal(readFileSync(join(root, "src/guard.rs"), "utf8"), guardedSource);
  assert.deepEqual(failingTests("        PASS [   0.1s] (1/1) p::integration x\n"), []);
  assert.equal(parseArguments(["--guard", "G01", "--discover"]).mode, "discover");
  assert.throws(() => parseArguments(["--list", "--discover"]), /--discover needs/);
});

test("a discovery filter narrows the run and is refused outside discovery", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const scripted = scriptedRunner(root, [passed]);

  // Act
  const outcome = discoverRemoval(workspace(root, scripted.runner), removal(), "test(/approval/)");
  const options = parseArguments([
    "--guard",
    "G01",
    "--discover",
    "--discover-filter",
    "test(/x/)",
  ]);

  // Assert
  assert.equal(outcome.status, "uncaught");
  assert.deepEqual(scripted.calls[0]!.command.slice(-2), ["-E", "test(/approval/)"]);
  assert.equal(options.discoverFilter, "test(/x/)");
  assert.throws(
    () => parseArguments(["--guard", "G01", "--discover-filter", "test(/x/)"]),
    /--discover-filter needs --discover/,
  );
});

test("the scratch build never inherits the live target directory or the C compilers", () => {
  // Arrange
  const live = { CARGO_TARGET_DIR: "/live/target", CC: "cc", CXX: "c++", PATH: "/bin" };

  // Act
  const scratchOwned = cargoEnvironment(live, undefined);
  const named = cargoEnvironment(live, "/named/target");

  // Assert
  assert.equal(scratchOwned.CARGO_TARGET_DIR, undefined);
  assert.equal(named.CARGO_TARGET_DIR, "/named/target");
  for (const env of [scratchOwned, named]) {
    assert.equal(env.CC, undefined);
    assert.equal(env.CXX, undefined);
    assert.equal(env.PATH, "/bin");
  }
});

test("porcelain parsing follows renames and marks deletions and untracked files", () => {
  // Act
  const changes = parsePorcelainStatus(
    " M src/a.rs\0R  src/new.rs\0src/old.rs\0 D src/gone.rs\0?? tests/new.rs\0",
  );

  // Assert
  assert.deepEqual(changes, [
    { path: "src/a.rs", deleted: false, untracked: false },
    { path: "src/new.rs", deleted: false, untracked: false },
    { path: "src/gone.rs", deleted: true, untracked: false },
    { path: "tests/new.rs", deleted: false, untracked: true },
  ]);
});

function git(root: string, ...arguments_: string[]): void {
  const result = spawnSync("git", arguments_, {
    cwd: root,
    env: { ...process.env, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null" },
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
}

function write(root: string, path: string, contents: string): void {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), contents);
}

test("the scratch worktree carries live changes, never writes the live checkout and detects drift", (context) => {
  // Arrange
  const live = mkdtempSync(join(tmpdir(), "guard-witness-live-"));
  const scratchRoot = mkdtempSync(join(tmpdir(), "guard-witness-scratch-"));
  context.after(() => {
    rmSync(live, { recursive: true, force: true });
    rmSync(scratchRoot, { recursive: true, force: true });
  });
  git(live, "init", "--quiet");
  write(live, "src/guard.rs", guardedSource);
  write(live, "src/gone.rs", "fn gone() {}\n");
  git(live, "add", ".");
  git(
    live,
    "-c",
    "user.name=t",
    "-c",
    "user.email=t@example.invalid",
    "commit",
    "--quiet",
    "-m",
    "base",
  );
  write(live, "src/guard.rs", `${guardedSource}// live edit\n`);
  rmSync(join(live, "src/gone.rs"));
  write(live, "tests/new_witness.rs", "#[test] fn witness() {}\n");

  // Act
  const first = prepareScratch(runProcess, live, scratchRoot);
  rmSync(join(live, "tests/new_witness.rs"));
  const second = prepareScratch(runProcess, live, scratchRoot);
  verifyScratchUnchanged(runProcess, second);
  const scratchGuard = readFileSync(join(second.root, "src/guard.rs"), "utf8");
  writeFileSync(join(second.root, "src/guard.rs"), guardedSource);

  // Assert
  assert.deepEqual([...first.overlayPaths].sort(), [
    "src/gone.rs",
    "src/guard.rs",
    "tests/new_witness.rs",
  ]);
  assert.equal(scratchGuard, `${guardedSource}// live edit\n`);
  assert.equal(existsSync(join(second.root, "src/gone.rs")), false);
  assert.equal(existsSync(join(second.root, "tests/new_witness.rs")), false);
  assert.equal(readFileSync(join(live, "src/guard.rs"), "utf8"), `${guardedSource}// live edit\n`);
  assert.throws(() => verifyScratchUnchanged(runProcess, second), /changed during the guard run/);
});
