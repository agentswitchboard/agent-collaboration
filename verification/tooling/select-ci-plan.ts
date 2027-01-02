import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, relative, sep } from "node:path";
import {
  buildNextestExcludeFilter,
  buildNextestIncludeFilter,
  loadAndValidateFlakeQuarantine,
} from "./validate-flake-quarantine.ts";
import { z } from "zod";
import {
  type ChangedPathObligations,
  type CiPrecheck,
  classifyChangedPath,
  evaluatePrecheck,
  isGlobalFullPath,
  isPureDocPath,
  isPureReleaseVersionFileSet,
  isQuotaSupportPath,
  isWorkerToolingPath,
  wireContractPackages,
} from "./ci-path-obligations.ts";
import { compareSemver, parseStrictSemver } from "./validate-release-ref.ts";
import {
  buildVerificationInputIndex,
  loadRepositorySnapshot,
  type VerificationInputIndex,
} from "./verification-input-index.ts";
import {
  classifyLockfileChange,
  classifyObservationSchemaChange,
  classifyWorkspaceManifestChange,
  type LockfileChange,
  type ObservationSchemaChange,
  PROVIDER_OBSERVATION_SCHEMA_PATH,
  resolvePullRequestDiffBase,
  type WorkspaceManifestChange,
} from "./workspace-version-change.ts";

const quotaHarnessPackage = "codex-router-quota-reset-test-harness";
const cliPackage = "codex-router-cli";
const releaseTargetPackages = [cliPackage, "agent-collaboration"] as const;
const e2ePackages = new Set(["agent-collaboration", "codex-router-debug-hosts"]);
// Packages compiled into the production Worker bundles.
const workerBundleRootPackages = [
  "collaboration-central-cloudflare",
  "collaboration-central-core",
  "collaboration-central-conformance",
];
// The native Central host. Its behavior must match the Worker's, so its
// production inputs run both hosts' proofs even when no Worker bundle
// compiles them (REVIEW.md, storage and Central parity).
const nativeCentralHostPackage = "collaboration-central-tokio";

const metadataPackageSchema = z.object({
  id: z.string().min(1),
  name: z.string().min(1),
  manifest_path: z.string().refine(isAbsolute, "Cargo manifest paths must be absolute"),
  dependencies: z.array(
    z.object({
      name: z.string().min(1),
      kind: z.enum(["dev", "build"]).nullable().optional(),
    }),
  ),
});

const workspaceMetadataSchema = z.object({
  packages: z.array(metadataPackageSchema),
  workspace_members: z.array(z.string().min(1)),
});

export type WorkspaceMetadata = z.infer<typeof workspaceMetadataSchema>;

export {
  type ChangedPathObligations,
  type CiPrecheck,
  classifyChangedPath,
  evaluatePrecheck,
  isGlobalFullPath,
  isPureDocPath,
  isPureReleaseVersionFileSet,
  isQuotaSupportPath,
  isWorkerToolingPath,
};

/** Why the Worker jobs run; a full run selects them unconditionally. */
export type WorkerTrigger =
  | "full_run"
  | "worker_tooling"
  | "worker_bundle_dependency"
  | "native_central_host_parity";

export interface CiPlan {
  readonly mode: "docs" | "ts_only" | "version_only" | "scoped" | "cache_warm" | "full";
  readonly docsOnly: boolean;
  readonly runTs: boolean;
  readonly runVariants: boolean;
  readonly runRust: boolean;
  readonly runWorker: boolean;
  readonly workerTriggers: readonly WorkerTrigger[];
  readonly runQuota: boolean;
  readonly runE2e: boolean;
  readonly runTests: boolean;
  readonly runWireContracts: boolean;
  readonly needsKeychainFeature: boolean;
  readonly cyclePackages: readonly string[];
  readonly testPackages: readonly string[];
  /** Upper bound for Rust test shards; the test builder narrows it to non-empty shards. */
  readonly maxTestShards: number;
}

