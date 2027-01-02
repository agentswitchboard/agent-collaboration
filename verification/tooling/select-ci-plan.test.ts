import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type CiPlan,
  deriveCiPlanFromInputs,
  evaluatePrecheck,
  isPureDocPath,
  isPureReleaseVersionFileSet,
  isUbicloudTestBuilderRunner,
  isVerifiedPureReleaseVersionBump,
  type WorkspaceMetadata,
} from "./select-ci-plan.ts";
import { isGlobalFullPath } from "./ci-path-obligations.ts";
import { buildVerificationInputIndex } from "./verification-input-index.ts";
import {
  type LockfileChange,
  type ObservationSchemaChange,
  PROVIDER_OBSERVATION_SCHEMA_PATH,
  RELEASE_VERSION_FILES,
  type WorkspaceManifestChange,
} from "./workspace-version-change.ts";

const repositoryRoot = "/workspace";

interface FixturePackage {
  readonly name: string;
  readonly dir: string;
  readonly dependencies?: readonly string[];
  readonly buildDependencies?: readonly string[];
  readonly devDependencies?: readonly string[];
}

const packages: readonly FixturePackage[] = [
  { name: "collaboration-central-core", dir: "crates/collaboration-central-core" },
  {
    name: "collaboration-central-cloudflare",
    dir: "crates/collaboration-central-cloudflare",
    dependencies: ["collaboration-central-core"],
    devDependencies: ["worker-test-support"],
  },
  {
    name: "collaboration-central-conformance",
    dir: "crates/collaboration-central-conformance",
    dependencies: ["worker-runtime"],
  },
  {
    name: "worker-runtime",
    dir: "crates/worker-runtime",
    devDependencies: ["runtime-tests"],
  },
  {
    name: "worker-test-support",
    dir: "crates/worker-test-support",
    dependencies: ["fixture-reader"],
    buildDependencies: ["fixture-builder"],
    devDependencies: ["support-tests"],
  },
  { name: "fixture-reader", dir: "crates/fixture-reader" },
  { name: "fixture-builder", dir: "crates/fixture-builder" },
  { name: "runtime-tests", dir: "crates/runtime-tests" },
  { name: "support-tests", dir: "crates/support-tests" },
  {
    name: "collaboration-central-tokio",
    dir: "crates/collaboration-central-tokio",
    dependencies: ["collaboration-central-core", "fleet-store-sqlx"],
    devDependencies: ["central-link-client"],
  },
  { name: "fleet-store-sqlx", dir: "crates/fleet-store-sqlx" },
  { name: "central-link-client", dir: "crates/central-link-client" },
  {
    name: "codex-router-cli",
    dir: "crates/codex-router-cli",
    dependencies: ["agent-session-inventory", "switchboard-agent-skill"],
  },
  { name: "switchboard-agent-skill", dir: "crates/switchboard-agent-skill" },
  { name: "fleet-actor-identity", dir: "crates/fleet-actor-identity" },
  { name: "agent-session-inventory", dir: "crates/agent-session-inventory" },
  {
    name: "codex-router-quota-reset-test-harness",
    dir: "crates/codex-router-quota-reset-test-harness",
    dependencies: ["codex-router-cli"],
  },
  { name: "agent-collaboration-tui", dir: "crates/agent-collaboration-tui" },
  { name: "codex-router-debug-hosts", dir: "crates/codex-router-debug-hosts" },
  {
    name: "agent-collaboration",
    dir: "crates/agent-collaboration",
    dependencies: ["agent-session-inventory", "switchboard-agent-skill"],
  },
  {
    name: "codex-router-host",
    dir: "crates/codex-router-host",
    dependencies: ["switchboard-agent-skill"],
  },
  { name: "acp-client-runtime", dir: "crates/acp-client-runtime" },
  {
    name: "acp-provider-adapters",
    dir: "crates/acp-provider-adapters",
    devDependencies: ["node-test-fixture"],
  },
  { name: "node-test-fixture", dir: "crates/node-test-fixture" },
  { name: "workspace-architecture-check", dir: "crates/workspace-architecture-check" },
  { name: "sqlx-durable-object-core", dir: "crates/sqlx-durable-object-core" },
];

const metadata: WorkspaceMetadata = {
  workspace_members: packages.map((pkg) => `${pkg.name}-id`),
  packages: [
    ...packages.map((pkg) => ({
      id: `${pkg.name}-id`,
      name: pkg.name,
      manifest_path: `${repositoryRoot}/${pkg.dir}/Cargo.toml`,
      dependencies: [
        ...(pkg.dependencies ?? []).map((name) => ({ name, kind: null })),
        ...(pkg.buildDependencies ?? []).map((name) => ({ name, kind: "build" as const })),
        ...(pkg.devDependencies ?? []).map((name) => ({ name, kind: "dev" as const })),
      ],
    })),
    {
      id: "serde-ext",
      name: "serde",
      manifest_path: "/registry/serde/Cargo.toml",
      dependencies: [],
    },
  ],
};

const explicitVersionPackages = new Set(["sqlx-durable-object-core"]);

