import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { z } from "zod";
import {
  evaluateReleaseVersionPrGuard,
  RELEASE_VERSION_PR_HINT,
} from "./check-release-version-pr.ts";
import { isVerifiedPureReleaseVersionBump } from "./select-ci-plan.ts";
import {
  PROVIDER_OBSERVATION_SCHEMA_PATH,
  RELEASE_VERSION_FILES,
} from "./workspace-version-change.ts";

const guardScript = join(import.meta.dirname, "check-release-version-pr.ts");
const bumperScript = join(import.meta.dirname, "set-release-version.ts");
const plannerScript = join(import.meta.dirname, "select-ci-plan.ts");

const baseManifest = `[workspace]
members = ["app", "lib", "fixed"]
[workspace.package]
edition = "2024"
version = "1.0.0"
[workspace.dependencies]
serde = "1.0"
`;

const baseLock = `version = 4

[[package]]
name = "app"
version = "1.0.0"
dependencies = ["library"]

[[package]]
name = "library"
version = "1.0.0"

[[package]]
name = "sqlx-durable-object"
version = "0.2.0"

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
`;

const baseSchema =
  '{"$schema":"https://json-schema.org/draft/2020-12/schema","x-router-version":"1.0.0","$defs":{"A":{"type":"object"}}}\n';

function createTempRepo(t: TestContext) {
  const root = mkdtempSync(join(tmpdir(), "release-version-pr-guard-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  function write(relPath: string, contents: string): void {
    mkdirSync(dirname(join(root, relPath)), { recursive: true });
    writeFileSync(join(root, relPath), contents);
  }

  function git(...args: string[]): string {
    return execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "tag.gpgsign=false",
        ...args,
      ],
      { cwd: root, encoding: "utf8" },
    ).trim();
  }

  write("Cargo.toml", baseManifest);
  write("Cargo.lock", baseLock);
  write(PROVIDER_OBSERVATION_SCHEMA_PATH, baseSchema);
  write("app/Cargo.toml", '[package]\nname = "app"\nversion.workspace = true\n');
  write("app/src/lib.rs", "pub fn ok() -> bool { true }\n");
  write("lib/Cargo.toml", '[package]\nname = "library"\nversion = { workspace = true }\n');
  write("lib/src/lib.rs", "pub fn helper() -> bool { true }\n");
  write("fixed/Cargo.toml", '[package]\nname = "sqlx-durable-object"\nversion = "0.2.0"\n');
  write("fixed/src/lib.rs", "pub fn fixed() -> bool { true }\n");

  git("init", "--quiet", "-b", "main");
  git("add", "-A");
  git("commit", "-m", "initial");
  const baseSha = git("rev-parse", "HEAD");

  function commitAll(message: string): string {
    git("add", "-A");
    git("commit", "-m", message);
    return git("rev-parse", "HEAD");
  }

  function runBumper(nextVersion: string): void {
    const result = spawnSync(
      process.execPath,
      [bumperScript, "--repo", root, nextVersion, "--skip-tag-check"],
      { encoding: "utf8" },
    );
    assert.equal(result.status, 0, result.stderr);
  }

  function runGuard(
    base: string,
    head: string,
    eventName = "pull_request",
  ): { readonly status: number | null; readonly stdout: string; readonly stderr: string } {
    const result = spawnSync(process.execPath, [guardScript, "--repo", root], {
      env: {
        ...process.env,
        CI_EVENT_NAME: eventName,
        CI_DIFF_BASE: base,
        CI_DIFF_HEAD: head,
      },
      encoding: "utf8",
    });
    assert.ifError(result.error);
    return { status: result.status, stdout: result.stdout, stderr: result.stderr };
  }

  return { root, baseSha, write, git, commitAll, runBumper, runGuard };
}

