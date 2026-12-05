import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, relative, sep } from "node:path";
import { parse as parseToml } from "smol-toml";
import { z } from "zod";
import { isQuotaInputPath } from "./select-quota-stage.ts";

const quotaHarnessPackage = "codex-router-quota-reset-test-harness";
const cliPackage = "codex-router-cli";
const e2ePackages = new Set(["agent-collaboration", "codex-router-debug-hosts"]);
const workerRootPackages = [
  "collaboration-central-cloudflare",
  "collaboration-central-core",
  "collaboration-central-conformance",
];

const metadataPackageSchema = z.object({
  id: z.string().min(1),
  name: z.string().min(1),
  manifest_path: z.string().refine(isAbsolute, "Cargo manifest paths must be absolute"),
  dependencies: z.array(
    z.object({
      name: z.string().min(1),
    }),
  ),
});

const workspaceMetadataSchema = z.object({
  packages: z.array(metadataPackageSchema),
  workspace_members: z.array(z.string().min(1)),
});

export type WorkspaceMetadata = z.infer<typeof workspaceMetadataSchema>;

export interface CiPrecheck {
  readonly needsCargo: boolean;
  readonly docsOnly: boolean;
  readonly tsOnly: boolean;
  readonly workerToolingTouched: boolean;
}

export interface CiPlan {
  readonly mode: "docs" | "ts_only" | "scoped" | "full";
  readonly docsOnly: boolean;
  readonly runTs: boolean;
  readonly runRust: boolean;
  readonly runWorker: boolean;
  readonly runQuota: boolean;
  readonly runE2e: boolean;
  readonly runTests: boolean;
  readonly needsKeychainFeature: boolean;
  readonly cyclePackages: readonly string[];
  readonly testPackages: readonly string[];
  readonly testShards: readonly number[];
  readonly testShardCount: number;
}

const docDirectories = ["docs", "agent-skills", ".agents/skills", ".claude", "tmp"] as const;
const docFiles = new Set(["LICENSE"]);
const quotaSupportDirectories = ["scripts/verification/tui"] as const;
const tsOnlyDirectories = ["review", "scripts/verification", "scripts/tests"] as const;
const workerToolingDirectories = [".sqlx"] as const;
const workerToolingFiles = new Set([
  "scripts/tooling/central-sql-limit-worker.mjs",
  "scripts/tooling/measure-central-workerd-sql.mjs",
  "scripts/tooling/run-central-workerd.mjs",
]);
const globalFullDirectories = [
  ".github/actions/install-ci-tools",
  ".cargo",
  "providers/claude-acp",
  "protocol-schemas",
  "architecture",
] as const;
const globalFullFiles = new Set([
  ".github/workflows/ci.yml",
  ".config/nextest.toml",
  "rust-toolchain",
  "rust-toolchain.toml",
  "rustfmt.toml",
  "clippy.toml",
  "deny.toml",
  "verification/package.json",
  "verification/pnpm-lock.yaml",
  "scripts/tooling/bootstrap-tools.sh",
  "scripts/tooling/tool-versions.tsv",
  "scripts/tooling/ci-rust-cache-command.sh",
  "verification/tooling/select-ci-plan.ts",
  "verification/tooling/select-quota-stage.ts",
]);

function underAnyDirectory(path: string, directories: readonly string[]): boolean {
  return directories.some((directory) => path === directory || path.startsWith(`${directory}/`));
}

export function isPureDocPath(path: string): boolean {
  return docFiles.has(path) || underAnyDirectory(path, docDirectories) || /^[^/]+\.md$/i.test(path);
}

export function isWorkerToolingPath(path: string): boolean {
  return (
    workerToolingFiles.has(path) ||
    underAnyDirectory(path, workerToolingDirectories) ||
    underAnyDirectory(path, ["verification/targets"]) ||
    /^verification\/tooling\/.*central.*\.(?:ts|mts|mjs|json)$/.test(path) ||
    /^verification\/tooling\/.*workerd.*\.(?:ts|mts|mjs|json)$/.test(path)
  );
}

export function isQuotaSupportPath(path: string): boolean {
  return isQuotaInputPath(path, { directories: quotaSupportDirectories, files: [] });
}