// Repository contents the verification index scans: who launches which fixture.
const repositoryFiles: Readonly<Record<string, string>> = {
  ...Object.fromEntries(
    packages.map((pkg) => [
      `${pkg.dir}/Cargo.toml`,
      explicitVersionPackages.has(pkg.name)
        ? '[package]\nversion = "0.2.0"\n'
        : "[package]\nversion.workspace = true\n",
    ]),
  ),
  ".github/workflows/ci.yml": [
    "run: node verification/tooling/check-tui-input-ownership.ts",
    "run: node verification/tooling/prepare-sqlx.ts --check",
    "run: node verification/tooling/check-agent-skills-drift.ts",
  ].join("\n"),
  "verification/tooling/check-tui-input-ownership.ts": 'import "./rust-source-mask.ts";\n',
  "verification/tooling/check-agent-skills-drift.ts":
    'import "./cli-subcommands.json" with { type: "json" };\n',
  "verification/tooling/cli-subcommands.json": "{}\n",
  "crates/codex-router-cli/src/cli_argument_parsing_test.rs":
    'include_str!("../../../verification/tooling/cli-subcommands.json");',
  "crates/agent-collaboration/src/link_command_groups_test.rs":
    'include_str!("../../../verification/tooling/cli-subcommands.json");',
  "verification/tooling/rust-source-mask.ts": "export {};\n",
  "verification/tooling/prepare-sqlx.ts": "export {};\n",
  "verification/tooling/proof.test.ts": "export {};\n",
  "verification/fixtures/permission-mode-agent.ts": 'import "../exact-json.ts";\n',
  "verification/fixtures/native-claude-background-agent.ts": "export {};\n",
  "verification/fixtures/orphan-agent.ts": "export {};\n",
  "verification/fixtures/orphan-agent.test.ts": "export {};\n",
  "verification/exact-json.ts": "export {};\n",
  "verification/receipt.ts": "export {};\n",
  "verification/targets/workerd-central.test.ts": 'import "../receipt.ts";\n',
  "crates/acp-client-runtime/tests/integration/owner_permission_modes.rs":
    'const AGENT: &str = "/../../verification/fixtures/permission-mode-agent.ts";\n',
  "crates/acp-provider-adapters/tests/integration/permission_mode_admission.rs":
    'node_test_fixture::fixture_program("permission-mode-agent.ts");\n',
  "crates/node-test-fixture/src/lib.rs": '.join("../../verification/fixtures")\n',
  "crates/codex-router-quota-reset-test-harness/tests/e2e/claude_terminal_lifecycle/mod.rs":
    'root.join("verification/fixtures/native-claude-background-agent.ts");\n',
  // A file that names a fixture under a different tree is not a launch.
  "crates/agent-collaboration-tui/src/lib.rs": "// scripts/verification/fixtures/orphan-agent.ts\n",
};

const verificationInputs = buildVerificationInputIndex({
  trackedPaths: Object.keys(repositoryFiles),
  readText: (path) => repositoryFiles[path],
});

function plan(
  changedPaths: readonly string[],
  manifests: {
    readonly workspaceManifest?: WorkspaceManifestChange;
    readonly lockfile?: LockfileChange;
    readonly observationSchema?: ObservationSchemaChange;
    readonly eventName?: string;
    readonly mergeQueueActive?: boolean;
    readonly testBuilderUsesUbicloud?: boolean;
  } = {},
): CiPlan {
  return deriveCiPlanFromInputs({
    mergeQueueActive: manifests.mergeQueueActive === true,
    testBuilderUsesUbicloud: manifests.testBuilderUsesUbicloud === true,
    eventName: manifests.eventName ?? "pull_request",
    changedPaths,
    metadata,
    repositoryRoot,
    workspaceManifest: manifests.workspaceManifest ?? { kind: "unchanged" },
    lockfile: manifests.lockfile ?? { kind: "unchanged" },
    observationSchema: manifests.observationSchema ?? { kind: "unchanged" },
    verificationInputs,
  });
}

test("documentation-only changes need neither Cargo nor any job beyond the gate", (): void => {
  assert.equal(isPureDocPath("docs/specs/foo.md"), true);
  assert.equal(isPureDocPath("README.md"), true);
  assert.equal(isPureDocPath("verification/tooling/check.ts"), false);
  assert.deepEqual(
    evaluatePrecheck(
      "pull_request",
      ["docs/specs/foo.md", "docs/agent-guidance-notes/foo.md"],
      verificationInputs,
    ),
    { cacheWarm: false, needsCargo: false, docsOnly: true, tsOnly: false },
  );
  const docsPlan = plan(["docs/specs/foo.md"]);
  assert.equal(docsPlan.mode, "docs");
  assert.equal(docsPlan.maxTestShards, 1);
});

test("each agent guidance tree reaches the TypeScript checks alongside ordinary docs", (): void => {
  for (const guidancePath of [
    "docs/agent-guidance/agent-collaboration.md",
    ".agents/skills/verify-codex-router/references/interactive-session-admission.md",
  ]) {
    const changedPaths = ["docs/specs/foo.md", guidancePath];
    assert.equal(isPureDocPath(guidancePath), false, guidancePath);
    assert.deepEqual(evaluatePrecheck("pull_request", changedPaths, verificationInputs), {
      cacheWarm: false,
      needsCargo: false,
      docsOnly: false,
      tsOnly: true,
    });
    const guidancePlan = plan(changedPaths);
    assert.equal(guidancePlan.mode, "ts_only", guidancePath);
    assert.equal(guidancePlan.runTs, true, guidancePath);
    assert.equal(guidancePlan.runRust, false, guidancePath);
    assert.equal(guidancePlan.runTests, false, guidancePath);
  }
});