test("pure guard evaluator accepts non-version changes and verified pure release cuts", (): void => {
  const workspaceMemberNames = new Set(["app", "library", "sqlx-durable-object"]);
  const inheritingMemberNames = new Set(["app", "library"]);

  assert.deepEqual(
    evaluateReleaseVersionPrGuard({
      changedPaths: ["Cargo.toml", "Cargo.lock", "app/src/lib.rs"],
      baseManifestText: baseManifest,
      headManifestText: baseManifest.replace('serde = "1.0"', 'serde = "1.0.1"'),
      baseLockText: baseLock,
      headLockText: baseLock.replace('version = "1.0.0"\nsource =', 'version = "1.0.1"\nsource ='),
      baseObservationSchemaText: baseSchema,
      headObservationSchemaText: baseSchema,
      workspaceMemberNames,
      inheritingMemberNames,
    }),
    { ok: true, kind: "no_version_change" },
  );

  assert.deepEqual(
    evaluateReleaseVersionPrGuard({
      changedPaths: RELEASE_VERSION_FILES,
      baseManifestText: baseManifest,
      headManifestText: baseManifest.replace('version = "1.0.0"', 'version = "1.0.1"'),
      baseLockText: baseLock,
      headLockText: baseLock
        .replace('name = "app"\nversion = "1.0.0"', 'name = "app"\nversion = "1.0.1"')
        .replace('name = "library"\nversion = "1.0.0"', 'name = "library"\nversion = "1.0.1"'),
      baseObservationSchemaText: baseSchema,
      headObservationSchemaText: baseSchema.replace(
        '"x-router-version":"1.0.0"',
        '"x-router-version":"1.0.1"',
      ),
      workspaceMemberNames,
      inheritingMemberNames,
    }),
    { ok: true, kind: "pure_release_cut", baseVersion: "1.0.0", headVersion: "1.0.1" },
  );
});

test("pure guard evaluator rejects mixed, partial, downgraded, or inconsistent bumps with hint", (): void => {
  const workspaceMemberNames = new Set(["app", "library", "sqlx-durable-object"]);
  const inheritingMemberNames = new Set(["app", "library"]);
  const bumpedManifest = baseManifest.replace('version = "1.0.0"', 'version = "1.0.1"');
  const bumpedLock = baseLock
    .replace('name = "app"\nversion = "1.0.0"', 'name = "app"\nversion = "1.0.1"')
    .replace('name = "library"\nversion = "1.0.0"', 'name = "library"\nversion = "1.0.1"');
  const bumpedSchema = baseSchema.replace(
    '"x-router-version":"1.0.0"',
    '"x-router-version":"1.0.1"',
  );

  const mixedFiles = evaluateReleaseVersionPrGuard({
    changedPaths: [...RELEASE_VERSION_FILES, "app/src/lib.rs"],
    baseManifestText: baseManifest,
    headManifestText: bumpedManifest,
    baseLockText: baseLock,
    headLockText: bumpedLock,
    baseObservationSchemaText: baseSchema,
    headObservationSchemaText: bumpedSchema,
    workspaceMemberNames,
    inheritingMemberNames,
  });
  assert.equal(mixedFiles.ok, false);
  if (!mixedFiles.ok) {
    assert.match(mixedFiles.reason, /app\/src\/lib\.rs/u);
    assert.equal(mixedFiles.hint, RELEASE_VERSION_PR_HINT);
  }

  const headError = evaluateReleaseVersionPrGuard({
    changedPaths: RELEASE_VERSION_FILES,
    baseManifestText: baseManifest,
    headManifestText: bumpedManifest,
    baseLockText: baseLock,
    headLockText: bumpedLock,
    baseObservationSchemaText: baseSchema,
    headObservationSchemaText: bumpedSchema,
    workspaceMemberNames,
    inheritingMemberNames,
    headConsistencyError: "Missing local Cargo.lock packages: library",
  });
  assert.equal(headError.ok, false);
  if (!headError.ok) {
    assert.match(headError.reason, /consistency check/u);
    assert.equal(headError.hint, RELEASE_VERSION_PR_HINT);
  }
});