export function isTsToolingOnlyPath(path: string): boolean {
  if (globalFullFiles.has(path) || isWorkerToolingPath(path) || isQuotaSupportPath(path)) {
    return false;
  }
  return underAnyDirectory(path, tsOnlyDirectories) || underAnyDirectory(path, ["verification"]);
}

export function isGlobalFullPath(path: string): boolean {
  return globalFullFiles.has(path) || underAnyDirectory(path, globalFullDirectories);
}

export function evaluatePrecheck(eventName: string, changedPaths: readonly string[]): CiPrecheck {
  if (eventName !== "pull_request" || changedPaths.length === 0) {
    return {
      needsCargo: true,
      docsOnly: false,
      tsOnly: false,
      workerToolingTouched: true,
    };
  }
  const docsOnly = changedPaths.every((path) => isPureDocPath(path));
  if (docsOnly) {
    return {
      needsCargo: false,
      docsOnly: true,
      tsOnly: false,
      workerToolingTouched: false,
    };
  }
  const workerToolingTouched = changedPaths.some((path) => isWorkerToolingPath(path));
  const tsOrDocsOnly = changedPaths.every(
    (path) =>
      isPureDocPath(path) ||
      isTsToolingOnlyPath(path) ||
      (isWorkerToolingPath(path) && !underAnyDirectory(path, workerToolingDirectories)),
  );
  if (tsOrDocsOnly && !workerToolingTouched) {
    return {
      needsCargo: false,
      docsOnly: false,
      tsOnly: true,
      workerToolingTouched: false,
    };
  }
  return {
    needsCargo: true,
    docsOnly: false,
    tsOnly: false,
    workerToolingTouched,
  };
}

function deepEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== typeof right || left === null || right === null) return false;
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length && left.every((item, index) => deepEqual(item, right[index]))
    );
  }
  if (Array.isArray(left) || Array.isArray(right)) return false;
  if (typeof left === "object" && typeof right === "object") {
    const leftEntries = Object.entries(left as Record<string, unknown>);
    const rightObject = right as Record<string, unknown>;
    if (leftEntries.length !== Object.keys(rightObject).length) return false;
    return leftEntries.every(
      ([key, value]) => key in rightObject && deepEqual(value, rightObject[key]),
    );
  }
  return false;
}

export function isWorkspaceVersionOnlyCargoTomlBump(baseToml: string, headToml: string): boolean {
  try {
    const base = parseToml(baseToml) as Record<string, unknown>;
    const head = parseToml(headToml) as Record<string, unknown>;
    const stripVersion = (doc: Record<string, unknown>): Record<string, unknown> => {
      const copy = structuredClone(doc);
      const workspace = copy.workspace;
      if (workspace !== null && typeof workspace === "object" && !Array.isArray(workspace)) {
        const pkg = (workspace as Record<string, unknown>).package;
        if (pkg !== null && typeof pkg === "object" && !Array.isArray(pkg)) {
          delete (pkg as Record<string, unknown>).version;
        }
      }
      return copy;
    };
    return deepEqual(stripVersion(base), stripVersion(head));
  } catch {
    return false;
  }
}

