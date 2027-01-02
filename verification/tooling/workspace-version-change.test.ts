import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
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

const registry = 'source = "registry+https://github.com/rust-lang/crates.io-index"';

function manifest(version: string, serde = "1.0"): string {
  return `[workspace.package]\nversion = "${version}"\n[workspace.dependencies]\nserde = "${serde}"\n`;
}

function lock(
  options: {
    readonly lockVersion?: number;
    readonly cliVersion?: string;
    readonly serdeVersion?: string;
    readonly tail?: string;
  } = {},
): string {
  return [
    `version = ${options.lockVersion ?? 4}`,
    "",
    "[[package]]",
    'name = "codex-router-cli"',
    `version = "${options.cliVersion ?? "0.1.181"}"`,
    'dependencies = ["serde"]',
    "",
    "[[package]]",
    'name = "serde"',
    `version = "${options.serdeVersion ?? "1.0.0"}"`,
    registry,
    options.tail ?? "",
  ].join("\n");
}

const members = new Set(["codex-router-cli"]);

test("root manifest: only a changed workspace package version is version-only", (): void => {
  assert.deepEqual(classifyWorkspaceManifestChange(manifest("0.1.181"), manifest("0.1.182")), {
    kind: "version_only",
    baseVersion: "0.1.181",
    headVersion: "0.1.182",
  });
  assert.deepEqual(classifyWorkspaceManifestChange(manifest("0.1.181"), manifest("0.1.181")), {
    kind: "unchanged",
  });
  assert.deepEqual(
    classifyWorkspaceManifestChange(manifest("0.1.181"), manifest("0.1.182", "1.0.1")),
    { kind: "other" },
  );
  assert.deepEqual(
    classifyWorkspaceManifestChange(manifest("0.1.181"), `${manifest("0.1.181")}[patch]\n`),
    { kind: "other" },
  );
  assert.deepEqual(classifyWorkspaceManifestChange(manifest("0.1.181"), "not = = toml"), {
    kind: "other",
  });
  assert.equal(
    memberInheritsWorkspaceVersion('[package]\nname = "a"\nversion.workspace = true\n'),
    true,
  );
  assert.equal(memberInheritsWorkspaceVersion('[package]\nname = "a"\nversion = "0.2.0"\n'), false);
  assert.equal(
    memberInheritsWorkspaceVersion('[package]\nname = "a"\nversion.workspace = false\n'),
    false,
  );
  // TOML dates/times are compared by exact type and value, never collapsed as empty tables.
  assert.deepEqual(
    classifyWorkspaceManifestChange(
      `${manifest("0.1.181")}[workspace.metadata]\nvalidation_cutoff = 2026-12-01\n`,
      `${manifest("0.1.182")}[workspace.metadata]\nvalidation_cutoff = 2026-12-01\n`,
    ),
    { kind: "version_only", baseVersion: "0.1.181", headVersion: "0.1.182" },
  );
  for (const [baseMeta, headMeta] of [
    ["validation_cutoff = 2026-12-01", "validation_cutoff = 2026-12-02"],
    ["updated_at = 2026-12-01T10:00:00Z", "updated_at = 2026-12-01T11:00:00Z"],
    ["updated_at = 2026-12-01T10:00:00", "updated_at = 2026-12-01T10:00:00Z"],
    ["window = 09:00:00", "window = 10:00:00"],
    ["window = 09:00:00.123456", "window = 09:00:00.123457"],
    ['__proto__ = "alpha"', '__proto__ = "beta"'],
    ["weight = 1", "weight = 1.0"],
  ]) {
    assert.deepEqual(
      classifyWorkspaceManifestChange(
        `${manifest("0.1.181")}[workspace.metadata]\n${baseMeta}\n`,
        `${manifest("0.1.182")}[workspace.metadata]\n${headMeta}\n`,
      ),
      { kind: "other" },
      `${baseMeta} -> ${headMeta}`,
    );
  }
  // Sub-millisecond TOML timestamp diffs fail closed even when no version changed,
  // while identical literal "__proto__" metadata preserves valid version bumps.
  assert.deepEqual(
    classifyWorkspaceManifestChange(
      `${manifest("0.1.181")}[workspace.metadata]\nwindow = 09:00:00.123456\n`,
      `${manifest("0.1.181")}[workspace.metadata]\nwindow = 09:00:00.123457\n`,
    ),
    { kind: "other" },
  );
  assert.deepEqual(
    classifyWorkspaceManifestChange(
      `${manifest("0.1.181")}[workspace.metadata]\nweight = 1\n`,
      `${manifest("0.1.181")}[workspace.metadata]\nweight = 1.0\n`,
    ),
    { kind: "other" },
  );
  for (const unchangedNumeric of ["weight = 1", "weight = 1.0"]) {
    assert.deepEqual(
      classifyWorkspaceManifestChange(
        `${manifest("0.1.181")}[workspace.metadata]\n${unchangedNumeric}\n`,
        `${manifest("0.1.182")}[workspace.metadata]\n${unchangedNumeric}\n`,
      ),
      { kind: "version_only", baseVersion: "0.1.181", headVersion: "0.1.182" },
    );
  }
  assert.deepEqual(
    classifyWorkspaceManifestChange(
      `${manifest("0.1.181")}[workspace.metadata]\n__proto__ = "alpha"\n`,
      `${manifest("0.1.182")}[workspace.metadata]\n__proto__ = "alpha"\n`,
    ),
    { kind: "version_only", baseVersion: "0.1.181", headVersion: "0.1.182" },
  );
});