export function isUbicloudTestBuilderRunner(runner: string | undefined): boolean {
  return [
    "ubicloud-standard-2",
    "ubicloud-standard-4",
    "ubicloud-standard-8",
    "ubicloud-standard-16",
  ].includes((runner ?? "").toLowerCase());
}

// Reverse dependency graph and plan assembly start here.

function buildStaticPlan(
  mode: "docs" | "ts_only" | "version_only" | "cache_warm" | "full",
  testBuilderUsesUbicloud = false,
): CiPlan {
  if (mode === "full" || mode === "cache_warm") {
    const full = mode === "full";
    return {
      mode,
      runVariants: full,
      docsOnly: false,
      runTs: true,
      runRust: true,
      runWorker: true,
      workerTriggers: ["full_run"],
      runQuota: full,
      runE2e: full,
      runTests: true,
      runWireContracts: full || testBuilderUsesUbicloud,
      needsKeychainFeature: true,
      cyclePackages: [],
      testPackages: [],
      maxTestShards: full ? 6 : 1,
    };
  }
  return {
    mode,
    docsOnly: mode === "docs",
    runTs: mode === "ts_only",
    runRust: false,
    runVariants: false,
    runWorker: false,
    workerTriggers: [],
    runQuota: false,
    runE2e: false,
    runTests: false,
    runWireContracts: false,
    needsKeychainFeature: false,
    cyclePackages: [],
    testPackages: [],
    maxTestShards: 1,
  };
}

function repoRelativeDir(repositoryRoot: string, manifestPath: string): string {
  const dir = relative(repositoryRoot, dirname(manifestPath));
  if (dir === ".." || dir.startsWith(`..${sep}`) || isAbsolute(dir)) {
    throw new Error(`Workspace manifest outside repository: ${manifestPath}`);
  }
  return dir.split(sep).join("/");
}

type WorkspaceMemberPackage = WorkspaceMetadata["packages"][number];

interface MemberDir {
  readonly name: string;
  readonly dir: string;
}

interface WorkspaceGraph {
  readonly memberByName: ReadonlyMap<string, WorkspaceMemberPackage>;
  /** Innermost member directory first. */
  readonly memberDirs: readonly MemberDir[];
}

function buildWorkspaceGraph(metadata: WorkspaceMetadata, repositoryRoot: string): WorkspaceGraph {
  const memberIds = new Set(metadata.workspace_members);
  const memberPackages = metadata.packages.filter((pkg) => memberIds.has(pkg.id));
  return {
    memberByName: new Map(memberPackages.map((pkg) => [pkg.name, pkg])),
    memberDirs: memberPackages
      .map((pkg) => ({ name: pkg.name, dir: repoRelativeDir(repositoryRoot, pkg.manifest_path) }))
      .sort((a, b) => b.dir.length - a.dir.length),
  };
}

function owningMember(path: string, graph: WorkspaceGraph): MemberDir | undefined {
  return graph.memberDirs.find((entry) => path.startsWith(`${entry.dir}/`));
}

interface ClassifiedChanges {
  readonly editedPackages: Set<string>;
  readonly workerToolingTouched: boolean;
  readonly nativeCentralHostTouched: boolean;
  readonly quotaSupportTouched: boolean;
  readonly ciGuardTouched: boolean;
}

/**
 * Cargo.lock may change only in local member versions, each explained either
 * by the verified workspace version bump or by an edit to that member's own
 * manifest. Returns whether the workspace release targets must be checked, or
 * a reason to run in full.
 */
