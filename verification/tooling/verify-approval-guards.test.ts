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
  type FaultModelRemoval,
  type SealedSite,
  type WitnessedRemoval,
} from "./approval-guard-manifest.ts";
import { acquireRunLock, isProcessAlive } from "./approval-guard-run-lock.ts";
import {
  parsePorcelainStatus,
  prepareScratch,
  scratchOwnerMarkerName,
  scratchTargetDirectory,
  verifyScratchUnchanged,
} from "./approval-guard-scratch.ts";
import {
  checkSealedSite,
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
  runGuards,
  type GuardRunOptions,
} from "./verify-approval-guards.ts";

const guardedSource = "fn admit(organization: u8) -> bool {\n    organization == 1\n}\n";
const selector = "scope::other_organization_is_refused";
const identity = `fleet-approvals::integration ${selector}`;

function removal(overrides: Partial<WitnessedRemoval> = {}): WitnessedRemoval {
  return {
    site: "organization check",
    file: "src/guard.rs",
    find: "organization == 1",
    replace: "true",
    package: "fleet-approvals",
    testTarget: "integration",
    testSelector: selector,
    expectedFailureSignal: "RunNotRegistered",
    ...overrides,
  };
}

function faultModel(overrides: Partial<FaultModelRemoval> = {}): FaultModelRemoval {
  return {
    ...removal({ site: "stale-read dedup" }),
    kind: "fault_model_witness",
    faultModelNote: "only a store that cannot read its own writes reaches this guard",
    ...overrides,
  };
}

function sealed(overrides: Partial<SealedSite> = {}): SealedSite {
  return {
    kind: "sealed",
    site: "admitted organization",
    file: "src/guard.rs",
    find: "fn admit(organization: u8) -> bool",
    sealedBy: [{ file: "src/guard.rs", find: "organization == 1" }],
    rationale: "admission already refuses every other organization",
    ...overrides,
  };
}

/** One nextest report in the form cargo-nextest 0.9.150 prints it. */
function report(
  results: readonly { readonly result: string; readonly name?: string; readonly stderr?: string }[],
  passed: number,
): string {
  const blocks = results.map(({ result, name = identity, stderr }) =>
    [
      `        ${result} [   0.100s] ${name}`,
      ...(stderr === undefined
        ? []
        : ["  stderr ───", "", ...stderr.split("\n").map((l) => `    ${l}`), ""]),
    ].join("\n"),
  );
  const run = results.length;
  return [
    "────────────",
    `    Starting ${run} test${run === 1 ? "" : "s"} across 1 binary (40 tests skipped)`,
    ...blocks,
    "────────────",
    `     Summary [   0.200s] ${run} test${run === 1 ? "" : "s"} run: ${passed} passed, 40 skipped`,
  ].join("\n");
}

const passed: CommandResult = { status: 0, stdout: "", stderr: report([{ result: "PASS" }], 1) };

const panic = (message: string) =>
  `thread '${selector}' (8123) panicked at tests/scope.rs:9:5:\n${message}`;

