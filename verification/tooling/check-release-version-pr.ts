import { spawnSync } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { parse as parseToml } from "smol-toml";
import { z } from "zod";
import { isPureReleaseVersionFileSet } from "./ci-path-obligations.ts";
import { isVerifiedPureReleaseVersionBump } from "./select-ci-plan.ts";
import { compareSemver, parseStrictSemver } from "./validate-release-ref.ts";
import {
  classifyLockfileChange,
  classifyObservationSchemaChange,
  classifyWorkspaceManifestChange,
  didAnyInheritingLockVersionChange,
  didObservationSchemaVersionChange,
  didWorkspaceVersionChange,
  memberInheritsWorkspaceVersion,
  PROVIDER_OBSERVATION_SCHEMA_PATH,
  RELEASE_VERSION_FILES,
  resolvePullRequestDiffBase,
} from "./workspace-version-change.ts";

const releaseVersionFileSet: ReadonlySet<string> = new Set(RELEASE_VERSION_FILES);

export const RELEASE_VERSION_PR_HINT =
  "Ordinary feature PRs targeting main must not bump the workspace release version. Revert version edits in Cargo.toml, Cargo.lock, and provider_observation.schema.json here; cut versions only in a dedicated release-cut PR via `pnpm --dir verification run release:version -- <version>`.";

export type ReleaseVersionPrGuardResult =
  | { readonly ok: true; readonly kind: "no_version_change" }
  | {
      readonly ok: true;
      readonly kind: "pure_release_cut";
      readonly baseVersion: string;
      readonly headVersion: string;
    }
  | {
      readonly ok: false;
      readonly reason: string;
      readonly hint: string;
    };

export interface ReleaseVersionPrGuardInput {
  readonly changedPaths: readonly string[];
  readonly baseManifestText: string | undefined;
  readonly headManifestText: string | undefined;
  readonly baseLockText: string | undefined;
  readonly headLockText: string | undefined;
  readonly baseObservationSchemaText: string | undefined;
  readonly headObservationSchemaText: string | undefined;
  readonly workspaceMemberNames: ReadonlySet<string>;
  readonly inheritingMemberNames: ReadonlySet<string>;
  readonly baseInheritingMemberNames?: ReadonlySet<string> | undefined;
  readonly headConsistencyError?: string | undefined;
}

const rootManifestSchema = z.object({
  workspace: z.object({
    members: z.array(z.string().min(1)).min(1),
    package: z.object({ version: z.string() }),
  }),
});

const memberManifestSchema = z.object({
  package: z.object({
    name: z.string().min(1),
  }),
});

const lockfileSchema = z.object({
  package: z.array(
    z.object({
      name: z.string(),
      version: z.string(),
      source: z.string().optional(),
    }),
  ),
});

const observationSchemaHeadSchema = z.object({
  "x-router-version": z.string(),
});

function hasStrictVersionIncrease(baseVersion: string, headVersion: string): boolean {
  try {
    return compareSemver(parseStrictSemver(headVersion), parseStrictSemver(baseVersion)) > 0;
  } catch {
    return false;
  }
}

function hasAnyReleaseVersionSignal(
  input: ReleaseVersionPrGuardInput,
  uniquePaths: readonly string[],
): boolean {
  const manifestVersionChanged =
    uniquePaths.includes("Cargo.toml") &&
    input.baseManifestText !== undefined &&
    input.headManifestText !== undefined &&
    didWorkspaceVersionChange(input.baseManifestText, input.headManifestText);
  const schemaVersionChanged =
    uniquePaths.includes(PROVIDER_OBSERVATION_SCHEMA_PATH) &&
    input.baseObservationSchemaText !== undefined &&
    input.headObservationSchemaText !== undefined &&
    didObservationSchemaVersionChange(
      input.baseObservationSchemaText,
      input.headObservationSchemaText,
    );
  const commonInheritingMemberNames =
    input.baseInheritingMemberNames === undefined
      ? input.inheritingMemberNames
      : new Set(
          [...input.inheritingMemberNames].filter((name) =>
            input.baseInheritingMemberNames?.has(name),
          ),
        );
  const lockVersionChanged =
    uniquePaths.includes("Cargo.lock") &&
    input.baseLockText !== undefined &&
    input.headLockText !== undefined &&
    didAnyInheritingLockVersionChange(
      input.baseLockText,
      input.headLockText,
      commonInheritingMemberNames,
    );
  return manifestVersionChanged || schemaVersionChanged || lockVersionChanged;
}