function explainManifestChanges(
  changedPaths: readonly string[],
  graph: WorkspaceGraph,
  workspaceManifest: WorkspaceManifestChange,
  lockfile: LockfileChange,
  index: VerificationInputIndex,
): { readonly releaseTargets: boolean } | { readonly fullReason: string } {
  let releaseTargets = false;
  if (changedPaths.includes("Cargo.toml")) {
    if (workspaceManifest.kind === "other") return { fullReason: "root Cargo.toml changed" };
    if (workspaceManifest.kind === "version_only") releaseTargets = true;
  }
  if (changedPaths.includes("Cargo.lock")) {
    if (lockfile.kind === "other") return { fullReason: "Cargo.lock changed beyond versions" };
    if (lockfile.kind === "local_versions_only") {
      for (const [name, headVersion] of lockfile.changedMemberVersions) {
        const member = graph.memberDirs.find((entry) => entry.name === name);
        const lockBaseVersion = lockfile.changedMemberBaseVersions?.get(name);
        const bumpedWithWorkspace =
          workspaceManifest.kind === "version_only" &&
          headVersion === workspaceManifest.headVersion &&
          (lockBaseVersion === undefined || lockBaseVersion === workspaceManifest.baseVersion) &&
          member !== undefined &&
          index.inheritsWorkspaceVersion(member.dir);
        const ownManifestEdited =
          member !== undefined && changedPaths.includes(`${member.dir}/Cargo.toml`);
        if (!bumpedWithWorkspace && !ownManifestEdited) {
          return { fullReason: `Cargo.lock version of ${name} has no matching manifest change` };
        }
        if (bumpedWithWorkspace) releaseTargets = true;
      }
    }
  }
  return { releaseTargets };
}

function classifyPullRequestChanges(
  changedPaths: readonly string[],
  graph: WorkspaceGraph,
  index: VerificationInputIndex,
  nativeCentralHostClosure: ReadonlySet<string>,
): ClassifiedChanges | { readonly fullReason: string } {
  const editedPackages = new Set<string>();
  let workerToolingTouched = false;
  let nativeCentralHostTouched = false;
  let quotaSupportTouched = false;
  let ciGuardTouched = false;

  for (const path of changedPaths) {
    const obligations = classifyChangedPath(path, index);
    if (obligations.kind === "full") return { fullReason: obligations.reason };
    if (obligations.kind !== "obligations") continue;
    workerToolingTouched ||= obligations.worker;
    quotaSupportTouched ||= obligations.quota;
    ciGuardTouched ||= obligations.ciGuard;
    for (const rustPath of obligations.rustPaths) {
      const member = owningMember(rustPath, graph);
      if (member === undefined) {
        return { fullReason: `${rustPath} is in a Rust package outside the workspace` };
      }
      editedPackages.add(member.name);
      const testOnly = rustPath.startsWith(`${member.dir}/tests/`);
      if (nativeCentralHostClosure.has(member.name) && !testOnly) nativeCentralHostTouched = true;
    }
  }
  return {
    editedPackages,
    workerToolingTouched,
    nativeCentralHostTouched,
    quotaSupportTouched,
    ciGuardTouched,
  };
}

function buildReverseDependencyMap(graph: WorkspaceGraph): Map<string, Set<string>> {
  const reverseDeps = new Map<string, Set<string>>();
  for (const pkg of graph.memberByName.values()) {
    for (const dep of pkg.dependencies) {
      if (!graph.memberByName.has(dep.name)) continue;
      const set = reverseDeps.get(dep.name) ?? new Set<string>();
      set.add(pkg.name);
      reverseDeps.set(dep.name, set);
    }
  }
  return reverseDeps;
}

function collectReverseClosure(
  seeds: ReadonlySet<string>,
  reverseDeps: ReadonlyMap<string, ReadonlySet<string>>,
): Set<string> {
  const affected = new Set<string>(seeds);
  const queue = [...seeds];
  while (queue.length > 0) {
    const current = queue.pop();
    if (current === undefined) continue;
    for (const dependent of reverseDeps.get(current) ?? []) {
      if (!affected.has(dependent)) {
        affected.add(dependent);
        queue.push(dependent);
      }
    }
  }
  return affected;
}

