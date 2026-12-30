import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import {
  compareSemver,
  isForbiddenHotfixPath,
  parseStrictSemver,
  ReleaseRefError,
  verifyReleaseRef,
} from "./validate-release-ref.ts";

const forbidden = [
  "migrations/a.sql",
  "db/legacy-migrations/x.sql",
  "migrations.rs",
  "crates/foo/src/migrations.rs",
  "crates/foo/src/custom_migrations.rs",
  "xobject_migrations.rs",
  "src/object_migrations.rs",
  "crates/collaboration-central-cloudflare/cloudflare.config.ts",
  "crates/collaboration-central-cloudflare/cloudflare-link.config.ts",
  "crates/fleet-storage-schema/src/workspace_migrations.rs",
  "crates/codex-router-state/src/account_migrations.rs",
  "crates/codex-router-state/src/sqlite/sync_migrations.rs",
  "crates/collaboration-central-cloudflare/src/driver_scenarios/schema.sql",
  "wrangler.toml",
  "worker/wrangler.dev.json",
  "wrangler.jsonc",
  "wrangler.ts",
  "wrangler.config.js",
  "wrangler.mjs",
  ".github/workflows/test.yml",
  "verification/tooling/x",
  "verification/release/x",
  "scripts/tooling/x",
];

test("strict versions compare components numerically", (): void => {
  assert.deepEqual(parseStrictSemver("0.10.2"), [0, 10, 2]);
  for (const bad of [
    "1",
    "0.1",
    "1.02.3",
    "01.0.0",
    "1.0.00",
    "1.2.3-beta",
    "1.0.0+build",
    "v1.0.0",
    "1.2.3\n",
    "9007199254740993.0.0",
  ])
    assert.throws(() => parseStrictSemver(bad), ReleaseRefError);
  assert.equal(compareSemver([1, 10, 0], [1, 9, 99]), 1);
  assert.equal(compareSemver([0, 10, 0], [1, 0, 0]), -1);
  assert.equal(compareSemver([1, 0, 1], [1, 0, 1]), 0);
});

test("Class-2 paths and release infrastructure are distinguished from similar names", (): void => {
  for (const path of forbidden) assert.ok(isForbiddenHotfixPath(path), path);
  for (const path of [
    "Cargo.lock",
    "src/fix.rs",
    "crates/foo/src/migrations_helper.rs",
    "not-migrations/a",
    "notmigrations.rs",
    "cloudflare.ts",
    "src/test_schema.sql",
    "wrangler.md",
    "verification/tooling2/x",
  ])
    assert.equal(isForbiddenHotfixPath(path), undefined, path);
});

function history(t: TestContext) {
  const repositoryRoot = mkdtempSync(join(tmpdir(), "release-ref-"));
  t.after(() => rmSync(repositoryRoot, { recursive: true, force: true }));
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
      { cwd: repositoryRoot, encoding: "utf8" },
    ).trim();
  }
  function commit(paths: string[], tag: string): string {
    for (const path of paths) {
      mkdirSync(dirname(join(repositoryRoot, path)), { recursive: true });
      writeFileSync(join(repositoryRoot, path), tag);
    }
    git("add", "--all");
    git("commit", "--quiet", "--allow-empty", "-m", tag);
    git("tag", tag);
    return git("rev-parse", "HEAD");
  }
  git("init", "--quiet", "-b", "main");
  const baseTag = "v1.2.9";
  const baseCommit = commit(["base"], baseTag);
  git("update-ref", "refs/remotes/origin/main", baseCommit);
  git("switch", "--quiet", "-c", "patch");
  const options = {
    repositoryRoot,
    tag: "v1.2.10",
    baseTag,
    releaseKind: "hotfix" as const,
    requireHeadMatch: true,
  };
  return { git, commit, baseCommit, options };
}

test("normal publication requires a real main tag, matching checkout and main dispatch", (t): void => {
  const { git, options, baseCommit, commit } = history(t);
  const normal = { ...options, releaseKind: "normal" as const, baseTag: "", tag: options.baseTag };
  assert.deepEqual(verifyReleaseRef(normal), {
    version: "1.2.9",
    sourceCommit: baseCommit,
    releaseKind: "normal",
  });
  for (const tag of ["", "1.2.9", "v01.2.9"])
    assert.throws(() => verifyReleaseRef({ ...normal, tag }), ReleaseRefError);
  assert.throws(
    () => verifyReleaseRef({ ...normal, baseTag: "v1.2.8", dryRun: true }),
    /only valid/u,
  );
  assert.throws(() => verifyReleaseRef({ ...normal, githubRef: "refs/heads/topic" }), /from main/u);
  git("branch", "v1.3.0");
  assert.throws(
    () => verifyReleaseRef({ ...normal, tag: "v1.3.0", requireHeadMatch: false }),
    /rev-parse/u,
  );
  const sourceCommit = commit(["fix"], options.tag);
  assert.throws(() => verifyReleaseRef(normal), /HEAD/u);
  assert.throws(() => verifyReleaseRef({ ...normal, tag: options.tag }), /not on origin\/main/u);
  assert.deepEqual(verifyReleaseRef({ ...normal, dryRun: true, tag: "" }), {
    releaseKind: "normal",
    version: "",
    sourceCommit,
  });
});