function diagnoseInvalidReleaseBump(input: {
  readonly workspaceManifest: ReturnType<typeof classifyWorkspaceManifestChange>;
  readonly lockfile: ReturnType<typeof classifyLockfileChange>;
  readonly observationSchema: ReturnType<typeof classifyObservationSchemaChange>;
}): string {
  const { workspaceManifest, lockfile, observationSchema } = input;
  if (workspaceManifest.kind !== "version_only") {
    return "Root Cargo.toml contains non-version edits or an invalid [workspace.package].version change.";
  }
  if (!hasStrictVersionIncrease(workspaceManifest.baseVersion, workspaceManifest.headVersion)) {
    return `Workspace release version must strictly increase with strict semver (${workspaceManifest.baseVersion} -> ${workspaceManifest.headVersion}).`;
  }
  if (observationSchema.kind !== "version_only") {
    return "provider_observation.schema.json contains structural or formatting edits beyond x-router-version.";
  }
  if (
    observationSchema.baseVersion !== workspaceManifest.baseVersion ||
    observationSchema.headVersion !== workspaceManifest.headVersion
  ) {
    return `provider_observation.schema.json version (${observationSchema.baseVersion} -> ${observationSchema.headVersion}) does not match Cargo.toml (${workspaceManifest.baseVersion} -> ${workspaceManifest.headVersion}).`;
  }
  if (lockfile.kind !== "local_versions_only") {
    return "Cargo.lock contains edits beyond local workspace member versions.";
  }
  return "Cargo.lock inheriting workspace member versions are incomplete or do not match the workspace version bump.";
}

/**
 * Pure PR guard enforcing that release-version edits on PRs targeting `main`
 * occur only inside a dedicated, verified three-file release-cut PR.
 */
export function evaluateReleaseVersionPrGuard(
  input: ReleaseVersionPrGuardInput,
): ReleaseVersionPrGuardResult {
  const uniquePaths = [...new Set(input.changedPaths)];
  if (!hasAnyReleaseVersionSignal(input, uniquePaths)) {
    return { ok: true, kind: "no_version_change" };
  }

  const extraFiles = uniquePaths.filter((path) => !releaseVersionFileSet.has(path)).sort();
  if (extraFiles.length > 0) {
    return {
      ok: false,
      reason: `Release version edits cannot be mixed with non-version files: ${extraFiles.join(", ")}.`,
      hint: RELEASE_VERSION_PR_HINT,
    };
  }

  const missingFiles = RELEASE_VERSION_FILES.filter((path) => !uniquePaths.includes(path));
  if (missingFiles.length > 0) {
    return {
      ok: false,
      reason: `Incomplete release version bump; missing required release file(s): ${missingFiles.join(", ")}.`,
      hint: RELEASE_VERSION_PR_HINT,
    };
  }

  const workspaceManifest =
    input.baseManifestText !== undefined && input.headManifestText !== undefined
      ? classifyWorkspaceManifestChange(input.baseManifestText, input.headManifestText)
      : ({ kind: "other" } as const);
  const lockfile =
    input.baseLockText !== undefined && input.headLockText !== undefined
      ? classifyLockfileChange(input.baseLockText, input.headLockText, input.workspaceMemberNames)
      : ({ kind: "other" } as const);
  const observationSchema =
    input.baseObservationSchemaText !== undefined && input.headObservationSchemaText !== undefined
      ? classifyObservationSchemaChange(
          input.baseObservationSchemaText,
          input.headObservationSchemaText,
        )
      : ({ kind: "other" } as const);

  if (
    !isVerifiedPureReleaseVersionBump({
      changedPaths: uniquePaths,
      workspaceManifest,
      lockfile,
      observationSchema,
      inheritingMemberNames: input.inheritingMemberNames,
    })
  ) {
    return {
      ok: false,
      reason: diagnoseInvalidReleaseBump({ workspaceManifest, lockfile, observationSchema }),
      hint: RELEASE_VERSION_PR_HINT,
    };
  }

  if (input.headConsistencyError !== undefined) {
    return {
      ok: false,
      reason: `Head tree failed release version consistency check: ${input.headConsistencyError}`,
      hint: RELEASE_VERSION_PR_HINT,
    };
  }

  if (workspaceManifest.kind !== "version_only") {
    return {
      ok: false,
      reason: "Root Cargo.toml version change could not be verified.",
      hint: RELEASE_VERSION_PR_HINT,
    };
  }

  return {
    ok: true,
    kind: "pure_release_cut",
    baseVersion: workspaceManifest.baseVersion,
    headVersion: workspaceManifest.headVersion,
  };
}

