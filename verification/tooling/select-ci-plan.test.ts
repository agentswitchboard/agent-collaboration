import assert from "node:assert/strict";
import { test } from "node:test";
import {
  deriveCiPlanFromInputs,
  evaluatePrecheck,
  isPureDocPath,
  isTsToolingOnlyPath,
  isWorkspaceVersionOnlyCargoLockBump,
  isWorkspaceVersionOnlyCargoTomlBump,
  type WorkspaceMetadata,
} from "./select-ci-plan.ts";

const repositoryRoot = "/workspace";

const metadata: WorkspaceMetadata = {
  workspace_members: [
    "core-id",
    "worker-id",
    "cli-id",
    "session-id",
    "quota-harness-id",
    "tui-id",
    "external-dep-test-id",
  ],
  packages: [
    {
      id: "core-id",
      name: "collaboration-central-core",
      manifest_path: "/workspace/crates/collaboration-central-core/Cargo.toml",
      dependencies: [],
    },
    {
      id: "worker-id",
      name: "collaboration-central-cloudflare",
      manifest_path: "/workspace/crates/collaboration-central-cloudflare/Cargo.toml",
      dependencies: [{ name: "collaboration-central-core" }],
    },
    {
      id: "cli-id",
      name: "codex-router-cli",
      manifest_path: "/workspace/crates/codex-router-cli/Cargo.toml",
      dependencies: [{ name: "agent-session-inventory" }],
    },
    {
      id: "session-id",
      name: "agent-session-inventory",
      manifest_path: "/workspace/crates/agent-session-inventory/Cargo.toml",
      dependencies: [],
    },
    {
      id: "quota-harness-id",
      name: "codex-router-quota-reset-test-harness",
      manifest_path: "/workspace/crates/codex-router-quota-reset-test-harness/Cargo.toml",
      dependencies: [{ name: "codex-router-cli" }],
    },
    {
      id: "tui-id",
      name: "agent-collaboration-tui",
      manifest_path: "/workspace/crates/agent-collaboration-tui/Cargo.toml",
      dependencies: [],
    },
    {
      id: "external-dep-test-id",
      name: "agent-collaboration",
      manifest_path: "/workspace/crates/agent-collaboration/Cargo.toml",
      dependencies: [{ name: "agent-session-inventory" }],
    },
    {
      id: "serde-ext",
      name: "serde",
      manifest_path: "/registry/serde/Cargo.toml",
      dependencies: [],
    },
  ],
};

test("precheck identifies pure documentation and skill changes without needing Cargo", (): void => {
  assert.equal(isPureDocPath("docs/specs/foo.md"), true);
  assert.equal(isPureDocPath("agent-skills/agent-collaboration/SKILL.md"), true);
  assert.equal(isPureDocPath("README.md"), true);
  assert.equal(isPureDocPath("verification/tooling/check.ts"), false);

  assert.deepEqual(
    evaluatePrecheck("pull_request", [
      "docs/specs/foo.md",
      "agent-skills/agent-collaboration/SKILL.md",
    ]),
    { needsCargo: false, docsOnly: true, tsOnly: false, workerToolingTouched: false },
  );
});

test("non-Rust TypeScript tooling edits are not misclassified as docs-only", (): void => {
  assert.equal(isTsToolingOnlyPath("verification/tooling/select-ci-plan.test.ts"), true);
  assert.equal(isTsToolingOnlyPath("review/src/main.ts"), true);
  assert.equal(isTsToolingOnlyPath("providers/claude-acp/package.json"), false);
  assert.equal(isTsToolingOnlyPath("verification/targets/worker.test.ts"), false);

  assert.deepEqual(
    evaluatePrecheck("pull_request", ["review/src/index.ts", "verification/tooling/proof.test.ts"]),
    { needsCargo: false, docsOnly: false, tsOnly: true, workerToolingTouched: false },
  );
});

test("scoped leaf Mac crate edits skip Worker, Quota, and unrelated crates safely", (): void => {
  const plan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["crates/agent-collaboration-tui/src/lib.rs"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });

  assert.equal(plan.mode, "scoped");
  assert.equal(plan.runRust, true);
  assert.equal(plan.runWorker, false);
  assert.equal(plan.runQuota, false);
  assert.equal(plan.runE2e, false);
  assert.equal(plan.needsKeychainFeature, false);
  assert.deepEqual(plan.cyclePackages, ["agent-collaboration-tui"]);
  assert.deepEqual(plan.testPackages, ["agent-collaboration-tui"]);
  assert.deepEqual(plan.testShards, [1, 2]);
});