test("normal dry runs validate every explicit tag against HEAD and origin/main", (t): void => {
  const { options, baseCommit, commit } = history(t);
  const dryRun = {
    ...options,
    releaseKind: "normal" as const,
    dryRun: true,
    baseTag: "",
    tag: options.baseTag,
  };
  assert.deepEqual(verifyReleaseRef(dryRun), {
    releaseKind: "normal",
    version: "1.2.9",
    sourceCommit: baseCommit,
  });
  const sourceCommit = commit(["fix"], options.tag);
  for (const tag of ["", "  "]) {
    assert.deepEqual(verifyReleaseRef({ ...dryRun, tag, githubRef: "refs/heads/patch" }), {
      releaseKind: "normal",
      version: "",
      sourceCommit,
    });
  }
  assert.throws(() => verifyReleaseRef({ ...dryRun, tag: options.tag }), /not on origin\/main/u);
  assert.throws(() => verifyReleaseRef(dryRun), /HEAD/u);
  for (const tag of ["patch", sourceCommit, "v01.2.9"])
    assert.throws(() => verifyReleaseRef({ ...dryRun, tag }), /major\.minor\.patch|must be v/u);
});

test("hotfix must exceed every other strict release tag, including newer main releases", (t): void => {
  const { options, git, commit, baseCommit } = history(t);
  git("tag", "v1.2.11", baseCommit);
  commit(["fix"], options.tag);
  for (const dryRun of [true, false])
    assert.throws(() => verifyReleaseRef({ ...options, dryRun }), /strictly newer than v1\.2\.11/u);
});

test("hotfix validates off-main source and base even in dry runs and via a standalone CLI", (t): void => {
  const { options, baseCommit, commit, git } = history(t);
  git("tag", "v2.0.0-rc");
  git("tag", "v02.0.0");
  const sourceCommit = commit(["src/fix.rs"], options.tag);
  const expected = {
    releaseKind: "hotfix",
    version: "1.2.10",
    sourceCommit,
    baseCommit,
    baseTag: options.baseTag,
  };
  for (const dryRun of [false, true])
    assert.deepEqual(verifyReleaseRef({ ...options, dryRun }), expected);
  assert.throws(
    () => verifyReleaseRef({ ...options, githubRef: "refs/heads/patch" }),
    /from main/u,
  );
  const cli = join(options.repositoryRoot, "validate-release-ref.ts");
  copyFileSync(join(import.meta.dirname, "validate-release-ref.ts"), cli);
  for (const kind of ["hotfix", "invalid"]) {
    const result = spawnSync(
      process.execPath,
      [
        cli,
        "--repo",
        options.repositoryRoot,
        "--tag",
        options.tag,
        "--release-kind",
        kind,
        "--base-tag",
        options.baseTag,
        "--github-ref",
        "refs/heads/main",
        "--require-head-match",
        "--dry-run",
      ],
      { encoding: "utf8" },
    );
    if (kind === "hotfix") {
      assert.equal(result.status, 0, result.stderr);
      assert.deepEqual(JSON.parse(result.stdout), expected);
    } else {
      assert.equal(result.status, 1);
      assert.match(result.stderr, /release_kind/u);
      assert.equal(result.stdout, "");
    }
  }
});

test("hotfix refuses missing, non-increasing and same-commit releases", (t): void => {
  const { options, git } = history(t);
  for (const baseTag of ["", "1.2.9", "v1.02.9"])
    assert.throws(() => verifyReleaseRef({ ...options, baseTag, dryRun: true }), ReleaseRefError);
  for (const tag of ["v1.2.8", options.baseTag])
    assert.throws(() => verifyReleaseRef({ ...options, tag }), /strictly newer/u);
  git("tag", options.tag);
  assert.throws(() => verifyReleaseRef(options), /strict descendant/u);
});

test("a newer hotfix cannot reuse the base tree, an off-main base or an unrelated history", (t): void => {
  const { options, commit, git } = history(t);
  commit([], options.tag);
  assert.throws(() => verifyReleaseRef(options), /Empty/u);
  assert.throws(
    () => verifyReleaseRef({ ...options, baseTag: options.tag, tag: "v1.2.12" }),
    /not on origin\/main/u,
  );
  git("switch", "--quiet", "--orphan", "unrelated");
  commit(["other"], "v1.3.0");
  assert.throws(() => verifyReleaseRef({ ...options, tag: "v1.3.0" }), /descend from/u);
  git("switch", "--quiet", "patch");
  assert.throws(() => verifyReleaseRef({ ...options, tag: "v1.3.0", dryRun: true }), /HEAD/u);
});

test("one diff reports every forbidden path and reason even during hotfix dry runs", (t): void => {
  const { options, commit } = history(t);
  commit([...forbidden, "src/allowed file.rs"], options.tag);
  for (const dryRun of [false, true]) {
    assert.throws(
      () => verifyReleaseRef({ ...options, dryRun }),
      (error: unknown) => {
        assert.ok(error instanceof ReleaseRefError);
        for (const path of forbidden)
          assert.ok(
            error.message.includes(`"${path}": ${isForbiddenHotfixPath(path)}`),
            error.message,
          );
        return true;
      },
    );
  }
});

test("git errors and absent exact tag evidence fail closed", (): void => {
  for (const failure of ["diff", "tag"]) {
    assert.throws(
      () =>
        verifyReleaseRef(
          {
            repositoryRoot: ".",
            releaseKind: "hotfix",
            baseTag: "v1.0.0",
            tag: "v1.0.1",
            requireHeadMatch: true,
          },
          (args) => {
            if (args[0] === failure)
              return { status: failure === "diff" ? 1 : 0, stdout: "", stderr: "no diff" };
            const stdout =
              args[0] === "tag" ? "v1.0.1" : args[1]?.includes("v1.0.0") ? "base" : "source";
            return { status: 0, stdout, stderr: "" };
          },
        ),
      failure === "diff" ? /no diff/u : /not exact/u,
    );
  }
});