test("a skill is compiled into the programs, so its text alone runs the crates that carry and check it", (): void => {
  const changed = ["agent-skills/agent-collaboration/references/new.md"];
  assert.deepEqual(evaluatePrecheck("pull_request", changed, verificationInputs), {
    cacheWarm: false,
    needsCargo: true,
    docsOnly: false,
    tsOnly: false,
  });
  const skillPlan = plan(changed);
  assert.equal(skillPlan.mode, "scoped");
  assert.equal(skillPlan.runRust, true);
  assert.equal(skillPlan.runTests, true);
  for (const name of [
    "switchboard-agent-skill",
    "fleet-actor-identity",
    "agent-collaboration",
    "codex-router-host",
    "codex-router-cli",
  ]) {
    assert.ok(skillPlan.testPackages.includes(name), name);
  }
});

test("isolated TypeScript tooling with no Rust consumer or CI guard stays TypeScript-only", (): void => {
  const changed = ["review/src/index.ts", "verification/tooling/proof.test.ts"];
  assert.deepEqual(evaluatePrecheck("pull_request", changed, verificationInputs), {
    cacheWarm: false,
    needsCargo: false,
    docsOnly: false,
    tsOnly: true,
  });
  const tsPlan = plan(changed);
  assert.equal(tsPlan.mode, "ts_only");
  assert.equal(tsPlan.runRust, false);
  assert.equal(tsPlan.runTests, false);
  assert.equal(tsPlan.maxTestShards, 1);
  // A TS-only fixture test is not a Rust launch target.
  assert.equal(plan(["verification/fixtures/orphan-agent.test.ts"]).mode, "ts_only");
});

test("a fixture edit or deletion runs the Rust crates that launch it, by path or by name", (): void => {
  for (const fixturePlan of [
    plan(["verification/fixtures/permission-mode-agent.ts"]),
    plan(["verification/fixtures/permission-mode-agent.ts", "docs/notes.md"]),
  ]) {
    assert.equal(fixturePlan.mode, "scoped");
    assert.equal(fixturePlan.runRust, true);
    assert.equal(fixturePlan.runTests, true);
    assert.deepEqual(fixturePlan.testPackages, ["acp-client-runtime", "acp-provider-adapters"]);
  }

  // Deleted from the tree: the unchanged Rust launcher still names it.
  const deletedFixture = buildVerificationInputIndex({
    trackedPaths: Object.keys(repositoryFiles).filter(
      (path) => path !== "verification/fixtures/native-claude-background-agent.ts",
    ),
    readText: (path) => repositoryFiles[path],
  });
  const deletedPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["verification/fixtures/native-claude-background-agent.ts"],
    metadata,
    repositoryRoot,
    workspaceManifest: { kind: "unchanged" },
    lockfile: { kind: "unchanged" },
    verificationInputs: deletedFixture,
  });
  assert.equal(deletedPlan.mode, "scoped");
  assert.equal(deletedPlan.runQuota, true);
  assert.equal(deletedPlan.runRust, true);
  assert.deepEqual(deletedPlan.cyclePackages, ["codex-router-quota-reset-test-harness"]);
});

test("a module imported by a fixture reaches that fixture's Rust consumers, even if deleted", (): void => {
  const importedPlan = plan(["verification/exact-json.ts"]);
  assert.equal(importedPlan.mode, "scoped");
  assert.deepEqual(importedPlan.testPackages, ["acp-client-runtime", "acp-provider-adapters"]);

  const withoutImported = buildVerificationInputIndex({
    trackedPaths: Object.keys(repositoryFiles).filter(
      (path) => path !== "verification/exact-json.ts",
    ),
    readText: (path) => repositoryFiles[path],
  });
  const deletedImportedPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["verification/exact-json.ts"],
    metadata,
    repositoryRoot,
    workspaceManifest: { kind: "unchanged" },
    lockfile: { kind: "unchanged" },
    verificationInputs: withoutImported,
  });
  assert.equal(deletedImportedPlan.mode, "scoped");
  assert.deepEqual(deletedImportedPlan.testPackages, [
    "acp-client-runtime",
    "acp-provider-adapters",
  ]);
});

test("a fixture that no Rust code can be shown to launch fails closed to a full run", (): void => {
  const orphanPlan = plan(["verification/fixtures/orphan-agent.ts"]);
  assert.equal(orphanPlan.mode, "full");
  assert.equal(orphanPlan.runRust, true);
  assert.equal(orphanPlan.runWorker, true);
});

test("CI guard scripts and the modules they import run the Rust jobs that execute them, even when deleted", (): void => {
  for (const guard of [
    "verification/tooling/check-tui-input-ownership.ts",
    "verification/tooling/rust-source-mask.ts",
    "verification/tooling/prepare-sqlx.ts",
    "verification/tooling/check-agent-skills-drift.ts",
  ]) {
    assert.equal(evaluatePrecheck("pull_request", [guard], verificationInputs).needsCargo, true);
    const guardPlan = plan([guard]);
    assert.equal(guardPlan.mode, "scoped", guard);
    assert.equal(guardPlan.runRust, true, guard);
    assert.equal(guardPlan.runTests, false, guard);
    assert.equal(guardPlan.runWorker, false, guard);

    const withoutGuard = buildVerificationInputIndex({
      trackedPaths: Object.keys(repositoryFiles).filter((path) => path !== guard),
      readText: (path) => repositoryFiles[path],
    });
    assert.equal(evaluatePrecheck("pull_request", [guard], withoutGuard).needsCargo, true, guard);
    assert.equal(
      deriveCiPlanFromInputs({
        eventName: "pull_request",
        changedPaths: [guard],
        metadata,
        repositoryRoot,
        workspaceManifest: { kind: "unchanged" },
        lockfile: { kind: "unchanged" },
        verificationInputs: withoutGuard,
      }).runRust,
      true,
      guard,
    );
  }
});