const failedWithSignal: CommandResult = {
  status: 100,
  stdout: "",
  stderr: report(
    [{ result: "FAIL", stderr: panic("expected RunNotRegistered, got Registered") }],
    0,
  ),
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

function temporaryDirectory(context: TestContext, prefix: string): string {
  const path = mkdtempSync(join(tmpdir(), prefix));
  context.after(() => rmSync(path, { recursive: true, force: true }));
  return path;
}

function workspaceFixture(context: TestContext, source: string = guardedSource): string {
  const root = temporaryDirectory(context, "guard-witness-");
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

function witnessed(status: RemovalOutcome["status"]): RemovalOutcome {
  return {
    kind: "witness",
    site: status,
    file: "src/guard.rs",
    package: "fleet-approvals",
    testTarget: "integration",
    testSelector: "scope::x",
    status,
    durationMs: 5,
    excerpt: "",
  };
}

function group(removals: RemovalOutcome[]) {
  return { id: "G01", title: "g", status: groupStatus(removals), removals };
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

test("manifest validation refuses a signal that cannot name its counterexample", () => {
  // Arrange
  const withSignal = (expectedFailureSignal: string) => {
    const manifest = completeManifest() as { guards: Record<string, unknown>[] };
    manifest.guards[0] = {
      id: "G01",
      title: "x",
      removals: [removal({ expectedFailureSignal })],
    };
    return manifest;
  };
  const named = withSignal("a holder from another organization was not refused");
  const longOperand = withSignal("left: Invalid { reason: WrongKind }");
  const vague = {
    location: withSignal("approval_store_guards.rs:178:5"),
    shortOperand: withSignal("left: 3"),
    shortRightOperand: withSignal("right: Registered"),
    tooShort: withSignal("Registered"),
  };

  // Act
  const accepted = [parseGuardManifest(named), parseGuardManifest(longOperand)];

  // Assert
  assert.equal(accepted.length, 2);
  assert.throws(
    () => parseGuardManifest(vague.location),
    /G01 organization check: .* is only a panic location/,
  );
  assert.throws(() => parseGuardManifest(vague.shortOperand), /is only a short assertion operand/);
  assert.throws(
    () => parseGuardManifest(vague.shortRightOperand),
    /is only a short assertion operand/,
  );
  assert.throws(() => parseGuardManifest(vague.tooShort), /is too short to name a counterexample/);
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
  assert.ok(
    atBaseline.calls[0]!.command.includes(
      `binary_id(=fleet-approvals::integration) & test(=${selector})`,
    ),
  );
});

test("only a compiled run failing the sole named test with its own signal is proven", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const unrelatedFailure: CommandResult = {
    ...failedWithSignal,
    stderr: failedWithSignal.stderr.replace("RunNotRegistered", "connection reset"),
  };
  const compileFailure: CommandResult = {
    status: 101,
    stdout: "",
    stderr: "error[E0308]: RunNotRegistered\nerror: could not compile `fleet-approvals`\n",
  };
  const answers = [failedWithSignal, unrelatedFailure, passed, compileFailure];
  const scripted = scriptedRunner(root, [passed, ...answers]);
  const baselines = new Map<string, Baseline>();

  // Act
  const statuses = answers.map(
    () => witnessRemoval(workspace(root, scripted.runner), removal(), baselines).status,
  );

  // Assert
  assert.deepEqual(statuses, ["proven", "wrong_signal", "failed_to_catch", "compile_error"]);
  assert.equal(scripted.calls.length, 5);
});

test("Sol probe: a connection reset with the signal only in unrelated output is wrong_signal and fails the run", (context) => {
  // Arrange: the sole named test fails with a connection reset; the expected signal is
  // printed elsewhere on stdout and after the summary, never in that test's failure output.
  const root = workspaceFixture(context);
  const failure: CommandResult = {
    status: 100,
    stdout: "RunNotRegistered appeared in an unrelated line\n",
    stderr: `${report([{ result: "FAIL", stderr: panic("connection reset by peer") }], 0)}\nRunNotRegistered\n`,
  };
  const scripted = scriptedRunner(root, [passed, failure]);

  // Act
  const outcome = witnessRemoval(workspace(root, scripted.runner), removal(), new Map());

  // Assert
  assert.equal(outcome.status, "wrong_signal");
  assert.match(outcome.excerpt, /connection reset by peer/);
  assert.equal(runExitCode([group([outcome])]), 1);
});

test("Sol probe: a two-test baseline or a two-test mutation fails loudly and fails the run", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const other = "fleet-approvals::integration scope::other_organization_is_refused_twice";
  const twoPassing: CommandResult = {
    status: 0,
    stdout: "",
    stderr: report([{ result: "PASS" }, { result: "PASS", name: other }], 2),
  };
  const twoFailing: CommandResult = {
    status: 100,
    stdout: "",
    stderr: report(
      [
        { result: "FAIL", stderr: panic("RunNotRegistered") },
        { result: "FAIL", name: other, stderr: "RunNotRegistered" },
      ],
      0,
    ),
  };
  const atBaseline = scriptedRunner(root, [twoPassing]);
  const afterRemoval = scriptedRunner(root, [passed, twoFailing]);

  // Act
  const baseline = witnessRemoval(workspace(root, atBaseline.runner), removal(), new Map());
  const mutation = witnessRemoval(workspace(root, afterRemoval.runner), removal(), new Map());

  // Assert
  assert.equal(baseline.status, "multiple_matches");
  assert.equal(atBaseline.calls.length, 1);
  assert.equal(mutation.status, "multiple_matches");
  assert.match(mutation.excerpt, /2 tests ran/);
  assert.equal(runExitCode([group([baseline])]), 1);
  assert.equal(runExitCode([group([mutation])]), 1);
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
  const outcome = witnessGroup(workspace(root, scripted.runner), guard, baselines);
  const blocked = witnessRemoval(workspace(root, broken.runner), removal(), new Map());

  // Assert
  assert.equal(scripted.calls.length, 3);
  assert.equal(outcome.status, "proven");
  assert.equal(blocked.status, "baseline_failed");
  assert.equal(broken.calls.length, 1);
});

test("the receipt counts groups by their most severe removal", () => {
  // Arrange
  const proven = [witnessed("proven"), witnessed("proven")];
  const mixed = [witnessed("proven"), witnessed("failed_to_catch"), witnessed("compile_error")];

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

test("a sealed site needs structured seal checks and a rationale and takes no removal fields", () => {
  // Arrange
  const withSealed = completeManifest() as { guards: Record<string, unknown>[] };
  const directoryCount = { directory: "src", pattern: "admit(", expectedCount: 2 };
  withSealed.guards[0] = {
    id: "G01",
    title: "x",
    removals: [sealed({ sealedBy: [directoryCount, ...sealed().sealedBy] }), removal()],
  };
  const variants = [
    { ...sealed(), sealedBy: [] },
    { ...sealed(), sealedBy: ["src/admission.rs:10-14"] },
    { ...sealed(), sealedBy: [{ file: "src/a.rs" }] },
    { ...sealed(), sealedBy: [{ ...directoryCount, expectedCount: 0 }] },
    { ...sealed(), sealedBy: [{ ...directoryCount, lines: "1-2" }] },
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
  const outcome = witnessGroup(workspace(root, scripted.runner), guard, new Map());
  const receipt = buildReceipt(
    { sourceCommit: "abc", overlayPaths: [], manifest: "m.json", selection: ["G01"] },
    [outcome],
  );

  // Assert
  assert.deepEqual(
    outcome.removals.map((removed) => removed.status),
    ["sealed_by_invariant", "proven"],
  );
  assert.equal(outcome.status, "sealed_by_invariant");
  assert.equal(scripted.calls.length, 2);
  assert.equal(receipt.groupCounts.sealed_by_invariant, 1);
  assert.equal(receipt.groupCounts.proven, 0);
  assert.equal(receipt.removalCounts.sealed_by_invariant, 1);
  assert.equal(receipt.removalCounts.proven, 1);
  assert.equal(runExitCode([outcome]), 0);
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

  // Assert
  assert.equal(repeated.status, "anchor_error");
  assert.match(repeated.excerpt, /occurs 2 times/);
  assert.equal(moved.status, "anchor_error");
  assert.match(moved.excerpt, /occurs 0 times/);
  assert.equal(missing.status, "anchor_error");
  assert.equal(scripted.calls.length, 0);
  assert.equal(runExitCode([group([repeated])]), 1);
});

test("Sol probe: a seal whose supporting file is missing or whose caller count changed is an anchor_error", (context) => {
  // Arrange: three callers of retire( across two .rs files, and one in a non-Rust file.
  const root = workspaceFixture(context);
  mkdirSync(join(root, "src/store"));
  writeFileSync(join(root, "src/store/run.rs"), "self.retire(a);\nself.retire(b);\n");
  writeFileSync(join(root, "src/session.rs"), "self.retire(c);\n");
  writeFileSync(join(root, "src/notes.md"), "self.retire(d);\n");
  const callers = { directory: "src", pattern: "self.retire(", expectedCount: 3 };
  const check = (sealedBy: SealedSite["sealedBy"]) =>
    checkSealedSite(workspace(root, scriptedRunner(root, []).runner), sealed({ sealedBy }));

  // Act
  const holding = check([callers, { file: "src/session.rs", find: "self.retire(c)" }]);
  const missingFile = check([{ file: "src/no_such_support.rs", find: "self.retire(" }]);
  const movedAnchor = check([{ file: "src/session.rs", find: "self.retire(z)" }]);
  const newCaller = check([{ ...callers, expectedCount: 2 }]);
  const missingDirectory = check([{ ...callers, directory: "src/gone" }]);

  // Assert
  assert.equal(holding.status, "sealed_by_invariant");
  assert.equal(missingFile.status, "anchor_error");
  assert.match(missingFile.excerpt, /sealedBy src\/no_such_support\.rs is missing/);
  assert.equal(movedAnchor.status, "anchor_error");
  assert.match(movedAnchor.excerpt, /occurs 0 times in src\/session\.rs/);
  assert.equal(newCaller.status, "anchor_error");
  assert.match(
    newCaller.excerpt,
    /occurs 3 times .*src\/session\.rs 1, src\/store\/run\.rs 2.*expected 2/,
  );
  assert.equal(missingDirectory.status, "anchor_error");
  assert.equal(runExitCode([group([missingFile])]), 1);
  assert.equal(runExitCode([group([newCaller])]), 1);
});

test("a fault-model witness needs its note and is never read as an ordinary witness", () => {
  // Arrange
  const withFaultModel = completeManifest() as { guards: Record<string, unknown>[] };
  withFaultModel.guards[0] = { id: "G01", title: "x", removals: [faultModel(), removal()] };
  const variants = [
    { ...faultModel(), faultModelNote: "" },
    { ...removal(), kind: "fault_model_witness" },
    { ...removal(), faultModelNote: "a note on an ordinary witness" },
  ].map((site) => {
    const manifest = structuredClone(withFaultModel);
    manifest.guards[0] = { id: "G01", title: "x", removals: [site] };
    return manifest;
  });

  // Act
  const parsed = parseGuardManifest(withFaultModel);

  // Assert
  assert.equal(parsed.guards[0]!.removals[0]!.kind, "fault_model_witness");
  for (const manifest of variants) assert.throws(() => parseGuardManifest(manifest));
});

test("a fault-model witness is fault_model_proven, counted apart from proven, and keeps its note", (context) => {
  // Arrange
  const root = workspaceFixture(context);
  const scripted = scriptedRunner(root, [passed, failedWithSignal, failedWithSignal]);
  const guard = { id: "G58", title: "expire once", removals: [removal(), faultModel()] };

  // Act
  const outcome = witnessGroup(workspace(root, scripted.runner), guard, new Map());
  const receipt = buildReceipt(
    { sourceCommit: "abc", overlayPaths: [], manifest: "m.json", selection: ["G58"] },
    [outcome],
  );
  const written = JSON.parse(JSON.stringify(receipt)) as typeof receipt;

  // Assert
  assert.deepEqual(
    outcome.removals.map((removed) => [removed.kind, removed.status]),
    [
      ["witness", "proven"],
      ["fault_model_witness", "fault_model_proven"],
    ],
  );
  assert.equal(outcome.status, "fault_model_proven");
  assert.deepEqual(
    [receipt.removalCounts.proven, receipt.removalCounts.fault_model_proven],
    [1, 1],
  );
  assert.deepEqual([receipt.groupCounts.proven, receipt.groupCounts.fault_model_proven], [0, 1]);
  const kept = written.guards[0]!.removals[1]!;
  assert.equal(
    kept.kind === "fault_model_witness" && kept.faultModelNote,
    faultModel().faultModelNote,
  );
  assert.equal(runExitCode([outcome]), 0);
});

test("a run with any unsettled site fails, whatever its sealed or fault-model sites", () => {
  // Arrange
  const sealedOutcome: RemovalOutcome = {
    kind: "sealed",
    site: "sealed",
    file: "src/guard.rs",
    sealedBy: [{ file: "src/admission.rs", find: "admit" }],
    status: "sealed_by_invariant",
    durationMs: 0,
    excerpt: "",
  };

  // Act
  const exits = [
    runExitCode([group([sealedOutcome, witnessed("proven")])]),
    runExitCode([group([witnessed("fault_model_proven"), witnessed("proven")])]),
    runExitCode([group([sealedOutcome, witnessed("zero_match")])]),
    runExitCode([group([witnessed("proven"), witnessed("failed_to_catch")])]),
    runExitCode([group([witnessed("wrong_signal")])]),
    runExitCode([group([witnessed("multiple_matches")])]),
    runExitCode([group([witnessed("proven")]), group([witnessed("baseline_failed")])]),
  ];

  // Assert
  assert.deepEqual(exits, [0, 0, 1, 1, 1, 1, 1]);
  assert.equal(groupStatus([sealedOutcome, witnessed("zero_match")]), "zero_match");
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
  assert.ok(!scripted.calls[0]!.command.some((argument) => argument.includes("test(=")));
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

test("the scratch build always names its checked directory and never inherits the C compilers", () => {
  // Arrange
  const live = { CARGO_TARGET_DIR: "/live/target", CC: "cc", CXX: "c++", PATH: "/bin" };

  // Act
  const env = cargoEnvironment(live, "/scratch/worktree/target");

  // Assert
  assert.equal(env.CARGO_TARGET_DIR, "/scratch/worktree/target");
  assert.equal(env.CC, undefined);
  assert.equal(env.CXX, undefined);
  assert.equal(env.PATH, "/bin");
});

test("a build directory that is, holds or sits beside the live target is refused", (context) => {
  // Arrange
  const repository = temporaryDirectory(context, "guard-witness-repo-");
  const scratchRoot = join(repository, "target/guard-witness");
  const elsewhere = temporaryDirectory(context, "guard-witness-build-");
  const target = (requested?: string) => scratchTargetDirectory(repository, scratchRoot, requested);

  // Act
  const defaultTarget = target();
  const outside = target(elsewhere);

  // Assert
  assert.equal(defaultTarget, join(scratchRoot, "worktree/target"));
  assert.equal(outside, elsewhere);
  assert.throws(() => target(join(repository, "target")), /is or contains the live/);
  assert.throws(() => target(repository), /is or contains the live/);
  assert.throws(() => target(join(repository, "target/debug")), /inside the live .*debug/);
  assert.throws(() => target(join(repository, "target/debug/deps")), /inside the live .*debug/);
  assert.throws(() => target(join(repository, "target/other")), /outside the scratch root/);
  assert.throws(() => target(scratchRoot), /outside the scratch root/);
});

/** A manifest file naming one witnessed guard, for runs that must refuse before testing. */
function oneGuardRun(
  context: TestContext,
  overrides: (repository: string) => Partial<GuardRunOptions> = () => ({}),
) {
  const repository = temporaryDirectory(context, "guard-witness-repo-");
  const manifestPath = join(repository, "manifest.json");
  writeFileSync(
    manifestPath,
    JSON.stringify({ guardMap: "m", guards: [{ id: "G01", title: "x", removals: [removal()] }] }),
  );
  const calls: (readonly string[])[] = [];
  const runner: CommandRunner = (command) => {
    calls.push(command);
    throw new Error(`unexpected command ${command.join(" ")}`);
  };
  const options: GuardRunOptions = {
    mode: "run",
    selection: { kind: "ids", ids: ["G01"] },
    receiptPath: undefined,
    scratchRoot: undefined,
    targetDirectory: undefined,
    manifestPath,
    discoverFilter: undefined,
    ...overrides(repository),
  };
  const run = () => runGuards(options, repository, runner, () => new Date(0));
  return { repository, calls, run };
}

test("a run refuses an overlapping build directory before touching any checkout or lock", (context) => {
  // Arrange
  const liveTarget = oneGuardRun(context, (repository) => ({
    targetDirectory: join(repository, "target"),
  }));
  const liveDebug = oneGuardRun(context, (repository) => ({
    targetDirectory: join(repository, "target/debug"),
  }));

  // Act
  assert.throws(liveTarget.run, /refusing build directory .*: it is or contains the live/);
  assert.throws(liveDebug.run, /refusing build directory .*: it is inside the live .*debug/);

  // Assert
  assert.equal(liveTarget.calls.length + liveDebug.calls.length, 0);
  assert.equal(existsSync(join(liveTarget.repository, "target/guard-witness/run.lock")), false);
});

test("a second run refuses while a live run holds the scratch lock, and a dead holder is reclaimed", (context) => {
  // Arrange
  const held = oneGuardRun(context);
  const scratchRoot = join(held.repository, "target/guard-witness");
  mkdirSync(scratchRoot, { recursive: true });
  const lockPath = join(scratchRoot, "run.lock");
  const options = { pid: process.pid, now: () => new Date(0), isProcessAlive };
  const release = acquireRunLock(lockPath, options);
  const exited = spawnSync("true");
  const stalePath = join(scratchRoot, "stale.lock");
  writeFileSync(
    stalePath,
    JSON.stringify({ pid: exited.pid, acquiredAt: "1970-01-01T00:00:00.000Z" }),
  );
  const unreadablePath = join(scratchRoot, "unreadable.lock");
  writeFileSync(unreadablePath, "not a lock");

  // Act
  const concurrentRun = () => held.run();
  const concurrentLock = () => acquireRunLock(lockPath, { ...options, pid: process.pid + 1 });
  assert.throws(concurrentRun, new RegExp(`another guard witness run \\(pid ${process.pid}`));
  assert.throws(concurrentLock, /another guard witness run/);
  release();
  const reacquired = acquireRunLock(lockPath, options);
  const reclaimed = acquireRunLock(stalePath, options);

  // Assert
  assert.equal(held.calls.length, 0);
  assert.equal(isProcessAlive(exited.pid), false);
  assert.equal(JSON.parse(readFileSync(stalePath, "utf8")).pid, process.pid);
  assert.throws(() => acquireRunLock(unreadablePath, options), /names no guard witness run/);
  reacquired();
  reclaimed();
  assert.equal(existsSync(lockPath), false);
  assert.equal(existsSync(stalePath), false);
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

function committedRepository(context: TestContext, prefix: string): string {
  const live = temporaryDirectory(context, prefix);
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
  return live;
}

test("the scratch worktree carries live changes, never writes the live checkout and detects drift", (context) => {
  // Arrange
  const live = committedRepository(context, "guard-witness-live-");
  const scratchRoot = temporaryDirectory(context, "guard-witness-scratch-");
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
  assert.ok(existsSync(join(first.root, scratchOwnerMarkerName)));
  assert.equal(scratchGuard, `${guardedSource}// live edit\n`);
  assert.equal(existsSync(join(second.root, "src/gone.rs")), false);
  assert.equal(existsSync(join(second.root, "tests/new_witness.rs")), false);
  assert.equal(readFileSync(join(live, "src/guard.rs"), "utf8"), `${guardedSource}// live edit\n`);
  assert.throws(() => verifyScratchUnchanged(runProcess, second), /changed during the guard run/);
});

test("an existing scratch directory without the runner's owner marker is never checked out or cleaned", (context) => {
  // Arrange: a Git checkout the runner did not create, then a copied marker in another repository.
  const live = committedRepository(context, "guard-witness-live-");
  const scratchRoot = temporaryDirectory(context, "guard-witness-scratch-");
  const unowned = join(scratchRoot, "worktree");
  mkdirSync(unowned);
  git(unowned, "init", "--quiet");
  write(unowned, "src/guard.rs", "// someone else's work\n");
  writeFileSync(
    join(scratchRoot, "overlay.json"),
    JSON.stringify({ untrackedPaths: ["src/guard.rs"] }),
  );
  const forged = { owner: "approval-guard-witness", repositoryRoot: live, worktree: unowned };

  // Act
  const withoutMarker = () => prepareScratch(runProcess, live, scratchRoot);
  assert.throws(withoutMarker, /refusing to reuse .*has no \.approval-guard-scratch-owner\.json/);
  writeFileSync(join(unowned, scratchOwnerMarkerName), JSON.stringify(forged));
  const withForgedMarker = () => prepareScratch(runProcess, live, scratchRoot);

  // Assert
  assert.throws(withForgedMarker, /belongs to another repository/);
  assert.equal(readFileSync(join(unowned, "src/guard.rs"), "utf8"), "// someone else's work\n");
});