function collectForwardClosure(
  roots: readonly string[],
  graph: WorkspaceGraph,
  includesEdge: (kind: "dev" | "build" | null | undefined, parent: string) => boolean,
): Set<string> {
  const closure = new Set<string>();
  const queue = [...roots];
  while (queue.length > 0) {
    const current = queue.pop();
    if (current === undefined || closure.has(current)) continue;
    const pkg = graph.memberByName.get(current);
    if (pkg === undefined) continue;
    closure.add(current);
    for (const dep of pkg.dependencies) {
      if (
        includesEdge(dep.kind, current) &&
        graph.memberByName.has(dep.name) &&
        !closure.has(dep.name)
      ) {
        queue.push(dep.name);
      }
    }
  }
  return closure;
}

export interface PureReleaseVersionBumpInput {
  readonly changedPaths: readonly string[];
  readonly workspaceManifest: WorkspaceManifestChange;
  readonly lockfile: LockfileChange;
  readonly observationSchema: ObservationSchemaChange;
  readonly inheritingMemberNames: ReadonlySet<string>;
}

/**
 * Fail-closed predicate verifying that a diff is a pure, strictly increasing
 * three-file release-version bump across `Cargo.toml`, `Cargo.lock` (every
 * inheriting workspace member and no others), and `provider_observation.schema.json`.
 */
export function isVerifiedPureReleaseVersionBump(input: PureReleaseVersionBumpInput): boolean {
  if (!isPureReleaseVersionFileSet(input.changedPaths)) return false;
  if (input.workspaceManifest.kind !== "version_only") return false;
  const { baseVersion, headVersion } = input.workspaceManifest;
  let baseSemver: readonly [number, number, number];
  let headSemver: readonly [number, number, number];
  try {
    baseSemver = parseStrictSemver(baseVersion);
    headSemver = parseStrictSemver(headVersion);
  } catch {
    return false;
  }
  if (compareSemver(headSemver, baseSemver) <= 0) return false;
  if (
    input.observationSchema.kind !== "version_only" ||
    input.observationSchema.baseVersion !== baseVersion ||
    input.observationSchema.headVersion !== headVersion
  ) {
    return false;
  }
  if (input.lockfile.kind !== "local_versions_only") return false;
  if (input.inheritingMemberNames.size === 0) return false;
  if (input.lockfile.changedMemberVersions.size !== input.inheritingMemberNames.size) {
    return false;
  }
  for (const [name, memberHeadVersion] of input.lockfile.changedMemberVersions) {
    if (!input.inheritingMemberNames.has(name)) return false;
    if (memberHeadVersion !== headVersion) return false;
    const memberBaseVersion = input.lockfile.changedMemberBaseVersions?.get(name);
    if (memberBaseVersion !== undefined && memberBaseVersion !== baseVersion) return false;
  }
  return true;
}

export interface DeriveCiPlanInput {
  readonly eventName: string;
  readonly mergeQueueActive?: boolean;
  readonly testBuilderUsesUbicloud?: boolean;
  readonly changedPaths: readonly string[];
  readonly metadata: WorkspaceMetadata;
  readonly repositoryRoot: string;
  readonly workspaceManifest: WorkspaceManifestChange;
  readonly lockfile: LockfileChange;
  readonly observationSchema?: ObservationSchemaChange;
  readonly verificationInputs: VerificationInputIndex;
}

function isVersionOnlyPlanInput(input: DeriveCiPlanInput): boolean {
  if (
    (input.eventName !== "pull_request" && input.eventName !== "merge_group") ||
    input.changedPaths.length === 0 ||
    !isPureReleaseVersionFileSet(input.changedPaths)
  ) {
    return false;
  }
  const graph = buildWorkspaceGraph(input.metadata, input.repositoryRoot);
  const inheritingMemberNames = new Set(
    graph.memberDirs
      .filter((member) => input.verificationInputs.inheritsWorkspaceVersion(member.dir))
      .map((member) => member.name),
  );
  return isVerifiedPureReleaseVersionBump({
    changedPaths: input.changedPaths,
    workspaceManifest: input.workspaceManifest,
    lockfile: input.lockfile,
    observationSchema: input.observationSchema ?? { kind: "unchanged" },
    inheritingMemberNames,
  });
}