test("shared crate edits propagate to transitive reverse dependents without touching Worker", (): void => {
  const plan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["crates/agent-session-inventory/src/lib.rs"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });

  assert.equal(plan.mode, "scoped");
  assert.equal(plan.runWorker, false);
  assert.equal(plan.runQuota, true);
  assert.equal(plan.runE2e, true);
  assert.equal(plan.needsKeychainFeature, true);
  assert.deepEqual(plan.cyclePackages, ["agent-session-inventory"]);
  assert.deepEqual(plan.testPackages, [
    "agent-collaboration",
    "agent-session-inventory",
    "codex-router-cli",
  ]);
});

test("Central Worker dependency closure triggers Worker conformance while main always runs full", (): void => {
  const workerPr = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["crates/collaboration-central-core/src/lib.rs"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });
  assert.equal(workerPr.runWorker, true);
  assert.deepEqual(workerPr.cyclePackages, ["collaboration-central-core"]);
  assert.deepEqual(workerPr.testPackages, [
    "collaboration-central-cloudflare",
    "collaboration-central-core",
  ]);

  const mainPush = deriveCiPlanFromInputs({
    eventName: "push",
    changedPaths: ["docs/readme.md"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });
  assert.equal(mainPush.mode, "full");
  assert.equal(mainPush.runWorker, true);
  assert.deepEqual(mainPush.testShards, [1, 2]);
});

test("workspace package version-only bump in Cargo.toml and Cargo.lock avoids global Worker fan-out", (): void => {
  const baseToml = `[workspace.package]\nversion = "0.1.180"\n[workspace.dependencies]\nserde = "1.0"\n`;
  const headVersionOnly = `[workspace.package]\nversion = "0.1.181"\n[workspace.dependencies]\nserde = "1.0"\n`;
  const headDepBump = `[workspace.package]\nversion = "0.1.181"\n[workspace.dependencies]\nserde = "1.0.1"\n`;

  assert.equal(isWorkspaceVersionOnlyCargoTomlBump(baseToml, headVersionOnly), true);
  assert.equal(isWorkspaceVersionOnlyCargoTomlBump(baseToml, headDepBump), false);

  const members = new Set(["codex-router-cli"]);
  const baseLock = `[[package]]\nname = "codex-router-cli"\nversion = "0.1.180"\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`;
  const headLockVersion = `[[package]]\nname = "codex-router-cli"\nversion = "0.1.181"\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`;
  const headLockExternal = `[[package]]\nname = "codex-router-cli"\nversion = "0.1.181"\n[[package]]\nname = "serde"\nversion = "1.0.1"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`;

  assert.equal(isWorkspaceVersionOnlyCargoLockBump(baseLock, headLockVersion, members), true);
  assert.equal(isWorkspaceVersionOnlyCargoLockBump(baseLock, headLockExternal, members), false);

  const versionBumpPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["Cargo.toml", "Cargo.lock"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: true,
    cargoLockVersionOnlyBump: true,
  });
  assert.equal(versionBumpPlan.mode, "scoped");
  assert.equal(versionBumpPlan.runWorker, false);
  assert.equal(versionBumpPlan.runE2e, true);
  assert.equal(versionBumpPlan.needsKeychainFeature, true);
});

test("unknown unmapped Rust paths fail closed to full validation", (): void => {
  const unmapped = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["crates/deleted-legacy-crate/src/lib.rs"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });
  assert.equal(unmapped.mode, "full");
  assert.equal(unmapped.runWorker, true);
});

test("quota TUI support and worker tooling changes trigger their matching stages without unmapped full fallback", (): void => {
  const tuiSupportPrecheck = evaluatePrecheck("pull_request", [
    "scripts/verification/tui/src/app.ts",
  ]);
  assert.equal(tuiSupportPrecheck.needsCargo, true);
  assert.equal(tuiSupportPrecheck.tsOnly, false);

  const tuiSupportPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["scripts/verification/tui/src/app.ts"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });
  assert.equal(tuiSupportPlan.mode, "scoped");
  assert.equal(tuiSupportPlan.runRust, true);
  assert.equal(tuiSupportPlan.runQuota, true);
  assert.equal(tuiSupportPlan.runWorker, false);
  assert.equal(tuiSupportPlan.runTests, false);

  const workerScriptPlan = deriveCiPlanFromInputs({
    eventName: "pull_request",
    changedPaths: ["scripts/tooling/central-sql-limit-worker.mjs"],
    metadata,
    repositoryRoot,
    cargoTomlVersionOnlyBump: false,
    cargoLockVersionOnlyBump: false,
  });
  assert.equal(workerScriptPlan.mode, "scoped");
  assert.equal(workerScriptPlan.runRust, true);
  assert.equal(workerScriptPlan.runWorker, true);
  assert.equal(workerScriptPlan.runQuota, false);
  assert.equal(workerScriptPlan.runTests, false);
});