test("subcommand table changes reach the Rust tests for both of its CLI consumers", (): void => {
  const tablePlan = plan(["verification/tooling/cli-subcommands.json"]);
  assert.equal(tablePlan.mode, "scoped");
  assert.equal(tablePlan.runRust, true);
  assert.equal(tablePlan.runTests, true);
  assert.deepEqual(tablePlan.testPackages, ["agent-collaboration", "codex-router-cli"]);
});

test("offline SQLx metadata runs SQLx checks, Worker conformance and the quota stage together", (): void => {
  const sqlxPlan = plan([".sqlx/query-0123.json"]);
  assert.equal(sqlxPlan.mode, "scoped");
  assert.equal(sqlxPlan.runRust, true);
  assert.equal(sqlxPlan.runWorker, true);
  assert.deepEqual(sqlxPlan.workerTriggers, ["worker_tooling"]);
  assert.equal(sqlxPlan.runQuota, true);
});

test("Worker TypeScript targets and their imports run the Worker jobs", (): void => {
  const targetPlan = plan(["verification/receipt.ts"]);
  assert.equal(targetPlan.mode, "scoped");
  assert.equal(targetPlan.runWorker, true);
  assert.deepEqual(targetPlan.workerTriggers, ["worker_tooling"]);
});

test("scoped leaf Mac crate edits skip Worker, Quota, and unrelated crates", (): void => {
  const leafPlan = plan(["crates/agent-collaboration-tui/src/lib.rs"]);
  assert.equal(leafPlan.mode, "scoped");
  assert.equal(leafPlan.runRust, true);
  assert.equal(leafPlan.runWorker, false);
  assert.equal(leafPlan.runQuota, false);
  assert.equal(leafPlan.runE2e, false);
  assert.equal(leafPlan.needsKeychainFeature, false);
  assert.deepEqual(leafPlan.cyclePackages, ["agent-collaboration-tui"]);
  assert.deepEqual(leafPlan.testPackages, ["agent-collaboration-tui"]);
  assert.equal(leafPlan.maxTestShards, 2);
});

test("shared crate edits propagate to transitive reverse dependents without touching Worker", (): void => {
  const sharedPlan = plan(["crates/agent-session-inventory/src/lib.rs"]);
  assert.equal(sharedPlan.runWorker, false);
  assert.equal(sharedPlan.runQuota, true);
  assert.equal(sharedPlan.runE2e, true);
  assert.equal(sharedPlan.needsKeychainFeature, true);
  assert.deepEqual(sharedPlan.testPackages, [
    "agent-collaboration",
    "agent-session-inventory",
    "codex-router-cli",
  ]);
});

test("Worker bundle dependencies run Worker conformance while main always runs full", (): void => {
  const workerPlan = plan(["crates/collaboration-central-core/src/lib.rs"]);
  assert.equal(workerPlan.mode, "scoped");
  assert.equal(workerPlan.maxTestShards, 4);
  assert.equal(workerPlan.runWorker, true);
  assert.ok(workerPlan.workerTriggers.includes("worker_bundle_dependency"));
  assert.deepEqual(workerPlan.testPackages, [
    "collaboration-central-cloudflare",
    "collaboration-central-core",
    "collaboration-central-tokio",
  ]);

  const mainPush = plan(["docs/readme.md"], { eventName: "push" });
  assert.equal(mainPush.mode, "full");
  assert.equal(mainPush.runWorker, true);
  assert.equal(mainPush.maxTestShards, 6);
  assert.equal(mainPush.runWireContracts, true);
  assert.equal(workerPlan.runWireContracts, true);
  assert.equal(workerPlan.runRust, true);
  const architecture = plan(["crates/workspace-architecture-check/src/lib.rs"]);
  assert.equal(architecture.runTests, true);
  assert.equal(architecture.runRust, true);
  assert.equal(architecture.runWireContracts, false);
});

test("Worker roots include direct dev dependencies and their build and runtime inputs only", (): void => {
  for (const name of [
    "worker-runtime",
    "worker-test-support",
    "fixture-reader",
    "fixture-builder",
  ]) {
    const selected = plan([`crates/${name}/src/lib.rs`]);
    assert.equal(selected.runWorker, true, name);
    assert.deepEqual(selected.workerTriggers, ["worker_bundle_dependency"], name);
  }
  for (const name of ["support-tests", "runtime-tests"]) {
    const selected = plan([`crates/${name}/src/lib.rs`]);
    assert.equal(selected.runWorker, false, name);
    assert.deepEqual(selected.workerTriggers, [], name);
    assert.ok(selected.testPackages.includes(name), name);
  }
});

test("native Central host production inputs run both hosts' proofs; its test-only files do not", (): void => {
  const alarmOwner = plan(["crates/collaboration-central-tokio/src/workspace_alarm_owner.rs"]);
  assert.equal(alarmOwner.runWorker, true);
  assert.deepEqual(alarmOwner.workerTriggers, ["native_central_host_parity"]);
  assert.ok(plan(["crates/collaboration-central-tokio/src/test_support.rs"]).runWorker);
  assert.ok(plan(["crates/collaboration-central-tokio/Cargo.toml"]).runWorker);
  // A native-only production dependency of the host changes its behavior too.
  assert.deepEqual(plan(["crates/fleet-store-sqlx/src/lib.rs"]).workerTriggers, [
    "native_central_host_parity",
  ]);

  const testOnly = plan([
    "crates/collaboration-central-tokio/tests/integration/workspace_link/fixture.rs",
  ]);
  assert.equal(testOnly.mode, "scoped");
  assert.equal(testOnly.runWorker, false);
  assert.deepEqual(testOnly.testPackages, ["collaboration-central-tokio"]);
  // A dev-only dependency of the host is not part of its production behavior.
  assert.equal(plan(["crates/central-link-client/src/lib.rs"]).runWorker, false);
});