export function deriveCiPlanFromInputs(input: DeriveCiPlanInput): CiPlan {
  const precheck = evaluatePrecheck(
    input.eventName,
    input.changedPaths,
    input.verificationInputs,
    input.mergeQueueActive,
  );
  if (precheck.cacheWarm) return buildStaticPlan("cache_warm", input.testBuilderUsesUbicloud);
  if (precheck.docsOnly) return buildStaticPlan("docs");
  if (precheck.tsOnly) return buildStaticPlan("ts_only");
  if (isVersionOnlyPlanInput(input)) return buildStaticPlan("version_only");
  if (input.eventName !== "pull_request" || input.changedPaths.length === 0) {
    return buildStaticPlan("full");
  }

  const graph = buildWorkspaceGraph(input.metadata, input.repositoryRoot);
  const manifests = explainManifestChanges(
    input.changedPaths,
    graph,
    input.workspaceManifest,
    input.lockfile,
    input.verificationInputs,
  );
  if ("fullReason" in manifests) return buildStaticPlan("full");
  const productionEdge = (kind: "dev" | "build" | null | undefined): boolean => kind !== "dev";
  const nativeCentralHostClosure = collectForwardClosure(
    [nativeCentralHostPackage],
    graph,
    productionEdge,
  );
  const classified = classifyPullRequestChanges(
    input.changedPaths,
    graph,
    input.verificationInputs,
    nativeCentralHostClosure,
  );
  if ("fullReason" in classified) return buildStaticPlan("full");

  const editedPackages = new Set(classified.editedPackages);
  if (manifests.releaseTargets) {
    for (const name of releaseTargetPackages) editedPackages.add(name);
  }

  const affected = collectReverseClosure(editedPackages, buildReverseDependencyMap(graph));
  // Only the roots run their own tests. Their test helpers still need normal and build inputs.
  const workerBundleClosure = collectForwardClosure(
    workerBundleRootPackages,
    graph,
    (kind, parent) => productionEdge(kind) || workerBundleRootPackages.includes(parent),
  );
  const workerTriggers: WorkerTrigger[] = [];
  if (classified.workerToolingTouched) workerTriggers.push("worker_tooling");
  if ([...editedPackages].some((name) => workerBundleClosure.has(name))) {
    workerTriggers.push("worker_bundle_dependency");
  }
  if (classified.nativeCentralHostTouched) workerTriggers.push("native_central_host_parity");
  const runWorker = workerTriggers.length > 0;

  const runQuota =
    affected.has(quotaHarnessPackage) || classified.quotaSupportTouched || manifests.releaseTargets;
  const testPackages = [...affected].filter((name) => name !== quotaHarnessPackage).sort();
  const runTests = testPackages.length > 0;
  const runRust =
    editedPackages.size > 0 ||
    runWorker ||
    classified.quotaSupportTouched ||
    classified.ciGuardTouched;
  return {
    mode: "scoped",
    docsOnly: false,
    runTs: true,
    runRust,
    runVariants:
      runRust &&
      (!input.mergeQueueActive ||
        runQuota ||
        affected.has(cliPackage) ||
        affected.has("agent-collaboration") ||
        affected.has("codex-router-debug-hosts") ||
        classified.nativeCentralHostTouched ||
        classified.ciGuardTouched ||
        manifests.releaseTargets ||
        editedPackages.has("workspace-architecture-check")),
    runWorker,
    workerTriggers,
    runQuota,
    runE2e: testPackages.some((name) => e2ePackages.has(name)),
    runTests,
    runWireContracts: testPackages.some((name) => wireContractPackages.has(name)),
    needsKeychainFeature: testPackages.includes(cliPackage),
    cyclePackages: [...editedPackages].sort(),
    testPackages,
    maxTestShards: runTests ? (runWorker || testPackages.length > 20 ? 4 : 2) : 1,
  };
}