test("CLI guard passes on ordinary feature PRs (including dependency edits and new inheriting crates)", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "-c", "feature/ordinary");
  repo.write("app/src/lib.rs", "pub fn ok() -> bool { false }\n");
  repo.write("Cargo.toml", baseManifest.replace('serde = "1.0"', 'serde = "1.0.1"'));
  repo.write(
    "Cargo.lock",
    baseLock.replace('version = "1.0.0"\nsource =', 'version = "1.0.1"\nsource ='),
  );
  const headSha = repo.commitAll("ordinary feature");
  const result = repo.runGuard(repo.baseSha, headSha);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /passed/u);
});

test("CLI guard passes on a pure 3-file release-cut PR created by set-release-version.ts", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "-c", "release/v1.0.1");
  repo.runBumper("1.0.1");
  const headSha = repo.commitAll("cut v1.0.1");
  const result = repo.runGuard(repo.baseSha, headSha);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /verified pure release cut 1\.0\.0 -> 1\.0\.1/u);
});

test("CLI guard fails on mixed feature + version PRs (Rust, TS, or doc extra file)", (t): void => {
  for (const [label, extraPath, content] of [
    ["rust", "app/src/lib.rs", "pub fn ok() -> bool { false }\n"],
    ["ts", "verification/tooling/example.ts", "export const ok = true;\n"],
    ["doc", "README.md", "# Release note\n"],
  ] as const) {
    const repo = createTempRepo(t);
    repo.git("switch", "-c", `mixed/${label}`);
    repo.runBumper("1.0.1");
    repo.write(extraPath, content);
    const headSha = repo.commitAll(`mixed ${label}`);
    const result = repo.runGuard(repo.baseSha, headSha);
    assert.equal(result.status, 1, label);
    assert.match(result.stderr, new RegExp(extraPath.replaceAll(".", "\\."), "u"), label);
    assert.match(result.stderr, /release:version -- <version>/u, label);
  }
});

test("CLI guard fails on mixed Cargo.toml edit (dependency + version bump)", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "-c", "mixed/manifest");
  repo.runBumper("1.0.1");
  const bumpedManifest = readFileSync(join(repo.root, "Cargo.toml"), "utf8");
  repo.write("Cargo.toml", bumpedManifest.replace('serde = "1.0"', 'serde = "1.0.2"'));
  const headSha = repo.commitAll("mixed Cargo.toml");
  const result = repo.runGuard(repo.baseSha, headSha);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Root Cargo\.toml contains non-version edits/u);
  assert.match(result.stderr, /release:version -- <version>/u);
});

test("CLI guard fails on mixed provider_observation.schema.json edit (body + version bump)", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "-c", "mixed/schema");
  repo.runBumper("1.0.1");
  const bumpedSchema = readFileSync(join(repo.root, PROVIDER_OBSERVATION_SCHEMA_PATH), "utf8");
  repo.write(
    PROVIDER_OBSERVATION_SCHEMA_PATH,
    bumpedSchema.replace('"type":"object"', '"type":"string"'),
  );
  const headSha = repo.commitAll("mixed schema");
  const result = repo.runGuard(repo.baseSha, headSha);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /provider_observation\.schema\.json contains structural/u);
});