export function isWorkspaceVersionOnlyCargoLockBump(
  baseLock: string,
  headLock: string,
  workspaceMemberNames: ReadonlySet<string>,
): boolean {
  try {
    const base = parseToml(baseLock) as { package?: Array<Record<string, unknown>> };
    const head = parseToml(headLock) as { package?: Array<Record<string, unknown>> };
    if (!Array.isArray(base.package) || !Array.isArray(head.package)) return false;
    const stripLocalVersions = (
      packages: Array<Record<string, unknown>>,
    ): Array<Record<string, unknown>> =>
      packages.map((entry) => {
        const name = entry.name;
        const source = entry.source;
        if (typeof name === "string" && workspaceMemberNames.has(name) && source === undefined) {
          const copy = { ...entry };
          delete copy.version;
          return copy;
        }
        return entry;
      });
    return deepEqual(stripLocalVersions(base.package), stripLocalVersions(head.package));
  } catch {
    return false;
  }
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

interface ClassifiedChanges {
  readonly editedSet: Set<string>;
  readonly workerTouched: boolean;
  readonly versionReleaseTargetsOnly: boolean;
  readonly quotaSupportTouched: boolean;
}

function buildStaticPlan(mode: "docs" | "ts_only" | "full", runWorker = true): CiPlan {
  if (mode === "full") {
    return {
      mode: "full",
      docsOnly: false,
      runTs: true,
      runRust: true,
      runWorker,
      runQuota: true,
      runE2e: true,
      runTests: true,
      needsKeychainFeature: true,
      cyclePackages: [],
      testPackages: [],
      testShards: runWorker ? [1, 2] : [1, 2, 3],
      testShardCount: runWorker ? 2 : 3,
    };
  }
  return {
    mode,
    docsOnly: mode === "docs",
    runTs: mode === "ts_only",
    runRust: false,
    runWorker: false,
    runQuota: false,
    runE2e: false,
    runTests: false,
    needsKeychainFeature: false,
    cyclePackages: [],
    testPackages: [],
    testShards: [1],
    testShardCount: 1,
  };
}

function classifyPullRequestChanges(
  changedPaths: readonly string[],
  memberDirs: readonly MemberDir[],
  cargoTomlVersionOnlyBump: boolean,
  cargoLockVersionOnlyBump: boolean,
): ClassifiedChanges | null {
  const editedSet = new Set<string>();
  let workerTouched = false;
  let versionReleaseTargetsOnly = false;
  let quotaSupportTouched = false;

  for (const path of changedPaths) {
    if (isGlobalFullPath(path)) return null;
    if (path === "Cargo.toml") {
      if (!cargoTomlVersionOnlyBump) return null;
      versionReleaseTargetsOnly = true;
      continue;
    }
    if (path === "Cargo.lock") {
      if (!cargoLockVersionOnlyBump) return null;
      versionReleaseTargetsOnly = true;
      continue;
    }
    if (isPureDocPath(path) || isTsToolingOnlyPath(path)) continue;
    if (isWorkerToolingPath(path)) {
      workerTouched = true;
      continue;
    }
    if (isQuotaSupportPath(path)) {
      quotaSupportTouched = true;
      continue;
    }
    const owner = memberDirs.find(
      (entry) => path === entry.dir || path.startsWith(`${entry.dir}/`),
    );
    if (owner === undefined) {
      // Unmapped non-doc file fails closed to a full validation run.
      return null;
    }
    editedSet.add(owner.name);
  }

  if (versionReleaseTargetsOnly && editedSet.size === 0 && !workerTouched) {
    editedSet.add(cliPackage);
    editedSet.add("agent-collaboration");
  }

  return { editedSet, workerTouched, versionReleaseTargetsOnly, quotaSupportTouched };
}

function buildReverseDependencyMap(
  memberPackages: readonly WorkspaceMemberPackage[],
  memberByName: ReadonlyMap<string, WorkspaceMemberPackage>,
): Map<string, Set<string>> {
  const reverseDeps = new Map<string, Set<string>>();
  for (const pkg of memberPackages) {
    for (const dep of pkg.dependencies) {
      if (!memberByName.has(dep.name)) continue;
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
  memberByName: ReadonlyMap<string, WorkspaceMemberPackage>,
): Set<string> {
  const closure = new Set<string>();
  const queue = [...roots];
  while (queue.length > 0) {
    const current = queue.pop();
    if (current === undefined || closure.has(current)) continue;
    const pkg = memberByName.get(current);
    if (pkg === undefined) continue;
    closure.add(current);
    for (const dep of pkg.dependencies) {
      if (memberByName.has(dep.name) && !closure.has(dep.name)) {
        queue.push(dep.name);
      }
    }
  }
  return closure;
}

export function deriveCiPlanFromInputs(input: {
  readonly eventName: string;
  readonly changedPaths: readonly string[];
  readonly metadata: WorkspaceMetadata;
  readonly repositoryRoot: string;
  readonly cargoTomlVersionOnlyBump: boolean;
  readonly cargoLockVersionOnlyBump: boolean;
}): CiPlan {
  const precheck = evaluatePrecheck(input.eventName, input.changedPaths);
  if (precheck.docsOnly) return buildStaticPlan("docs");
  if (precheck.tsOnly) return buildStaticPlan("ts_only");
  if (input.eventName !== "pull_request" || input.changedPaths.length === 0) {
    return buildStaticPlan("full", true);
  }

  const memberIds = new Set(input.metadata.workspace_members);
  const memberPackages = input.metadata.packages.filter((pkg) => memberIds.has(pkg.id));
  const memberByName = new Map(memberPackages.map((pkg) => [pkg.name, pkg]));
  const memberDirs = memberPackages
    .map((pkg) => ({
      name: pkg.name,
      dir: repoRelativeDir(input.repositoryRoot, pkg.manifest_path),
    }))
    .sort((a, b) => b.dir.length - a.dir.length);

  const classified = classifyPullRequestChanges(
    input.changedPaths,
    memberDirs,
    input.cargoTomlVersionOnlyBump,
    input.cargoLockVersionOnlyBump,
  );
  if (classified === null) return buildStaticPlan("full", true);

  const reverseDeps = buildReverseDependencyMap(memberPackages, memberByName);
  const affected = collectReverseClosure(classified.editedSet, reverseDeps);
  const workerClosure = collectForwardClosure(workerRootPackages, memberByName);
  const runWorker =
    precheck.workerToolingTouched ||
    classified.workerTouched ||
    [...classified.editedSet].some((pkgName) => workerClosure.has(pkgName));

  const runQuota =
    affected.has(quotaHarnessPackage) ||
    classified.quotaSupportTouched ||
    input.changedPaths.some((path) => path === "protocol-schemas/acp-protocol/stable-schema.json");
  const testPackages = [...affected].filter((name) => name !== quotaHarnessPackage).sort();
  const cyclePackages = [...classified.editedSet].sort();
  const runTests = testPackages.length > 0;
  const runE2e = testPackages.some((name) => e2ePackages.has(name));
  const needsKeychainFeature = testPackages.includes(cliPackage);
  const shardCount = runTests ? (runWorker || testPackages.length <= 20 ? 2 : 3) : 1;
  const testShards = Array.from({ length: shardCount }, (_, index) => index + 1);

  return {
    mode: "scoped",
    docsOnly: false,
    runTs: true,
    runRust: classified.editedSet.size > 0 || runWorker || classified.quotaSupportTouched,
    runWorker,
    runQuota,
    runE2e,
    runTests,
    needsKeychainFeature,
    cyclePackages,
    testPackages,
    testShards,
    testShardCount: shardCount,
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
    `mode=${precheck.docsOnly ? "docs" : precheck.tsOnly ? "ts_only" : "full"}`,
    `run_ts=${!precheck.docsOnly}`,
    `run_rust=${precheck.needsCargo}`,
    `run_worker=${precheck.needsCargo}`,
    `run_quota=${precheck.needsCargo}`,
    `run_e2e=${precheck.needsCargo}`,
    `run_tests=${precheck.needsCargo}`,
    `needs_keychain_feature=${precheck.needsCargo}`,
    `cycle_packages=`,
    `test_packages_args=--workspace --exclude ${quotaHarnessPackage}`,
    `test_shards=[1]`,
    `test_shard_count=1`,
  ];
  appendFileSync(outputPath, `${lines.join("\n")}\n`);
}

function writeFullPlanOutputs(outputPath: string, plan: CiPlan): void {
  const testPackagesArgs =
    plan.mode === "full"
      ? `--workspace --exclude ${quotaHarnessPackage}`
      : plan.testPackages.map((name) => `-p ${name}`).join(" ");
  const lines = [
    `mode=${plan.mode}`,
    `docs_only=${plan.docsOnly}`,
    `run_ts=${plan.runTs}`,
    `run_rust=${plan.runRust}`,
    `run_worker=${plan.runWorker}`,
    `run_quota=${plan.runQuota}`,
    `run_e2e=${plan.runE2e}`,
    `run_tests=${plan.runTests}`,
    `needs_keychain_feature=${plan.needsKeychainFeature}`,
    `cycle_packages=${plan.cyclePackages.join(",")}`,
    `test_packages_args=${testPackagesArgs}`,
    `test_shards=${JSON.stringify(plan.testShards)}`,
    `test_shard_count=${plan.testShardCount}`,
  ];
  appendFileSync(outputPath, `${lines.join("\n")}\n`);
}

function collectVersionBumpFlags(input: {
  readonly eventName: string;
  readonly base: string | undefined;
  readonly head: string | undefined;
  readonly repositoryRoot: string;
  readonly changedPaths: readonly string[];
  readonly memberNames: ReadonlySet<string>;
}): { readonly cargoTomlVersionOnlyBump: boolean; readonly cargoLockVersionOnlyBump: boolean } {
  let cargoTomlVersionOnlyBump = false;
  let cargoLockVersionOnlyBump = false;
  if (input.eventName !== "pull_request") {
    return { cargoTomlVersionOnlyBump, cargoLockVersionOnlyBump };
  }
  const base = z.string().min(1).parse(input.base);
  const head = z.string().min(1).parse(input.head);
  if (input.changedPaths.includes("Cargo.toml")) {
    const baseToml = readGitBlobIfPresent(input.repositoryRoot, base, "Cargo.toml");
    const headToml = readGitBlobIfPresent(input.repositoryRoot, head, "Cargo.toml");
    if (baseToml !== undefined && headToml !== undefined) {
      cargoTomlVersionOnlyBump = isWorkspaceVersionOnlyCargoTomlBump(baseToml, headToml);
    }
  }
  if (input.changedPaths.includes("Cargo.lock")) {
    const baseLock = readGitBlobIfPresent(input.repositoryRoot, base, "Cargo.lock");
    const headLock = readGitBlobIfPresent(input.repositoryRoot, head, "Cargo.lock");
    if (baseLock !== undefined && headLock !== undefined) {
      cargoLockVersionOnlyBump = isWorkspaceVersionOnlyCargoLockBump(
        baseLock,
        headLock,
        input.memberNames,
      );
    }
  }
  return { cargoTomlVersionOnlyBump, cargoLockVersionOnlyBump };
}

function runPlanSubcommand(input: {
  readonly eventName: string;
  readonly base: string | undefined;
  readonly head: string | undefined;
  readonly outputPath: string;
  readonly repositoryRoot: string;
  readonly changedPaths: readonly string[];
}): void {
  const precheck = evaluatePrecheck(input.eventName, input.changedPaths);
  if (precheck.docsOnly || precheck.tsOnly) {
    const plan = buildStaticPlan(precheck.docsOnly ? "docs" : "ts_only");
    console.log(JSON.stringify({ stage: "plan", changedPaths: input.changedPaths, plan }, null, 2));
    writeFullPlanOutputs(input.outputPath, plan);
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
  const { cargoTomlVersionOnlyBump, cargoLockVersionOnlyBump } = collectVersionBumpFlags({
    eventName: input.eventName,
    base: input.base,
    head: input.head,
    repositoryRoot: input.repositoryRoot,
    changedPaths: input.changedPaths,
    memberNames,
  });
  const plan = deriveCiPlanFromInputs({
    eventName: input.eventName,
    changedPaths: input.changedPaths,
    metadata,
    repositoryRoot: input.repositoryRoot,
    cargoTomlVersionOnlyBump,
    cargoLockVersionOnlyBump,
  });
  console.log(JSON.stringify({ stage: "plan", changedPaths: input.changedPaths, plan }, null, 2));
  writeFullPlanOutputs(input.outputPath, plan);
}

export function main(arguments_: readonly string[] = process.argv.slice(2)): number {
  const subcommand = arguments_[0];
  if (arguments_.length !== 1 || (subcommand !== "--precheck" && subcommand !== "--plan")) {
    console.error("Usage: node verification/tooling/select-ci-plan.ts --precheck | --plan");
    return 2;
  }
  try {
    const environment = z
      .object({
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
    if (environment.CI_EVENT_NAME === "pull_request") {
      const base = z.string().min(1).parse(environment.CI_DIFF_BASE);
      const head = z.string().min(1).parse(environment.CI_DIFF_HEAD);
      changedPaths = runTool(
        "git",
        ["diff", "--name-only", "--no-renames", "-z", `${base}...${head}`, "--"],
        repositoryRoot,
      )
        .split("\0")
        .filter(Boolean);
    }

    if (subcommand === "--precheck") {
      const precheck = evaluatePrecheck(environment.CI_EVENT_NAME, changedPaths);
      console.log(JSON.stringify({ stage: "precheck", changedPaths, precheck }, null, 2));
      writePrecheckOutputs(environment.GITHUB_OUTPUT, precheck);
      return 0;
    }

    runPlanSubcommand({
      eventName: environment.CI_EVENT_NAME,
      base: environment.CI_DIFF_BASE,
      head: environment.CI_DIFF_HEAD,
      outputPath: environment.GITHUB_OUTPUT,
      repositoryRoot,
      changedPaths,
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

if (import.meta.main) process.exitCode = main();