test("a workspace version bump checks the release targets alongside any other obligation", (): void => {
  const bump = {
    workspaceManifest: {
      kind: "version_only",
      baseVersion: "0.1.181",
      headVersion: "0.1.182",
    },
  } as const;
  const lockBump: LockfileChange = {
    kind: "local_versions_only",
    changedMemberVersions: new Map([
      ["codex-router-cli", "0.1.182"],
      ["agent-collaboration", "0.1.182"],
    ]),
    changedMemberBaseVersions: new Map([
      ["codex-router-cli", "0.1.181"],
      ["agent-collaboration", "0.1.181"],
    ]),
  };

  const isolated = plan(["Cargo.toml", "Cargo.lock"], { ...bump, lockfile: lockBump });
  assert.equal(isolated.mode, "scoped");
  assert.equal(isolated.runWorker, false);
  assert.equal(isolated.runE2e, true);
  assert.equal(isolated.runQuota, true);
  assert.equal(isolated.needsKeychainFeature, true);
  assert.deepEqual(isolated.cyclePackages, ["agent-collaboration", "codex-router-cli"]);

  const withArchitecture = plan(
    ["Cargo.toml", "Cargo.lock", "crates/workspace-architecture-check/src/lib.rs"],
    { ...bump, lockfile: lockBump },
  );
  assert.deepEqual(withArchitecture.cyclePackages, [
    "agent-collaboration",
    "codex-router-cli",
    "workspace-architecture-check",
  ]);
  assert.ok(withArchitecture.testPackages.includes("codex-router-cli"));
  assert.equal(withArchitecture.needsKeychainFeature, true);

  const withWorkerTooling = plan(
    ["Cargo.toml", "Cargo.lock", "scripts/tooling/run-central-workerd.mjs"],
    { ...bump, lockfile: lockBump },
  );
  assert.equal(withWorkerTooling.runWorker, true);
  assert.deepEqual(withWorkerTooling.cyclePackages, ["agent-collaboration", "codex-router-cli"]);
  assert.equal(withWorkerTooling.runE2e, true);
});

test("lockfile changes must each be explained by a manifest change, or the run is full", (): void => {
  const cliOwnBump: LockfileChange = {
    kind: "local_versions_only",
    changedMemberVersions: new Map([["agent-collaboration-tui", "0.2.0"]]),
  };
  // The member's own manifest explains its new lock version.
  const explained = plan(["Cargo.lock", "crates/agent-collaboration-tui/Cargo.toml"], {
    lockfile: cliOwnBump,
  });
  assert.equal(explained.mode, "scoped");
  assert.deepEqual(explained.cyclePackages, ["agent-collaboration-tui"]);

  // A standalone lock edit with no manifest change behind it.
  assert.equal(plan(["Cargo.lock"], { lockfile: cliOwnBump }).mode, "full");
  // A version that differs from the bumped workspace version is unexplained.
  assert.equal(
    plan(["Cargo.toml", "Cargo.lock"], {
      workspaceManifest: { kind: "version_only", baseVersion: "0.1.181", headVersion: "0.1.182" },
      lockfile: {
        kind: "local_versions_only",
        changedMemberVersions: new Map([["codex-router-cli", "0.1.999"]]),
      },
    }).mode,
    "full",
  );
  // A workspace version bump never masks an explicit-version member lock change.
  assert.equal(
    plan(["Cargo.toml", "Cargo.lock"], {
      workspaceManifest: { kind: "version_only", baseVersion: "0.1.181", headVersion: "0.1.182" },
      lockfile: {
        kind: "local_versions_only",
        changedMemberVersions: new Map([
          ["codex-router-cli", "0.1.182"],
          ["sqlx-durable-object-core", "0.1.182"],
        ]),
        changedMemberBaseVersions: new Map([
          ["codex-router-cli", "0.1.181"],
          ["sqlx-durable-object-core", "0.2.0"],
        ]),
      },
    }).mode,
    "full",
  );
  assert.equal(plan(["Cargo.lock"], { lockfile: { kind: "other" } }).mode, "full");
  assert.equal(plan(["Cargo.toml"], { workspaceManifest: { kind: "other" } }).mode, "full");
});

test("unknown unmapped paths fail closed to full validation", (): void => {
  const unmapped = plan(["crates/deleted-legacy-crate/src/lib.rs"]);
  assert.equal(unmapped.mode, "full");
  assert.equal(unmapped.maxTestShards, 6);
  assert.equal(unmapped.runWorker, true);
  assert.equal(plan(["scripts/tooling/new-release-helper.sh"]).mode, "full");
});

test("quota TUI support and Worker tooling run their stages without a full fallback", (): void => {
  const tuiSupport = plan(["scripts/verification/tui/src/app.ts"]);
  assert.equal(tuiSupport.mode, "scoped");
  assert.equal(tuiSupport.runRust, true);
  assert.equal(tuiSupport.runQuota, true);
  assert.equal(tuiSupport.runWorker, false);
  assert.equal(tuiSupport.runTests, false);

  const workerScript = plan(["scripts/tooling/central-sql-limit-worker.mjs"]);
  assert.equal(workerScript.mode, "scoped");
  assert.equal(workerScript.runRust, true);
  assert.equal(workerScript.runWorker, true);
  assert.equal(workerScript.runQuota, false);
  assert.equal(workerScript.runTests, false);
  assert.equal(workerScript.maxTestShards, 1);
});