test("lockfile: only local workspace member versions may differ", (): void => {
  assert.deepEqual(classifyLockfileChange(lock(), lock({ cliVersion: "0.1.182" }), members), {
    kind: "local_versions_only",
    changedMemberVersions: new Map([["codex-router-cli", "0.1.182"]]),
    changedMemberBaseVersions: new Map([["codex-router-cli", "0.1.181"]]),
  });
  assert.deepEqual(classifyLockfileChange(lock(), lock(), members), { kind: "unchanged" });
});

test("lockfile: every non-member or document-level delta is other", (): void => {
  const bumped = { cliVersion: "0.1.182" } as const;
  const deltas: Readonly<Record<string, string>> = {
    "external package version": lock({ ...bumped, serdeVersion: "1.0.1" }),
    "lock format version": lock({ ...bumped, lockVersion: 3 }),
    "unused patch entry": lock({
      ...bumped,
      tail: '\n[[patch.unused]]\nname = "serde"\nversion = "1.0.2"\n',
    }),
    "metadata table": lock({ ...bumped, tail: '\n[metadata]\nchecksum = "abc"\n' }),
    "numeric type change in extension table": lock({
      ...bumped,
      tail: "\n[extension]\nweight = 1.0\n",
    }),
    "added package": lock({
      ...bumped,
      tail: `\n[[package]]\nname = "itoa"\nversion = "1.0.0"\n${registry}\n`,
    }),
    "unparseable document": "[[package]\n",
  };
  for (const [label, headLock] of Object.entries(deltas)) {
    assert.deepEqual(classifyLockfileChange(lock(), headLock, members), { kind: "other" }, label);
  }
  assert.deepEqual(
    classifyLockfileChange(
      lock({ tail: "\n[extension]\nweight = 1\n" }),
      lock({ tail: "\n[extension]\nweight = 1.0\n" }),
      members,
    ),
    { kind: "other" },
  );
  assert.deepEqual(
    classifyLockfileChange(
      lock({ tail: "\n[extension]\nweight = 1\n" }),
      lock({ tail: "\n[extension]\nweight = 1\n" }),
      members,
    ),
    { kind: "unchanged" },
  );
  // A registry package that shares a member's name is not a local member.
  const registryNamesake = lock().replace(
    'name = "codex-router-cli"\nversion = "0.1.181"',
    `name = "codex-router-cli"\nversion = "0.1.181"\n${registry}`,
  );
  assert.deepEqual(
    classifyLockfileChange(
      registryNamesake,
      registryNamesake.replace("0.1.181", "0.1.182"),
      members,
    ),
    { kind: "other" },
  );
});

function observationSchema(version: string, body = '"$defs":{"A":{"type":"object"}}'): string {
  return `{"$schema":"https://json-schema.org/draft/2020-12/schema","x-router-version":"${version}",\n${body}}\n`;
}

test("observation schema: only an exact single-field compact x-router-version bump is version_only", (): void => {
  assert.deepEqual(RELEASE_VERSION_FILES, [
    "Cargo.toml",
    "Cargo.lock",
    PROVIDER_OBSERVATION_SCHEMA_PATH,
  ]);
  assert.deepEqual(
    classifyObservationSchemaChange(observationSchema("0.1.296"), observationSchema("0.1.296")),
    { kind: "unchanged" },
  );
  assert.deepEqual(
    classifyObservationSchemaChange(observationSchema("0.1.296"), observationSchema("0.1.297")),
    { kind: "version_only", baseVersion: "0.1.296", headVersion: "0.1.297" },
  );

  // Schema body edit alongside version bump fails closed to other.
  assert.deepEqual(
    classifyObservationSchemaChange(
      observationSchema("0.1.296"),
      observationSchema("0.1.297", '"$defs":{"A":{"type":"string"}}'),
    ),
    { kind: "other" },
  );
  // Formatting or whitespace drift fails closed to other.
  assert.deepEqual(
    classifyObservationSchemaChange(
      observationSchema("0.1.296"),
      observationSchema("0.1.297").replace('"x-router-version":', '"x-router-version": '),
    ),
    { kind: "other" },
  );
  assert.deepEqual(
    classifyObservationSchemaChange(
      observationSchema("0.1.296"),
      `${observationSchema("0.1.297")}\n`,
    ),
    { kind: "other" },
  );
  // Missing or non-string x-router-version fails closed.
  assert.deepEqual(
    classifyObservationSchemaChange('{"title":"a"}\n', observationSchema("0.1.297")),
    { kind: "other" },
  );
  assert.deepEqual(
    classifyObservationSchemaChange(
      '{"x-router-version":123}\n',
      '{"x-router-version":"0.1.297"}\n',
    ),
    { kind: "other" },
  );
  // Duplicate occurrence of exact field string in base text fails closed.
  const duplicateRawBase =
    '{"x-router-version":"0.1.296","other":{"x-router-version":"0.1.296"}}\n';
  const duplicateRawHead =
    '{"x-router-version":"0.1.297","other":{"x-router-version":"0.1.296"}}\n';
  assert.deepEqual(classifyObservationSchemaChange(duplicateRawBase, duplicateRawHead), {
    kind: "other",
  });
  // Invalid JSON or non-object root fails closed.
  assert.deepEqual(classifyObservationSchemaChange("{invalid", observationSchema("0.1.297")), {
    kind: "other",
  });
  assert.deepEqual(classifyObservationSchemaChange("[]", observationSchema("0.1.297")), {
    kind: "other",
  });
  // Same-version diff (body or whitespace changed while version stayed equal) fails closed.
  assert.deepEqual(
    classifyObservationSchemaChange(
      observationSchema("0.1.296"),
      observationSchema("0.1.296", '"$defs":{"B":{"type":"object"}}'),
    ),
    { kind: "other" },
  );
});