test("CLI guard fails on partial bump (missing schema, missing lock member, or downgrade)", (t): void => {
  // Missing schema snapshot update.
  {
    const repo = createTempRepo(t);
    repo.git("switch", "-c", "partial/missing-schema");
    repo.runBumper("1.0.1");
    repo.write(PROVIDER_OBSERVATION_SCHEMA_PATH, baseSchema);
    const headSha = repo.commitAll("missing schema");
    const result = repo.runGuard(repo.baseSha, headSha);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /missing required release file/u);
  }

  // Missing inheriting member update in Cargo.lock.
  {
    const repo = createTempRepo(t);
    repo.git("switch", "-c", "partial/missing-member");
    repo.runBumper("1.0.1");
    const bumpedLock = readFileSync(join(repo.root, "Cargo.lock"), "utf8");
    repo.write(
      "Cargo.lock",
      bumpedLock.replace(
        'name = "library"\nversion = "1.0.1"',
        'name = "library"\nversion = "1.0.0"',
      ),
    );
    const headSha = repo.commitAll("missing lock member");
    const result = repo.runGuard(repo.baseSha, headSha);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Cargo\.lock inheriting workspace member versions/u);
  }

  // Downgraded workspace version.
  {
    const repo = createTempRepo(t);
    repo.git("switch", "-c", "partial/downgrade");
    repo.write("Cargo.toml", baseManifest.replace('version = "1.0.0"', 'version = "0.9.9"'));
    repo.write(
      "Cargo.lock",
      baseLock
        .replace('name = "app"\nversion = "1.0.0"', 'name = "app"\nversion = "0.9.9"')
        .replace('name = "library"\nversion = "1.0.0"', 'name = "library"\nversion = "0.9.9"'),
    );
    repo.write(
      PROVIDER_OBSERVATION_SCHEMA_PATH,
      baseSchema.replace('"x-router-version":"1.0.0"', '"x-router-version":"0.9.9"'),
    );
    const headSha = repo.commitAll("downgrade");
    const result = repo.runGuard(repo.baseSha, headSha);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /strictly increase/u);
  }
});

test("CLI guard skips on merge_group and handles main advancing with a release cut after branch fork", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "-c", "feature/behind-main");
  repo.write("Cargo.toml", baseManifest.replace('serde = "1.0"', 'serde = "1.0.3"'));
  const featureHead = repo.commitAll("feature Cargo.toml edit");

  // Main advances with a release cut after the feature branch forked.
  repo.git("switch", "main");
  repo.runBumper("1.0.1");
  const newMain = repo.commitAll("main cut v1.0.1");

  // Comparing feature branch against newer main via merge-base must NOT falsely flag a downgrade.
  const featureResult = repo.runGuard(newMain, featureHead, "pull_request");
  assert.equal(featureResult.status, 0, featureResult.stderr);

  // merge_group event is skipped cleanly even on a mixed commit.
  repo.git("switch", "-c", "mq/batched");
  repo.write("app/src/lib.rs", "pub fn ok() -> bool { false }\n");
  const batchedHead = repo.commitAll("batched merge group");
  const mqResult = repo.runGuard(repo.baseSha, batchedHead, "merge_group");
  assert.equal(mqResult.status, 0, mqResult.stderr);
  assert.match(mqResult.stdout, /skipped on merge_group/u);
});