test("CI workflow Worker-lane guards retain runWorker through transitive imports", (): void => {
  const workflowFiles: Readonly<Record<string, string>> = {
    ".github/workflows/ci.yml": [
      "name: Validate changes",
      "jobs:",
      "  checks-sqlx:",
      "    steps:",
      "      - run: node verification/tooling/prepare-sqlx.ts --check",
      "  deploy-wasm:",
      "    steps:",
      "      - run: node verification/tooling/check-central-worker-bundle.ts production",
      "  wasm-test-builder:",
      "    steps:",
      "      - run: node verification/tooling/bridge-guard.ts",
      "  worker-ts:",
      "    steps:",
      "      - run: node verification/tooling/ts-guard.ts",
      "  worker-shards:",
      "    steps:",
      "      - run: node verification/tooling/shard-guard.ts",
    ].join("\n"),
    "verification/tooling/prepare-sqlx.ts": 'import { sqlxPaths } from "./sqlx-helper.ts";\n',
    "verification/tooling/sqlx-helper.ts": "export const sqlxPaths = [];\n",
    "verification/tooling/check-central-worker-bundle.ts": [
      'import { conformanceMarkers } from "./worker-bundle-markers.ts";',
      'import { retiredMarkers } from "./worker-retired-markers.ts";',
      'import { testSupportMarkers } from "./worker-test-support-markers.ts";',
    ].join("\n"),
    "verification/tooling/worker-bundle-markers.ts": "export const conformanceMarkers = [];\n",
    "verification/tooling/worker-retired-markers.ts": "export const retiredMarkers = [];\n",
    "verification/tooling/worker-test-support-markers.ts":
      "export const testSupportMarkers = [];\n",
  };
  const liveIndex = buildVerificationInputIndex({
    trackedPaths: Object.keys(workflowFiles),
    readText: (path) => workflowFiles[path],
  });
  const emptyMetadata: WorkspaceMetadata = { workspace_members: [], packages: [] };

  for (const marker of [
    "verification/tooling/bridge-guard.ts",
    "verification/tooling/ts-guard.ts",
    "verification/tooling/shard-guard.ts",
    "verification/tooling/worker-bundle-markers.ts",
    "verification/tooling/worker-retired-markers.ts",
    "verification/tooling/worker-test-support-markers.ts",
  ]) {
    const selected = deriveCiPlanFromInputs({
      eventName: "pull_request",
      changedPaths: [marker],
      metadata: emptyMetadata,
      repositoryRoot: "/repo",
      workspaceManifest: { kind: "unchanged" },
      lockfile: { kind: "unchanged" },
      verificationInputs: liveIndex,
    });
    assert.equal(selected.mode, "scoped", marker);
    assert.equal(selected.runRust, true, marker);
    assert.equal(selected.runWorker, true, marker);
    assert.deepEqual(selected.workerTriggers, ["worker_tooling"], marker);
  }

  // Generic non-Worker guard helpers stay Rust-scoped without starting Worker jobs.
  const sqlxHelperPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["verification/tooling/sqlx-helper.ts"],
    metadata: emptyMetadata,
    repositoryRoot: "/repo",
    workspaceManifest: { kind: "unchanged" },
    lockfile: { kind: "unchanged" },
    verificationInputs: liveIndex,
  });
  assert.equal(sqlxHelperPlan.mode, "scoped");
  assert.equal(sqlxHelperPlan.runRust, true);
  assert.equal(sqlxHelperPlan.runWorker, false);

  // Even if a Worker marker module is deleted in the PR, the importing guard keeps Worker enabled.
  const withoutMarkerIndex = buildVerificationInputIndex({
    trackedPaths: Object.keys(workflowFiles).filter(
      (path) => path !== "verification/tooling/worker-bundle-markers.ts",
    ),
    readText: (path) => workflowFiles[path],
  });
  const deletedMarkerPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["verification/tooling/worker-bundle-markers.ts"],
    metadata: emptyMetadata,
    repositoryRoot: "/repo",
    workspaceManifest: { kind: "unchanged" },
    lockfile: { kind: "unchanged" },
    verificationInputs: withoutMarkerIndex,
  });
  assert.equal(deletedMarkerPlan.mode, "scoped");
  assert.equal(deletedMarkerPlan.runWorker, true);
  assert.deepEqual(deletedMarkerPlan.workerTriggers, ["worker_tooling"]);
});

test("only an opted-in main push warms the full workspace and Worker caches", () => {
  const paths = ["README.md"];
  for (const mergeQueueActive of [false, true]) {
    const options = { mergeQueueActive };
    assert.deepEqual(evaluatePrecheck("merge_group", paths, verificationInputs, mergeQueueActive), {
      needsCargo: false,
      docsOnly: true,
      tsOnly: false,
      cacheWarm: false,
    });
    assert.equal(plan(paths, { ...options, eventName: "merge_group" }).mode, "docs");
    assert.equal(
      plan(["crates/agent-collaboration-tui/src/lib.rs"], {
        ...options,
        eventName: "merge_group",
      }).mode,
      "full",
    );
    assert.equal(plan(paths, options).mode, "docs");
    assert.equal(
      plan(paths, { ...options, eventName: "push" }).mode,
      mergeQueueActive ? "cache_warm" : "full",
    );
  }
  assert.deepEqual(evaluatePrecheck("push", [], verificationInputs, true), {
    needsCargo: false,
    docsOnly: false,
    tsOnly: false,
    cacheWarm: true,
  });
  assert.deepEqual(plan([], { eventName: "push", mergeQueueActive: true }), {
    mode: "cache_warm",
    docsOnly: false,
    runTs: true,
    runRust: true,
    runVariants: false,
    runWorker: true,
    workerTriggers: ["full_run"],
    runQuota: false,
    runE2e: false,
    runTests: true,
    runWireContracts: false,
    needsKeychainFeature: true,
    cyclePackages: [],
    testPackages: [],
    maxTestShards: 1,
  });
});