test("release-version signal detectors catch mixed edits and ignore non-version edits", (): void => {
  assert.equal(didWorkspaceVersionChange(manifest("0.1.296"), manifest("0.1.296", "1.0.1")), false);
  assert.equal(didWorkspaceVersionChange(manifest("0.1.296"), manifest("0.1.297", "1.0.1")), true);

  assert.equal(
    didObservationSchemaVersionChange(
      observationSchema("0.1.296"),
      observationSchema("0.1.296", '"$defs":{"A":{"type":"string"}}'),
    ),
    false,
  );
  assert.equal(
    didObservationSchemaVersionChange(
      observationSchema("0.1.296"),
      observationSchema("0.1.297", '"$defs":{"A":{"type":"string"}}'),
    ),
    true,
  );

  assert.equal(
    didAnyInheritingLockVersionChange(lock(), lock({ serdeVersion: "1.0.1" }), members),
    false,
  );
  assert.equal(
    didAnyInheritingLockVersionChange(
      lock(),
      lock({ cliVersion: "0.1.182", serdeVersion: "1.0.1" }),
      members,
    ),
    true,
  );
  // Adding a brand-new inheriting workspace member at the current version is not a version bump.
  const addedMemberLock = lock({
    tail: '\n[[package]]\nname = "new-crate"\nversion = "0.1.181"\n',
  });
  assert.equal(
    didAnyInheritingLockVersionChange(
      lock(),
      addedMemberLock,
      new Set(["codex-router-cli", "new-crate"]),
    ),
    false,
  );
});

test("resolvePullRequestDiffBase uses first parent for 2-parent merge commits with stale base.sha", (t): void => {
  const root = mkdtempSync(join(tmpdir(), "pr-diff-base-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args: string[]): string =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        ...args,
      ],
      { cwd: root, encoding: "utf8" },
    ).trim();

  git("init", "--quiet", "-b", "main");
  writeFileSync(join(root, "base.txt"), "v1\n");
  git("add", "-A");
  git("commit", "-m", "v1");
  const staleBase = git("rev-parse", "HEAD");

  git("switch", "--quiet", "-c", "feature");
  writeFileSync(join(root, "feature.txt"), "feat\n");
  git("add", "-A");
  git("commit", "-m", "feature commit");
  const featureHead = git("rev-parse", "HEAD");

  // Single-parent up-to-date branch preserves base...head.
  assert.deepEqual(resolvePullRequestDiffBase(root, staleBase, featureHead), {
    effectiveBase: staleBase,
    diffRange: `${staleBase}...${featureHead}`,
  });

  // Advance main after feature forked.
  git("switch", "--quiet", "main");
  writeFileSync(join(root, "base.txt"), "v2\n");
  git("add", "-A");
  git("commit", "-m", "main advances");
  const currentMain = git("rev-parse", "HEAD");

  // Unmerged single-parent branch behind main resolves effectiveBase to merge-base.
  assert.deepEqual(resolvePullRequestDiffBase(root, currentMain, featureHead), {
    effectiveBase: staleBase,
    diffRange: `${currentMain}...${featureHead}`,
  });

  // Synthetic 2-parent GitHub merge commit (parent1 = currentMain, parent2 = featureHead)
  // with stale recorded base.sha resolves to currentMain..mergeHead.
  git("merge", "--no-ff", "-m", "merge feature", "feature");
  const mergeHead = git("rev-parse", "HEAD");
  assert.deepEqual(resolvePullRequestDiffBase(root, staleBase, mergeHead), {
    effectiveBase: currentMain,
    diffRange: `${currentMain}..${mergeHead}`,
  });
});