function runTool(executable: string, arguments_: readonly string[], directory: string): string {
  const result = spawnSync(executable, arguments_, {
    cwd: directory,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error !== undefined) throw result.error;
  if (result.status !== 0) {
    throw new Error(`${executable} ${arguments_[0] ?? ""} failed: ${result.stderr.trim()}`);
  }
  return result.stdout;
}

function readGitBlobIfPresent(
  directory: string,
  revision: string,
  filePath: string,
): string | undefined {
  const result = spawnSync("git", ["show", `${revision}:${filePath}`], {
    cwd: directory,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  return result.status === 0 ? result.stdout : undefined;
}

function writePrecheckOutputs(outputPath: string, precheck: CiPrecheck): void {
  const lines = [
    `needs_cargo=${precheck.needsCargo}`,
    `docs_only=${precheck.docsOnly}`,
    `ts_only=${precheck.tsOnly}`,
  ];
  appendFileSync(outputPath, `${lines.join("\n")}\n`);
}

function writePlanOutputs(outputPath: string, plan: CiPlan, nowMs: number): void {
  const entries =
    plan.mode === "docs" || plan.mode === "version_only"
      ? []
      : loadAndValidateFlakeQuarantine(nowMs);
  const testPackagesArgs =
    plan.mode === "full" || plan.mode === "cache_warm"
      ? `--workspace --exclude ${quotaHarnessPackage}`
      : plan.testPackages.map((name) => `-p ${name}`).join(" ");
  const lines = [
    `mode=${plan.mode}`,
    `docs_only=${plan.docsOnly}`,
    `run_ts=${plan.runTs}`,
    `run_rust=${plan.runRust}`,
    `run_variants=${plan.runVariants}`,
    `quarantine_exclude_filter=${buildNextestExcludeFilter(entries)}`,
    `quarantine_include_filter=${buildNextestIncludeFilter(entries)}`,
    `run_worker=${plan.runWorker}`,
    `run_quota=${plan.runQuota}`,
    `run_e2e=${plan.runE2e}`,
    `run_tests=${plan.runTests}`,
    `run_wire_contracts=${plan.runWireContracts}`,
    `needs_keychain_feature=${plan.needsKeychainFeature}`,
    `cycle_packages=${plan.cyclePackages.join(",")}`,
    `test_packages_args=${testPackagesArgs}`,
    `max_test_shards=${plan.maxTestShards}`,
  ];
  appendFileSync(outputPath, `${lines.join("\n")}\n`);
}

function collectManifestChanges(input: {
  readonly base: string | undefined;
  readonly head: string | undefined;
  readonly repositoryRoot: string;
  readonly changedPaths: readonly string[];
  readonly memberNames: ReadonlySet<string>;
}): {
  readonly workspaceManifest: WorkspaceManifestChange;
  readonly lockfile: LockfileChange;
  readonly observationSchema: ObservationSchemaChange;
} {
  const base = z.string().min(1).parse(input.base);
  const head = z.string().min(1).parse(input.head);
  const readPair = (filePath: string): [string, string] | undefined => {
    const baseText = readGitBlobIfPresent(input.repositoryRoot, base, filePath);
    const headText = readGitBlobIfPresent(input.repositoryRoot, head, filePath);
    return baseText === undefined || headText === undefined ? undefined : [baseText, headText];
  };
  let workspaceManifest: WorkspaceManifestChange = { kind: "unchanged" };
  if (input.changedPaths.includes("Cargo.toml")) {
    const pair = readPair("Cargo.toml");
    workspaceManifest =
      pair === undefined ? { kind: "other" } : classifyWorkspaceManifestChange(...pair);
  }
  let lockfile: LockfileChange = { kind: "unchanged" };
  if (input.changedPaths.includes("Cargo.lock")) {
    const pair = readPair("Cargo.lock");
    lockfile =
      pair === undefined ? { kind: "other" } : classifyLockfileChange(...pair, input.memberNames);
  }
  let observationSchema: ObservationSchemaChange = { kind: "unchanged" };
  if (input.changedPaths.includes(PROVIDER_OBSERVATION_SCHEMA_PATH)) {
    const pair = readPair(PROVIDER_OBSERVATION_SCHEMA_PATH);
    observationSchema =
      pair === undefined ? { kind: "other" } : classifyObservationSchemaChange(...pair);
  }
  return { workspaceManifest, lockfile, observationSchema };
}

function runPlanSubcommand(input: {
  readonly nowMs: number;
  readonly eventName: string;
  readonly mergeQueueActive?: boolean;
  readonly testBuilderUsesUbicloud?: boolean;
  readonly base: string | undefined;
  readonly head: string | undefined;
  readonly outputPath: string;
  readonly repositoryRoot: string;
  readonly changedPaths: readonly string[];
  readonly verificationInputs: VerificationInputIndex;
}): void {
  const precheck = evaluatePrecheck(
    input.eventName,
    input.changedPaths,
    input.verificationInputs,
    input.mergeQueueActive,
  );
  const isPureMergeGroupVersionCut =
    input.eventName === "merge_group" &&
    isPureReleaseVersionFileSet(input.changedPaths) &&
    precheck.needsCargo;
  if (
    precheck.docsOnly ||
    precheck.tsOnly ||
    (input.eventName !== "pull_request" && !isPureMergeGroupVersionCut)
  ) {
    const plan = buildStaticPlan(
      precheck.cacheWarm
        ? "cache_warm"
        : precheck.docsOnly
          ? "docs"
          : precheck.tsOnly
            ? "ts_only"
            : "full",
      input.testBuilderUsesUbicloud,
    );
    console.log(JSON.stringify({ stage: "plan", changedPaths: input.changedPaths, plan }, null, 2));
    writePlanOutputs(input.outputPath, plan, input.nowMs);
    return;
  }

  const rawMetadata: unknown = JSON.parse(
    runTool(
      "cargo",
      ["metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"],
      input.repositoryRoot,
    ),
  );
  const metadata = workspaceMetadataSchema.parse(rawMetadata);
  const memberIds = new Set(metadata.workspace_members);
  const memberNames = new Set(
    metadata.packages.filter((pkg) => memberIds.has(pkg.id)).map((pkg) => pkg.name),
  );
  const { workspaceManifest, lockfile, observationSchema } = collectManifestChanges({
    base: input.base,
    head: input.head,
    repositoryRoot: input.repositoryRoot,
    changedPaths: input.changedPaths,
    memberNames,
  });
  const plan = deriveCiPlanFromInputs({
    eventName: input.eventName,
    mergeQueueActive: input.mergeQueueActive === true,
    testBuilderUsesUbicloud: input.testBuilderUsesUbicloud === true,
    changedPaths: input.changedPaths,
    metadata,
    repositoryRoot: input.repositoryRoot,
    workspaceManifest,
    lockfile,
    observationSchema,
    verificationInputs: input.verificationInputs,
  });
  console.log(JSON.stringify({ stage: "plan", changedPaths: input.changedPaths, plan }, null, 2));
  writePlanOutputs(input.outputPath, plan, input.nowMs);
}

function collectMergeGroupChangedPaths(
  repositoryRoot: string,
  base: string | undefined,
  head: string | undefined,
): { readonly baseRevision: string; readonly changedPaths: string[] } | undefined {
  if (
    base === undefined ||
    head === undefined ||
    base.length === 0 ||
    head.length === 0 ||
    base.startsWith("-") ||
    head.startsWith("-") ||
    /^0+$/u.test(base) ||
    /^0+$/u.test(head)
  ) {
    return undefined;
  }
  for (const revision of [base, head]) {
    const verified = spawnSync(
      "git",
      ["rev-parse", "--verify", "--quiet", `${revision}^{commit}`],
      {
        cwd: repositoryRoot,
        encoding: "utf8",
      },
    );
    if (verified.error !== undefined || verified.status !== 0) return undefined;
  }
  const ancestor = spawnSync(
    "git",
    ["merge-base", "--is-ancestor", `${base}^{commit}`, `${head}^{commit}`],
    { cwd: repositoryRoot, encoding: "utf8" },
  );
  if (ancestor.error !== undefined || ancestor.status !== 0) return undefined;
  const diff = spawnSync(
    "git",
    ["diff", "--name-only", "--no-renames", "-z", `${base}..${head}`, "--"],
    { cwd: repositoryRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (diff.error !== undefined || diff.status !== 0) return undefined;
  return {
    baseRevision: base,
    changedPaths: diff.stdout.split("\0").filter(Boolean),
  };
}

export function main(nowMs: number, arguments_: readonly string[] = process.argv.slice(2)): number {
  const subcommand = arguments_[0];
  if (arguments_.length !== 1 || (subcommand !== "--precheck" && subcommand !== "--plan")) {
    console.error("Usage: node verification/tooling/select-ci-plan.ts --precheck | --plan");
    return 2;
  }
  try {
    const environment = z
      .object({
        CI_MERGE_QUEUE_ACTIVE: z.string().optional(),
        TEST_BUILDER_RUNNER: z.string().optional(),
        CI_EVENT_NAME: z.string().min(1),
        CI_DIFF_BASE: z.string().optional(),
        CI_DIFF_HEAD: z.string().optional(),
        GITHUB_OUTPUT: z.string().min(1),
      })
      .parse(process.env);
    const repositoryRoot = runTool(
      "git",
      ["rev-parse", "--show-toplevel"],
      process.cwd(),
    ).trimEnd();

    let changedPaths: string[] = [];
    let baseRevision: string | undefined;
    if (environment.CI_EVENT_NAME === "pull_request") {
      const base = z.string().min(1).parse(environment.CI_DIFF_BASE);
      const head = z.string().min(1).parse(environment.CI_DIFF_HEAD);
      const resolved = resolvePullRequestDiffBase(repositoryRoot, base, head);
      baseRevision = resolved.effectiveBase;
      changedPaths = runTool(
        "git",
        ["diff", "--name-only", "--no-renames", "-z", resolved.diffRange, "--"],
        repositoryRoot,
      )
        .split("\0")
        .filter(Boolean);
    } else if (environment.CI_EVENT_NAME === "merge_group") {
      const mergeGroupDiff = collectMergeGroupChangedPaths(
        repositoryRoot,
        environment.CI_DIFF_BASE,
        environment.CI_DIFF_HEAD,
      );
      if (mergeGroupDiff !== undefined) {
        baseRevision = mergeGroupDiff.baseRevision;
        changedPaths = mergeGroupDiff.changedPaths;
      }
    }
    const verificationInputs = buildVerificationInputIndex(
      loadRepositorySnapshot(
        repositoryRoot,
        baseRevision === undefined ? undefined : { baseRevision, changedPaths },
      ),
    );

    if (subcommand === "--precheck") {
      const precheck = evaluatePrecheck(
        environment.CI_EVENT_NAME,
        changedPaths,
        verificationInputs,
        environment.CI_MERGE_QUEUE_ACTIVE === "true",
      );
      console.log(JSON.stringify({ stage: "precheck", changedPaths, precheck }, null, 2));
      writePrecheckOutputs(environment.GITHUB_OUTPUT, precheck);
      return 0;
    }

    runPlanSubcommand({
      nowMs,
      mergeQueueActive: environment.CI_MERGE_QUEUE_ACTIVE === "true",
      testBuilderUsesUbicloud: isUbicloudTestBuilderRunner(environment.TEST_BUILDER_RUNNER),
      eventName: environment.CI_EVENT_NAME,
      base: baseRevision ?? environment.CI_DIFF_BASE,
      head: environment.CI_DIFF_HEAD,
      outputPath: environment.GITHUB_OUTPUT,
      repositoryRoot,
      changedPaths,
      verificationInputs,
    });
    return 0;
  } catch (error) {
    const message = (error instanceof Error ? error.message : String(error))
      .replaceAll(process.cwd(), "<workspace>")
      .replaceAll(homedir(), "<home>");
    console.error(`CI plan selection failed: ${message}`);
    return 2;
  }
}

if (import.meta.main) process.exitCode = main(Date.now());