function runGit(directory: string, arguments_: readonly string[]): string {
  const result = spawnSync("git", arguments_, {
    cwd: directory,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error !== undefined) throw result.error;
  if (result.status !== 0) {
    throw new Error(`git ${arguments_[0] ?? ""} failed: ${result.stderr.trim()}`);
  }
  return result.stdout;
}

function readGitBlob(directory: string, revision: string, filePath: string): string | undefined {
  const result = spawnSync("git", ["show", `${revision}:${filePath}`], {
    cwd: directory,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  return result.status === 0 ? result.stdout : undefined;
}

function collectWorkspaceMembers(
  directory: string,
  revision: string,
  manifestText: string,
): {
  readonly workspaceMemberNames: Set<string>;
  readonly inheritingMemberNames: Set<string>;
  readonly workspaceVersion: string;
} {
  const parsed = rootManifestSchema.parse(parseToml(manifestText));
  const workspaceMemberNames = new Set<string>();
  const inheritingMemberNames = new Set<string>();
  for (const memberDirectory of parsed.workspace.members) {
    const memberText = readGitBlob(directory, revision, `${memberDirectory}/Cargo.toml`);
    if (memberText === undefined) {
      throw new Error(
        `Missing workspace member manifest ${memberDirectory}/Cargo.toml at ${revision}`,
      );
    }
    const { name } = memberManifestSchema.parse(parseToml(memberText)).package;
    workspaceMemberNames.add(name);
    if (memberInheritsWorkspaceVersion(memberText)) inheritingMemberNames.add(name);
  }
  return {
    workspaceMemberNames,
    inheritingMemberNames,
    workspaceVersion: parsed.workspace.package.version,
  };
}

function collectBaseInheritingMembers(
  directory: string,
  baseRevision: string,
  baseManifestText: string | undefined,
): Set<string> | undefined {
  if (baseManifestText === undefined) return undefined;
  try {
    return collectWorkspaceMembers(directory, baseRevision, baseManifestText).inheritingMemberNames;
  } catch {
    return undefined;
  }
}

function checkHeadConsistencyFromBlobs(input: {
  readonly headVersion: string;
  readonly headLockText: string | undefined;
  readonly headObservationSchemaText: string | undefined;
  readonly inheritingMemberNames: ReadonlySet<string>;
}): string | undefined {
  try {
    parseStrictSemver(input.headVersion);
    if (input.inheritingMemberNames.size === 0) {
      return "No workspace members inherit the release version";
    }
    if (input.headLockText === undefined) return "Missing Cargo.lock at head revision";
    const missing = new Set(input.inheritingMemberNames);
    for (const entry of lockfileSchema.parse(parseToml(input.headLockText)).package) {
      if (entry.source !== undefined || !input.inheritingMemberNames.has(entry.name)) continue;
      if (!missing.delete(entry.name)) return `Duplicate local Cargo.lock package ${entry.name}`;
      if (entry.version !== input.headVersion) {
        return `Cargo.lock ${entry.name} is ${entry.version}, expected ${input.headVersion}`;
      }
    }
    if (missing.size > 0) {
      return `Missing local Cargo.lock packages: ${[...missing].join(", ")}`;
    }
    if (input.headObservationSchemaText === undefined) {
      return `Missing ${PROVIDER_OBSERVATION_SCHEMA_PATH} at head revision`;
    }
    const parsedSchema = observationSchemaHeadSchema.parse(
      JSON.parse(input.headObservationSchemaText),
    );
    if (parsedSchema["x-router-version"] !== input.headVersion) {
      return `Expected x-router-version ${input.headVersion}`;
    }
    return undefined;
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
}

function checkHeadConsistency(input: {
  readonly repositoryRoot: string;
  readonly headRevision: string;
  readonly headVersion: string;
  readonly headLockText: string | undefined;
  readonly headObservationSchemaText: string | undefined;
  readonly inheritingMemberNames: ReadonlySet<string>;
}): string | undefined {
  const checkedOutHead = runGit(input.repositoryRoot, ["rev-parse", "HEAD"]).trim();
  const resolvedHead = runGit(input.repositoryRoot, [
    "rev-parse",
    `${input.headRevision}^{commit}`,
  ]).trim();
  if (checkedOutHead === resolvedHead) {
    const checkScript = join(import.meta.dirname, "set-release-version.ts");
    const result = spawnSync(
      process.execPath,
      [checkScript, "--repo", input.repositoryRoot, "--check"],
      { encoding: "utf8" },
    );
    if (result.error !== undefined) return result.error.message;
    if (result.status !== 0) {
      return (result.stderr || result.stdout).trim() || "set-release-version.ts --check failed";
    }
    return undefined;
  }
  return checkHeadConsistencyFromBlobs(input);
}

function runGuardForRepository(input: {
  readonly repositoryRoot: string;
  readonly baseRevision: string;
  readonly headRevision: string;
}): ReleaseVersionPrGuardResult {
  const { effectiveBase, diffRange } = resolvePullRequestDiffBase(
    input.repositoryRoot,
    input.baseRevision,
    input.headRevision,
  );
  const changedPaths = runGit(input.repositoryRoot, [
    "diff",
    "--name-only",
    "--no-renames",
    "-z",
    diffRange,
    "--",
  ])
    .split("\0")
    .filter(Boolean);

  if (!changedPaths.some((path) => releaseVersionFileSet.has(path))) {
    return { ok: true, kind: "no_version_change" };
  }

  const baseManifestText = readGitBlob(input.repositoryRoot, effectiveBase, "Cargo.toml");
  const headManifestText = readGitBlob(input.repositoryRoot, input.headRevision, "Cargo.toml");
  const baseLockText = readGitBlob(input.repositoryRoot, effectiveBase, "Cargo.lock");
  const headLockText = readGitBlob(input.repositoryRoot, input.headRevision, "Cargo.lock");
  const baseObservationSchemaText = readGitBlob(
    input.repositoryRoot,
    effectiveBase,
    PROVIDER_OBSERVATION_SCHEMA_PATH,
  );
  const headObservationSchemaText = readGitBlob(
    input.repositoryRoot,
    input.headRevision,
    PROVIDER_OBSERVATION_SCHEMA_PATH,
  );

  if (headManifestText === undefined) {
    throw new Error(`Missing Cargo.toml at ${input.headRevision}`);
  }
  const {
    workspaceMemberNames,
    inheritingMemberNames,
    workspaceVersion: headVersion,
  } = collectWorkspaceMembers(input.repositoryRoot, input.headRevision, headManifestText);
  const baseInheritingMemberNames = collectBaseInheritingMembers(
    input.repositoryRoot,
    effectiveBase,
    baseManifestText,
  );

  const headConsistencyError = isPureReleaseVersionFileSet(changedPaths)
    ? checkHeadConsistency({
        repositoryRoot: input.repositoryRoot,
        headRevision: input.headRevision,
        headVersion,
        headLockText,
        headObservationSchemaText,
        inheritingMemberNames,
      })
    : undefined;

  return evaluateReleaseVersionPrGuard({
    changedPaths,
    baseManifestText,
    headManifestText,
    baseLockText,
    headLockText,
    baseObservationSchemaText,
    headObservationSchemaText,
    workspaceMemberNames,
    inheritingMemberNames,
    baseInheritingMemberNames,
    headConsistencyError,
  });
}

export function main(arguments_: readonly string[] = process.argv.slice(2)): number {
  try {
    const { values, positionals } = parseArgs({
      args: [...arguments_],
      allowPositionals: false,
      options: {
        repo: { type: "string" },
      },
    });
    if (positionals.length > 0) {
      console.error("Usage: node verification/tooling/check-release-version-pr.ts [--repo DIR]");
      return 2;
    }
    const environment = z
      .object({
        CI_EVENT_NAME: z.string().optional(),
        CI_DIFF_BASE: z.string().min(1),
        CI_DIFF_HEAD: z.string().min(1),
      })
      .parse(process.env);
    if (environment.CI_EVENT_NAME === "merge_group") {
      console.log("Release-version PR guard skipped on merge_group.");
      return 0;
    }
    const repositoryRoot =
      values.repo ?? runGit(process.cwd(), ["rev-parse", "--show-toplevel"]).trimEnd();
    const result = runGuardForRepository({
      repositoryRoot,
      baseRevision: environment.CI_DIFF_BASE,
      headRevision: environment.CI_DIFF_HEAD,
    });
    if (!result.ok) {
      console.error(`Release-version PR guard failed: ${result.reason}\n${result.hint}`);
      return 1;
    }
    if (result.kind === "pure_release_cut") {
      console.log(
        `Release-version PR guard passed: verified pure release cut ${result.baseVersion} -> ${result.headVersion}.`,
      );
    } else {
      console.log("Release-version PR guard passed: no workspace release version change.");
    }
    return 0;
  } catch (error) {
    const message = (error instanceof Error ? error.message : String(error))
      .replaceAll(process.cwd(), "<workspace>")
      .replaceAll(homedir(), "<home>");
    console.error(`Release-version PR guard error: ${message}`);
    return 2;
  }
}

if (import.meta.main) process.exitCode = main();
