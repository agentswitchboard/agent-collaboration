import { isQuotaInputPath } from "./select-quota-stage.ts";
import type { VerificationInputIndex } from "./verification-input-index.ts";
import { RELEASE_VERSION_FILES } from "./workspace-version-change.ts";

export interface CiPrecheck {
  readonly cacheWarm: boolean;
  readonly needsCargo: boolean;
  readonly docsOnly: boolean;
  readonly tsOnly: boolean;
}

/** What one changed path obliges CI to run. Obligations combine; none stops another. */
export type ChangedPathObligations =
  | { readonly kind: "documentation" }
  | { readonly kind: "full"; readonly reason: string }
  | { readonly kind: "workspace_manifest" }
  | {
      readonly kind: "obligations";
      /** Paths inside Rust packages whose owning crate must be checked: the path itself, or the Rust-side consumers of a verification file. */
      readonly rustPaths: readonly string[];
      readonly worker: boolean;
      readonly quota: boolean;
      readonly ciGuard: boolean;
    };

const docDirectories = ["docs", ".claude", "tmp"] as const;
const docFiles = new Set(["LICENSE"]);
// SQLx checked query macros read the offline descriptions the quota harness compiles.
const quotaSupportDirectories = ["scripts/verification/tui", ".sqlx"] as const;
/** The skills are compiled into the programs, and these check that their text is true. */
const skillDirectory = "agent-skills";
const skillConsumers = [
  "crates/switchboard-agent-skill/src/skill_texts.rs",
  "crates/fleet-actor-identity/src/session_delegate_depth_test.rs",
] as const;
const tsOnlyDirectories = [
  "docs/agent-guidance",
  ".agents/skills",
  "review",
  "scripts/verification",
  "scripts/tests",
  "verification",
] as const;
const workerToolingDirectories = [".sqlx"] as const;
const workerToolingFiles = new Set([
  "scripts/tooling/central-sql-limit-worker.mjs",
  "scripts/tooling/measure-central-workerd-sql.mjs",
  "scripts/tooling/run-central-workerd.mjs",
]);
const globalFullDirectories = [
  ".github/actions/install-ci-tools",
  ".cargo",
  "providers/claude-sdk",
  "protocol-schemas",
  "architecture",
] as const;
const globalFullFiles = new Set([
  ".github/workflows/ci.yml",
  ".github/CODEOWNERS",
  "verification/tooling/flake-quarantine.json",
  "verification/tooling/validate-flake-quarantine.ts",
  "verification/tooling/check-sqlx-migration-names.ts",
  ".config/nextest.toml",
  "rust-toolchain",
  "rust-toolchain.toml",
  "rustfmt.toml",
  "clippy.toml",
  "deny.toml",
  "verification/package.json",
  "verification/pnpm-lock.yaml",
  "verification/tsconfig.json",
  "scripts/tooling/bootstrap-tools.sh",
  "scripts/tooling/build-sqlite-scan-shell.sh",
  "scripts/tooling/tool-versions.tsv",
  "scripts/tooling/ci-rust-cache-command.sh",
  // The CI planner and its modules select every other job.
  "verification/tooling/check-release-version-pr.ts",
  "verification/tooling/ci-path-obligations.ts",
  "verification/tooling/select-ci-plan.ts",
  "verification/tooling/select-quota-stage.ts",
  "verification/tooling/select-test-shards.ts",
  "verification/tooling/set-release-version.ts",
  "verification/tooling/verification-input-index.ts",
  "verification/tooling/workspace-version-change.ts",
]);
const releaseVersionFileSet: ReadonlySet<string> = new Set(RELEASE_VERSION_FILES);
const verificationFixtureDirectory = "verification/fixtures/";

/** Packages with standalone wire-export checks or doctests in wire-contracts-doctests. */
export const wireContractPackages: ReadonlySet<string> = new Set([
  "approval-request-protocol",
  "central-link-protocol",
  "collaboration-central-core",
  "fleet-actor-identity",
  "fleet-contracts",
  "fleet-engine",
  "fleet-identity-protocol",
  "fleet-mail",
  "fleet-runtime-ports",
  "fleet-signin",
  "workspace-model",
]);

function underAnyDirectory(path: string, directories: readonly string[]): boolean {
  return directories.some((directory) => path === directory || path.startsWith(`${directory}/`));
}

export function isPureDocPath(path: string): boolean {
  return (
    !underAnyDirectory(path, ["docs/agent-guidance"]) &&
    (docFiles.has(path) || underAnyDirectory(path, docDirectories) || /^[^/]+\.md$/i.test(path))
  );
}

