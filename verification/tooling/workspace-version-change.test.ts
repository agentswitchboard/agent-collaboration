import assert from "node:assert/strict";
import { test } from "node:test";
import {
  classifyLockfileChange,
  classifyWorkspaceManifestChange,
  memberInheritsWorkspaceVersion,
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