test("stale base.sha on 2-parent merge commit passes ordinary feature PR and plans version_only for pure release cut", (t): void => {
  // Case 1: main advances via a release cut after base.sha; feature PR merges onto new main.
  {
    const repo = createTempRepo(t);
    const staleBase = repo.baseSha;
    repo.git("switch", "--quiet", "-c", "feature/crate-only");
    repo.write("app/src/lib.rs", "pub fn ok() -> bool { false }\n");
    repo.commitAll("feature change");

    repo.git("switch", "--quiet", "main");
    repo.runBumper("1.0.1");
    repo.commitAll("main release cut v1.0.1");

    repo.git("merge", "--no-ff", "-m", "synthetic PR merge", "feature/crate-only");
    const mergeHead = repo.git("rev-parse", "HEAD");

    const guard = repo.runGuard(staleBase, mergeHead, "pull_request");
    assert.equal(guard.status, 0, guard.stderr);
    assert.match(guard.stdout, /no workspace release version change/u);

    const outputPath = join(repo.root, "precheck.out");
    writeFileSync(outputPath, "");
    const precheck = spawnSync(process.execPath, [plannerScript, "--precheck"], {
      cwd: repo.root,
      env: {
        ...process.env,
        CI_EVENT_NAME: "pull_request",
        CI_DIFF_BASE: staleBase,
        CI_DIFF_HEAD: mergeHead,
        GITHUB_OUTPUT: outputPath,
      },
      encoding: "utf8",
    });
    assert.equal(precheck.status, 0, precheck.stderr);
    const parsed = z
      .object({ changedPaths: z.array(z.string()) })
      .parse(JSON.parse(precheck.stdout));
    assert.deepEqual(parsed.changedPaths, ["app/src/lib.rs"]);
  }

  // Case 2: main advances with a Cargo.toml dependency edit after base.sha; pure release-cut PR merges onto new main.
  {
    const repo = createTempRepo(t);
    const staleBase = repo.baseSha;
    repo.git("switch", "--quiet", "-c", "release/v1.0.1");
    repo.runBumper("1.0.1");
    repo.commitAll("pure release cut v1.0.1");

    repo.git("switch", "--quiet", "main");
    repo.write("app/src/lib.rs", "pub fn ok() -> bool { false }\n");
    repo.write("Cargo.toml", baseManifest.replace('serde = "1.0"', 'serde = "1.0.9"'));
    repo.commitAll("main feature commit with workspace dependency update");

    repo.git("merge", "--no-ff", "-m", "synthetic release PR merge", "release/v1.0.1");
    const mergeHead = repo.git("rev-parse", "HEAD");

    const guard = repo.runGuard(staleBase, mergeHead, "pull_request");
    assert.equal(guard.status, 0, guard.stderr);
    assert.match(guard.stdout, /verified pure release cut 1\.0\.0 -> 1\.0\.1/u);

    const outputPath = join(repo.root, "plan.out");
    writeFileSync(outputPath, "");
    const planRun = spawnSync(process.execPath, [plannerScript, "--plan"], {
      cwd: repo.root,
      env: {
        ...process.env,
        CI_EVENT_NAME: "pull_request",
        CI_DIFF_BASE: staleBase,
        CI_DIFF_HEAD: mergeHead,
        GITHUB_OUTPUT: outputPath,
      },
      encoding: "utf8",
    });
    assert.equal(planRun.status, 0, planRun.stderr);
    assert.match(readFileSync(outputPath, "utf8"), /^mode=version_only$/mu);
  }
});

test("CLI guard allows migrating an explicit-version crate to version.workspace = true without a release bump", (t): void => {
  const repo = createTempRepo(t);
  repo.git("switch", "--quiet", "-c", "feature/inherit-workspace-version");
  repo.write(
    "fixed/Cargo.toml",
    '[package]\nname = "sqlx-durable-object"\nversion.workspace = true\n',
  );
  repo.write(
    "Cargo.lock",
    baseLock.replace(
      'name = "sqlx-durable-object"\nversion = "0.2.0"',
      'name = "sqlx-durable-object"\nversion = "1.0.0"',
    ),
  );
  const headSha = repo.commitAll("migrate fixed crate to workspace version");
  const result = repo.runGuard(repo.baseSha, headSha, "pull_request");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /no workspace release version change/u);
});

test("CLI guard rejects a version bump in any single release file alone", (t): void => {
  const cases = [
    [
      "Cargo.toml only",
      "Cargo.toml",
      baseManifest.replace('version = "1.0.0"', 'version = "1.0.1"'),
    ],
    [
      "provider_observation.schema.json only",
      PROVIDER_OBSERVATION_SCHEMA_PATH,
      baseSchema.replace('"x-router-version":"1.0.0"', '"x-router-version":"1.0.1"'),
    ],
    [
      "Cargo.lock inheriting member only",
      "Cargo.lock",
      baseLock.replace('name = "app"\nversion = "1.0.0"', 'name = "app"\nversion = "1.0.1"'),
    ],
  ] as const;

  for (const [label, relPath, nextContent] of cases) {
    const repo = createTempRepo(t);
    repo.git("switch", "--quiet", "-c", "single-file-bump");
    repo.write(relPath, nextContent);
    const headSha = repo.commitAll(label);
    const result = repo.runGuard(repo.baseSha, headSha, "pull_request");
    assert.equal(result.status, 1, label);
    assert.match(result.stderr, /missing required release file/u, label);
    assert.match(result.stderr, /release:version -- <version>/u, label);
  }
});