export function isWorkerToolingPath(path: string): boolean {
  return (
    workerToolingFiles.has(path) ||
    underAnyDirectory(path, workerToolingDirectories) ||
    /^verification\/tooling\/.*central.*\.(?:ts|mts|mjs|json)$/.test(path) ||
    /^verification\/tooling\/.*workerd.*\.(?:ts|mts|mjs|json)$/.test(path)
  );
}

export function isQuotaSupportPath(path: string): boolean {
  return isQuotaInputPath(path, { directories: quotaSupportDirectories, files: [] });
}

export function isGlobalFullPath(path: string): boolean {
  return globalFullFiles.has(path) || underAnyDirectory(path, globalFullDirectories);
}

/**
 * Returns true iff `changedPaths` contains all three and only the three exact
 * release-version files (`Cargo.toml`, `Cargo.lock`, and `provider_observation.schema.json`).
 */
export function isPureReleaseVersionFileSet(changedPaths: readonly string[]): boolean {
  const unique = new Set(changedPaths);
  return (
    unique.size === releaseVersionFileSet.size &&
    [...unique].every((path) => releaseVersionFileSet.has(path))
  );
}

export function classifyChangedPath(
  path: string,
  index: VerificationInputIndex,
): ChangedPathObligations {
  if (isPureDocPath(path)) return { kind: "documentation" };
  if (isGlobalFullPath(path)) return { kind: "full", reason: `global input ${path}` };
  if (path === "Cargo.toml" || path === "Cargo.lock") return { kind: "workspace_manifest" };

  let worker =
    isWorkerToolingPath(path) || index.isWorkerTargetInput(path) || index.isWorkerGuardInput(path);
  let quota = isQuotaSupportPath(path);
  const ciGuard = index.isCiGuardInput(path);
  const rustPaths: string[] = [];

  if (underAnyDirectory(path, [skillDirectory])) {
    rustPaths.push(...skillConsumers);
  } else if (path.startsWith("verification/")) {
    for (const consumer of index.consumersOf(path)) {
      if (index.owningPackageDirectory(consumer) !== undefined) rustPaths.push(consumer);
      if (isQuotaSupportPath(consumer)) quota = true;
      if (isWorkerToolingPath(consumer)) worker = true;
    }
    const launchableFixture =
      path.startsWith(verificationFixtureDirectory) && !path.endsWith(".test.ts");
    if (launchableFixture && rustPaths.length === 0 && !quota && !worker) {
      return { kind: "full", reason: `fixture ${path} has no attributable Rust consumer` };
    }
  } else if (index.owningPackageDirectory(path) !== undefined) {
    rustPaths.push(path);
  }

  const hasObligation = rustPaths.length > 0 || worker || quota || ciGuard;
  if (!hasObligation && !underAnyDirectory(path, tsOnlyDirectories)) {
    return { kind: "full", reason: `unmapped path ${path}` };
  }
  return { kind: "obligations", rustPaths: rustPaths.sort(), worker, quota, ciGuard };
}

function isTsOnlyObligation(obligations: ChangedPathObligations): boolean {
  return (
    obligations.kind === "obligations" &&
    obligations.rustPaths.length === 0 &&
    !obligations.worker &&
    !obligations.quota &&
    !obligations.ciGuard
  );
}

export function evaluatePrecheck(
  eventName: string,
  changedPaths: readonly string[],
  index: VerificationInputIndex,
  mergeQueueActive = false,
): CiPrecheck {
  if (eventName === "push" && mergeQueueActive)
    return { cacheWarm: true, needsCargo: false, docsOnly: false, tsOnly: false };
  if ((eventName !== "pull_request" && eventName !== "merge_group") || changedPaths.length === 0) {
    return {
      cacheWarm: false,
      needsCargo: eventName !== "merge_group",
      docsOnly: false,
      tsOnly: false,
    };
  }
  if (eventName === "merge_group" && isPureReleaseVersionFileSet(changedPaths)) {
    return { cacheWarm: false, needsCargo: true, docsOnly: false, tsOnly: false };
  }
  const classified = changedPaths.map((path) => classifyChangedPath(path, index));
  if (classified.every((entry) => entry.kind === "documentation")) {
    return { cacheWarm: false, needsCargo: false, docsOnly: true, tsOnly: false };
  }
  const tsOnly = classified.every(
    (entry) => entry.kind === "documentation" || isTsOnlyObligation(entry),
  );
  return {
    cacheWarm: false,
    needsCargo: !tsOnly && eventName === "pull_request",
    docsOnly: false,
    tsOnly,
  };
}