test("merge_group allows docs and ts_only with zero Rust obligations and forces full otherwise", () => {
  for (const mergeQueueActive of [false, true]) {
    const options = { eventName: "merge_group", mergeQueueActive } as const;

    const docsPaths = ["docs/specs/foo.md", "README.md"];
    assert.deepEqual(
      evaluatePrecheck("merge_group", docsPaths, verificationInputs, mergeQueueActive),
      { cacheWarm: false, needsCargo: false, docsOnly: true, tsOnly: false },
    );
    const docsPlan = plan(docsPaths, options);
    assert.equal(docsPlan.mode, "docs");
    assert.equal(docsPlan.runTs, false);
    assert.equal(docsPlan.runRust, false);
    assert.equal(docsPlan.runTests, false);
    assert.equal(docsPlan.runWorker, false);

    const tsPaths = [
      "verification/tooling/proof.test.ts",
      "verification/fixtures/orphan-agent.test.ts",
      "scripts/verification/other-helper.ts",
      "review/src/index.ts",
      "docs/agent-guidance/agent-collaboration.md",
      ".agents/skills/verify-codex-router/references/example.md",
      "docs/specs/foo.md",
    ];
    assert.deepEqual(
      evaluatePrecheck("merge_group", tsPaths, verificationInputs, mergeQueueActive),
      { cacheWarm: false, needsCargo: false, docsOnly: false, tsOnly: true },
    );
    const tsPlan = plan(tsPaths, options);
    assert.equal(tsPlan.mode, "ts_only");
    assert.equal(tsPlan.runTs, true);
    assert.equal(tsPlan.runRust, false);
    assert.equal(tsPlan.runTests, false);
    assert.equal(tsPlan.runWorker, false);
    assert.equal(tsPlan.runQuota, false);
    assert.equal(tsPlan.runVariants, false);

    for (const fullPaths of [
      [],
      ["crates/agent-collaboration-tui/src/lib.rs"],
      ["verification/tooling/proof.test.ts", "crates/agent-collaboration-tui/src/lib.rs"],
      ["Cargo.toml", "Cargo.lock"],
      [".github/workflows/ci.yml"],
      [".sqlx/query-0123.json"],
      ["verification/receipt.ts"],
      ["scripts/verification/tui/src/app.ts"],
      ["verification/fixtures/permission-mode-agent.ts"],
      ["verification/tooling/prepare-sqlx.ts"],
      ["agent-skills/agent-collaboration/references/new.md"],
      ["scripts/tooling/new-release-helper.sh"],
    ]) {
      const label = fullPaths.join(",") || "<empty>";
      assert.deepEqual(
        evaluatePrecheck("merge_group", fullPaths, verificationInputs, mergeQueueActive),
        { cacheWarm: false, needsCargo: false, docsOnly: false, tsOnly: false },
        label,
      );
      const fullPlan = plan(fullPaths, {
        ...options,
        workspaceManifest: { kind: "version_only", baseVersion: "0.1.1", headVersion: "0.1.2" },
        lockfile: {
          kind: "local_versions_only",
          changedMemberVersions: new Map([["codex-router-cli", "0.1.2"]]),
        },
      });
      assert.equal(fullPlan.mode, "full", label);
      assert.equal(fullPlan.runRust, true, label);
      assert.equal(fullPlan.runTests, true, label);
      assert.equal(fullPlan.runWorker, true, label);
      assert.equal(fullPlan.runVariants, true, label);
      assert.equal(fullPlan.maxTestShards, 6, label);
    }
  }
});
test("queue scopes variants only on narrow PRs and retains full coverage of CI controls", () => {
  const leaf = ["crates/agent-collaboration-tui/src/lib.rs"];
  assert.equal(plan(leaf).runVariants, true);
  const active = { mergeQueueActive: true };
  const scoped = plan(leaf, active);
  assert.equal(scoped.mode, "scoped");
  assert.equal(scoped.runRust, true);
  assert.equal(scoped.runVariants, false);
  for (const path of [
    "crates/agent-collaboration/src/lib.rs",
    "crates/codex-router-debug-hosts/src/lib.rs",
    "crates/codex-router-cli/src/lib.rs",
    "crates/fleet-store-sqlx/src/lib.rs",
    "crates/codex-router-quota-reset-test-harness/src/lib.rs",
    "verification/tooling/prepare-sqlx.ts",
    "crates/workspace-architecture-check/src/lib.rs",
  ]) {
    const selected = plan([path], active);
    assert.equal(selected.mode, "scoped", path);
    assert.equal(selected.runVariants, true, path);
  }
  for (const path of [
    ".github/CODEOWNERS",
    "scripts/tooling/build-sqlite-scan-shell.sh",
    "verification/tooling/check-sqlx-migration-names.ts",
    "verification/tooling/validate-flake-quarantine.ts",
    "verification/tooling/flake-quarantine.json",
  ]) {
    assert.ok(isGlobalFullPath(path), path);
    const selected = plan([path], active);
    assert.equal(selected.mode, "full", path);
    assert.equal(selected.runVariants, true, path);
  }
});