test("planner CLI selects needs_cargo=true and mode=version_only on merge_group for a pure release cut", (t): void => {
  const repo = createTempRepo(t);
  repo.runBumper("1.0.1");
  const headSha = repo.commitAll("pure release cut v1.0.1");

  const precheckOutput = join(repo.root, "mg-precheck.out");
  writeFileSync(precheckOutput, "");
  const precheck = spawnSync(process.execPath, [plannerScript, "--precheck"], {
    cwd: repo.root,
    env: {
      ...process.env,
      CI_EVENT_NAME: "merge_group",
      CI_DIFF_BASE: repo.baseSha,
      CI_DIFF_HEAD: headSha,
      GITHUB_OUTPUT: precheckOutput,
    },
    encoding: "utf8",
  });
  assert.equal(precheck.status, 0, precheck.stderr);
  assert.match(readFileSync(precheckOutput, "utf8"), /^needs_cargo=true$/mu);

  const planOutput = join(repo.root, "mg-plan.out");
  writeFileSync(planOutput, "");
  const planRun = spawnSync(process.execPath, [plannerScript, "--plan"], {
    cwd: repo.root,
    env: {
      ...process.env,
      CI_EVENT_NAME: "merge_group",
      CI_DIFF_BASE: repo.baseSha,
      CI_DIFF_HEAD: headSha,
      GITHUB_OUTPUT: planOutput,
    },
    encoding: "utf8",
  });
  assert.equal(planRun.status, 0, planRun.stderr);
  const outputText = readFileSync(planOutput, "utf8");
  assert.match(outputText, /^mode=version_only$/mu);
  assert.match(outputText, /^run_rust=false$/mu);
  assert.match(outputText, /^run_ts=false$/mu);
  assert.match(outputText, /^run_tests=false$/mu);
});

test("isVerifiedPureReleaseVersionBump rejects wrong lock head/base versions and empty inheriting sets", (): void => {
  const baseInput = {
    changedPaths: RELEASE_VERSION_FILES,
    workspaceManifest: {
      kind: "version_only",
      baseVersion: "1.0.0",
      headVersion: "1.0.1",
    } as const,
    observationSchema: {
      kind: "version_only",
      baseVersion: "1.0.0",
      headVersion: "1.0.1",
    } as const,
    inheritingMemberNames: new Set(["app"]),
  };

  assert.equal(
    isVerifiedPureReleaseVersionBump({
      ...baseInput,
      lockfile: {
        kind: "local_versions_only",
        changedMemberVersions: new Map([["app", "1.0.2"]]),
        changedMemberBaseVersions: new Map([["app", "1.0.0"]]),
      },
    }),
    false,
  );
  assert.equal(
    isVerifiedPureReleaseVersionBump({
      ...baseInput,
      lockfile: {
        kind: "local_versions_only",
        changedMemberVersions: new Map([["app", "1.0.1"]]),
        changedMemberBaseVersions: new Map([["app", "0.9.0"]]),
      },
    }),
    false,
  );
  assert.equal(
    isVerifiedPureReleaseVersionBump({
      ...baseInput,
      inheritingMemberNames: new Set(),
      lockfile: {
        kind: "local_versions_only",
        changedMemberVersions: new Map(),
        changedMemberBaseVersions: new Map(),
      },
    }),
    false,
  );
});