test("cache warming selects the separate wire writer only for x64 Ubicloud builders", () => {
  const options = { eventName: "push", mergeQueueActive: true };
  const standard = plan([], options);
  for (const [runner, expected] of [
    [undefined, false],
    ["", false],
    ["ubuntu-latest", false],
    ["ubicloud-standard-8-arm", false],
    ["ubicloud-standard-32", false],
    ["unknown", false],
    ["ubicloud-standard-2", true],
    ["ubicloud-standard-4", true],
    ["ubicloud-standard-8", true],
    ["Ubicloud-STANDARD-16", true],
    [" ubicloud-standard-16 ", false],
  ] as const) {
    const testBuilderUsesUbicloud = isUbicloudTestBuilderRunner(runner);
    assert.equal(testBuilderUsesUbicloud, expected, runner ?? "unset");
    assert.deepEqual(plan([], { ...options, testBuilderUsesUbicloud }), {
      ...standard,
      runWireContracts: expected,
    });
  }
});

const inheritingPackageNames = packages
  .filter((pkg) => !explicitVersionPackages.has(pkg.name))
  .map((pkg) => pkg.name);

function completeVersionBump(baseVersion = "0.1.296", headVersion = "0.1.297") {
  return {
    workspaceManifest: { kind: "version_only", baseVersion, headVersion } as const,
    observationSchema: { kind: "version_only", baseVersion, headVersion } as const,
    lockfile: {
      kind: "local_versions_only",
      changedMemberVersions: new Map(inheritingPackageNames.map((name) => [name, headVersion])),
      changedMemberBaseVersions: new Map(inheritingPackageNames.map((name) => [name, baseVersion])),
    } satisfies LockfileChange,
  };
}

test("pure verified 3-file release version bumps select version_only on pull_request and merge_group", (): void => {
  assert.equal(isPureReleaseVersionFileSet(RELEASE_VERSION_FILES), true);
  assert.equal(isPureReleaseVersionFileSet(["Cargo.toml", "Cargo.lock"]), false);
  assert.equal(isPureReleaseVersionFileSet([...RELEASE_VERSION_FILES, "README.md"]), false);
  assert.equal(isGlobalFullPath("verification/tooling/check-release-version-pr.ts"), true);
  assert.equal(isGlobalFullPath("verification/tooling/set-release-version.ts"), true);
  const validBump = completeVersionBump();
  const expected = { ...plan(["README.md"]), mode: "version_only", docsOnly: false };
  for (const eventName of ["pull_request", "merge_group"] as const) {
    for (const mergeQueueActive of [false, true]) {
      assert.deepEqual(
        evaluatePrecheck(eventName, RELEASE_VERSION_FILES, verificationInputs, mergeQueueActive),
        { cacheWarm: false, needsCargo: true, docsOnly: false, tsOnly: false },
      );
      assert.deepEqual(
        plan(RELEASE_VERSION_FILES, { ...validBump, eventName, mergeQueueActive }),
        expected,
      );
    }
  }
});

test("impure, incomplete, non-increasing, or mismatched version bumps never select version_only", (): void => {
  const validBump = completeVersionBump();
  const inheritingSet = new Set(inheritingPackageNames);
  const rejectBump = (paths: readonly string[], overrides: Parameters<typeof plan>[1]): void => {
    assert.notEqual(plan(paths, overrides).mode, "version_only");
    assert.equal(plan(paths, { ...overrides, eventName: "merge_group" }).mode, "full");
  };
  for (const paths of [
    ["Cargo.toml", "Cargo.lock"],
    ["Cargo.toml", PROVIDER_OBSERVATION_SCHEMA_PATH],
    ["Cargo.lock", PROVIDER_OBSERVATION_SCHEMA_PATH],
    [...RELEASE_VERSION_FILES, "README.md"],
    [...RELEASE_VERSION_FILES, "crates/agent-collaboration-tui/src/lib.rs"],
  ]) {
    rejectBump(paths, validBump);
    assert.equal(evaluatePrecheck("merge_group", paths, verificationInputs).needsCargo, false);
  }
  for (const [base, head] of [
    ["0.1.296", "0.1.296"],
    ["0.1.296", "0.1.295"],
    ["0.1.296", "0.1.0297"],
    ["0.1.296", "0.1.297-rc.1"],
  ] as const) {
    const bump = completeVersionBump(base, head);
    assert.equal(
      isVerifiedPureReleaseVersionBump({
        changedPaths: RELEASE_VERSION_FILES,
        ...bump,
        inheritingMemberNames: inheritingSet,
      }),
      false,
    );
    rejectBump(RELEASE_VERSION_FILES, bump);
  }
  const missingOne = new Map(validBump.lockfile.changedMemberVersions);
  missingOne.delete("codex-router-cli");
  const withExplicit = new Map(validBump.lockfile.changedMemberVersions);
  withExplicit.set("sqlx-durable-object-core", "0.1.297");
  for (const lockfile of [
    { kind: "local_versions_only", changedMemberVersions: missingOne },
    { kind: "local_versions_only", changedMemberVersions: withExplicit },
  ] satisfies readonly LockfileChange[]) {
    rejectBump(RELEASE_VERSION_FILES, { ...validBump, lockfile });
  }
  for (const observationSchema of [
    { kind: "version_only", baseVersion: "0.1.296", headVersion: "0.1.298" },
    { kind: "version_only", baseVersion: "0.1.295", headVersion: "0.1.297" },
    { kind: "other" },
    { kind: "unchanged" },
  ] satisfies readonly ObservationSchemaChange[]) {
    rejectBump(RELEASE_VERSION_FILES, { ...validBump, observationSchema });
  }
});
