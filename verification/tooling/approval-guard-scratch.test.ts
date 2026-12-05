import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { acquireRunLock, acquireRunLocks, isProcessAlive } from "./approval-guard-run-lock.ts";
import {
  buildLockName,
  parsePorcelainStatus,
  prepareScratch,
  scratchOwnerMarkerName,
  scratchTargetDirectory,
  verifyScratchUnchanged,
} from "./approval-guard-scratch.ts";
import {
  guardedSource,
  temporaryDirectory,
  witnessedRemoval,
} from "./approval-guard-test-fixtures.ts";
import type { CommandRunner } from "./process-command.ts";
import { runProcess } from "./process-command.ts";
import {
  cargoEnvironment,
  runGuards,
  runLockPaths,
  type GuardRunOptions,
} from "./verify-approval-guards.ts";

/**
 * The scratch checkout, its build directory and the locks a guard witness run holds on
 * both: what a run may build in, and how two runs are kept from sharing either.
 */

test("the scratch build always names its checked directory and never inherits the C compilers", () => {
  // Arrange
  const live = { CARGO_TARGET_DIR: "/live/target", CC: "cc", CXX: "c++", PATH: "/bin" };

  // Act
  const env = cargoEnvironment(live, "/scratch/target");

  // Assert
  assert.equal(env.CARGO_TARGET_DIR, "/scratch/target");
  assert.equal(env.CC, undefined);
  assert.equal(env.CXX, undefined);
  assert.equal(env.PATH, "/bin");
});

test("a build directory that is, holds or sits beside the live target is refused", (context) => {
  // Arrange
  const repository = temporaryDirectory(context, "guard-witness-repo-");
  const scratchRoot = join(repository, "target/guard-witness");
  const elsewhere = temporaryDirectory(context, "guard-witness-build-");
  const target = (requested?: string) => scratchTargetDirectory(repository, scratchRoot, requested);

  // Act
  const defaultTarget = target();
  const outside = target(elsewhere);

  // Assert: the returned directories are canonical (the temporary directory may be a symlink).
  assert.equal(defaultTarget, join(realpathSync(repository), "target/guard-witness/target"));
  assert.equal(outside, realpathSync(elsewhere));
  assert.throws(() => target(join(scratchRoot, "worktree/target")), /inside the scratch worktree/);
  assert.throws(() => target(join(repository, "target")), /is or contains the live/);
  assert.throws(() => target(repository), /is or contains the live/);
  assert.throws(() => target(join(repository, "target/debug")), /inside the live .*debug/);
  assert.throws(() => target(join(repository, "target/debug/deps")), /inside the live .*debug/);
  assert.throws(() => target(join(repository, "target/other")), /outside the scratch root/);
  assert.throws(() => target(scratchRoot), /outside the scratch root/);
});

test("Sol probe: one root's default build directory named by another root shares its lock or is refused", (context) => {
  // Arrange: run A's scratch root keeps its default build directory; run B names that
  // directory from its own scratch root through a symlink, before A has ever run.
  const repository = temporaryDirectory(context, "guard-witness-repo-");
  const rootA = temporaryDirectory(context, "guard-witness-a-");
  const rootB = temporaryDirectory(context, "guard-witness-b-");
  const targetA = scratchTargetDirectory(repository, rootA, undefined);
  mkdirSync(targetA, { recursive: true });
  const alias = join(temporaryDirectory(context, "guard-witness-alias-"), "build");
  symlinkSync(targetA, alias);
  const targetB = scratchTargetDirectory(repository, rootB, alias);
  const options = { pid: process.pid, now: () => new Date(0), isProcessAlive };

  // Act
  const locksA = runLockPaths(rootA, targetA);
  const locksB = runLockPaths(rootB, targetB);
  const releaseA = acquireRunLocks(locksA, options);
  const concurrentB = () => acquireRunLocks(locksB, { ...options, pid: process.pid + 1 });

  // Assert
  assert.equal(targetA, join(realpathSync(rootA), "target"));
  assert.equal(targetB, targetA);
  const buildLock = join(realpathSync(targetA), buildLockName);
  assert.ok(locksA.includes(buildLock), `${locksA}`);
  assert.ok(locksB.includes(buildLock), `${locksB}`);
  assert.throws(concurrentB, /another guard witness run \(pid/);
  assert.equal(existsSync(join(realpathSync(rootB), "run.lock")), false);
  assert.throws(
    () => scratchTargetDirectory(repository, rootB, targetA),
    /inside another guard witness scratch root or worktree .*guard-witness-a-/,
  );
  releaseA();
  assert.equal(existsSync(buildLock), false);
});

/** A manifest file naming one witnessed guard, for runs that must refuse before testing. */
function oneGuardRun(
  context: TestContext,
  overrides: (repository: string) => Partial<GuardRunOptions> = () => ({}),
) {
  const repository = temporaryDirectory(context, "guard-witness-repo-");
  const manifestPath = join(repository, "manifest.json");
  writeFileSync(
    manifestPath,
    JSON.stringify({
      guardMap: "m",
      guards: [{ id: "G01", title: "x", removals: [witnessedRemoval()] }],
    }),
  );
  const calls: (readonly string[])[] = [];
  const runner: CommandRunner = (command) => {
    calls.push(command);
    throw new Error(`unexpected command ${command.join(" ")}`);
  };
  const options: GuardRunOptions = {
    mode: "run",
    selection: { kind: "ids", ids: ["G01"] },
    receiptPath: undefined,
    scratchRoot: undefined,
    targetDirectory: undefined,
    manifestPath,
    discoverFilter: undefined,
    host: "native",
    ...overrides(repository),
  };
  const run = () => runGuards(options, repository, runner, () => new Date(0));
  return { repository, calls, run };
}

test("a run refuses an overlapping build directory before touching any checkout or lock", (context) => {
  // Arrange
  const liveTarget = oneGuardRun(context, (repository) => ({
    targetDirectory: join(repository, "target"),
  }));
  const liveDebug = oneGuardRun(context, (repository) => ({
    targetDirectory: join(repository, "target/debug"),
  }));

  // Act
  assert.throws(liveTarget.run, /refusing build directory .*: it is or contains the live/);
  assert.throws(liveDebug.run, /refusing build directory .*: it is inside the live .*debug/);

  // Assert
  assert.equal(liveTarget.calls.length + liveDebug.calls.length, 0);
  assert.equal(existsSync(join(liveTarget.repository, "target/guard-witness/run.lock")), false);
});

test("Sol probe: a build directory reached through a symlink is refused before any directory or lock", (context) => {
  // Arrange: symlinks outside the repository to the live target, to the live target/debug,
  // and to another run's scratch root; one requested path is a child that does not exist yet.
  const links = temporaryDirectory(context, "guard-witness-links-");
  const otherRoot = temporaryDirectory(context, "guard-witness-other-");
  writeFileSync(join(otherRoot, "overlay.json"), JSON.stringify({ untrackedPaths: [] }));
  const linked = (name: string, to: string) => {
    const link = join(links, name);
    symlinkSync(to, link);
    return link;
  };
  const cases: [string, (repository: string) => string, RegExp][] = [
    [
      "live target",
      (repository) => linked("live-target", join(repository, "target")),
      /is or contains the live/,
    ],
    [
      "live target/debug",
      (repository) => linked("live-debug", join(repository, "target/debug")),
      /inside the live .*debug/,
    ],
    [
      "a new child of the live target",
      (repository) => join(linked("live-target-parent", join(repository, "target")), "child"),
      /inside the live .*target but outside the scratch root/,
    ],
    [
      "another scratch root's target",
      () => join(linked("other-root", otherRoot), "target"),
      /inside another guard witness scratch root or worktree .*guard-witness-other-/,
    ],
  ];

  for (const [name, requested, refusal] of cases) {
    let target = "";
    const run = oneGuardRun(context, (repository) => {
      mkdirSync(join(repository, "target/debug"), { recursive: true });
      target = requested(repository);
      return { targetDirectory: target };
    });

    // Act
    const refused = () => run.run();

    // Assert
    assert.throws(refused, refusal, name);
    assert.equal(run.calls.length, 0, name);
    assert.equal(existsSync(join(run.repository, "target/guard-witness")), false, name);
    assert.equal(existsSync(target), name === "live target" || name === "live target/debug", name);
  }
});

test("Sol probe: a repository whose own target is a symlink protects the directory it names", (context) => {
  // Arrange: the repository's `target` is a symlink to an external directory holding `debug`;
  // one case is a dangling symlink into the live target, naming a directory not yet made.
  const links = temporaryDirectory(context, "guard-witness-links-");
  const cases: [string, (repository: string, realTarget: string) => string, RegExp][] = [
    ["the real target", (_, realTarget) => realTarget, /is or contains the live/],
    [
      "the real target/debug",
      (_, realTarget) => join(realTarget, "debug"),
      /inside the live .*debug/,
    ],
    [
      "the repository's target/debug",
      (repository) => join(repository, "target/debug"),
      /inside the live .*debug/,
    ],
    [
      "a dangling symlink into the live target",
      (repository) => {
        const link = join(links, "dangling");
        symlinkSync(join(repository, "target/not-built-yet"), link);
        return link;
      },
      /inside the live .*but outside the scratch root/,
    ],
  ];

  for (const [name, requested, refusal] of cases) {
    const realTarget = temporaryDirectory(context, "guard-witness-real-target-");
    mkdirSync(join(realTarget, "debug"));
    let target = "";
    const run = oneGuardRun(context, (repository) => {
      symlinkSync(realTarget, join(repository, "target"));
      target = requested(repository, realTarget);
      return { targetDirectory: target };
    });

    // Act
    const refused = () => run.run();

    // Assert
    assert.throws(refused, refusal, name);
    assert.equal(run.calls.length, 0, name);
    assert.equal(existsSync(join(realTarget, "guard-witness")), false, name);
    assert.equal(existsSync(join(realTarget, "not-built-yet")), false, name);
  }
});

test("Sol probe: a build directory whose debug profile overlaps the live debug is refused", (context) => {
  // Arrange: each layout makes the witness build's `debug` profile share a directory with
  // the live `target/debug`, or escape its build directory, through one symlink.
  const cases: [string, (repository: string, outside: string) => string | undefined, RegExp][] = [
    [
      "the live target/debug relocated inside the requested directory",
      (repository, outside) => {
        mkdirSync(join(repository, "target"));
        mkdirSync(join(outside, "relocated-debug"));
        symlinkSync(join(outside, "relocated-debug"), join(repository, "target/debug"));
        return outside;
      },
      /overlaps the live .*relocated-debug/,
    ],
    [
      "the requested directory's debug pointing at the live target/debug",
      (repository, outside) => {
        mkdirSync(join(repository, "target/debug"), { recursive: true });
        symlinkSync(join(repository, "target/debug"), join(outside, "debug"));
        return outside;
      },
      /its debug profile directory resolves outside it, to .*target\/debug/,
    ],
    [
      "the requested directory's debug pointing outside it",
      (_, outside) => {
        const elsewhere = temporaryDirectory(context, "guard-witness-elsewhere-");
        symlinkSync(elsewhere, join(outside, "debug"));
        return outside;
      },
      /its debug profile directory resolves outside it, to .*guard-witness-elsewhere-/,
    ],
    [
      "the default directory's debug pointing at the live target/debug",
      (repository) => {
        mkdirSync(join(repository, "target/debug"), { recursive: true });
        mkdirSync(join(repository, "target/guard-witness/target"), { recursive: true });
        symlinkSync(
          join(repository, "target/debug"),
          join(repository, "target/guard-witness/target/debug"),
        );
        return undefined;
      },
      /its debug profile directory resolves outside it, to .*target\/debug/,
    ],
  ];

  for (const [name, layout, refusal] of cases) {
    const outside = temporaryDirectory(context, "guard-witness-requested-");
    let requested: string | undefined;
    const run = oneGuardRun(context, (repository) => {
      requested = layout(repository, outside);
      return { targetDirectory: requested };
    });

    // Act
    const refused = () => run.run();

    // Assert
    assert.throws(refused, refusal, name);
    assert.equal(run.calls.length, 0, name);
    assert.equal(existsSync(join(run.repository, "target/guard-witness/run.lock")), false, name);
    assert.equal(existsSync(join(outside, buildLockName)), false, name);
  }
});

test("a second run refuses while a live run holds the scratch lock, and a dead holder is reclaimed", (context) => {
  // Arrange
  const held = oneGuardRun(context);
  const scratchRoot = join(held.repository, "target/guard-witness");
  mkdirSync(scratchRoot, { recursive: true });
  const lockPath = join(scratchRoot, "run.lock");
  const options = { pid: process.pid, now: () => new Date(0), isProcessAlive };
  const release = acquireRunLock(lockPath, options);
  const exited = spawnSync("true");
  const stalePath = join(scratchRoot, "stale.lock");
  writeFileSync(
    stalePath,
    JSON.stringify({ pid: exited.pid, acquiredAt: "1970-01-01T00:00:00.000Z" }),
  );
  const unreadablePath = join(scratchRoot, "unreadable.lock");
  writeFileSync(unreadablePath, "not a lock");

  // Act
  const concurrentRun = () => held.run();
  const concurrentLock = () => acquireRunLock(lockPath, { ...options, pid: process.pid + 1 });
  assert.throws(concurrentRun, new RegExp(`another guard witness run \\(pid ${process.pid}`));
  assert.throws(concurrentLock, /another guard witness run/);
  release();
  const reacquired = acquireRunLock(lockPath, options);
  const reclaimed = acquireRunLock(stalePath, options);

  // Assert
  assert.equal(held.calls.length, 0);
  assert.equal(isProcessAlive(exited.pid), false);
  assert.equal(JSON.parse(readFileSync(stalePath, "utf8")).pid, process.pid);
  assert.throws(() => acquireRunLock(unreadablePath, options), /names no guard witness run/);
  reacquired();
  reclaimed();
  assert.equal(existsSync(lockPath), false);
  assert.equal(existsSync(stalePath), false);
});

test("porcelain parsing follows renames and marks deletions and untracked files", () => {
  // Act
  const changes = parsePorcelainStatus(
    " M src/a.rs\0R  src/new.rs\0src/old.rs\0 D src/gone.rs\0?? tests/new.rs\0",
  );

  // Assert
  assert.deepEqual(changes, [
    { path: "src/a.rs", deleted: false, untracked: false },
    { path: "src/new.rs", deleted: false, untracked: false },
    { path: "src/gone.rs", deleted: true, untracked: false },
    { path: "tests/new.rs", deleted: false, untracked: true },
  ]);
});

function git(root: string, ...arguments_: string[]): void {
  const result = spawnSync("git", arguments_, {
    cwd: root,
    env: { ...process.env, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null" },
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
}

function write(root: string, path: string, contents: string): void {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), contents);
}

function committedRepository(context: TestContext, prefix: string): string {
  const live = temporaryDirectory(context, prefix);
  git(live, "init", "--quiet");
  write(live, "src/guard.rs", guardedSource);
  write(live, "src/gone.rs", "fn gone() {}\n");
  git(live, "add", ".");
  git(
    live,
    "-c",
    "user.name=t",
    "-c",
    "user.email=t@example.invalid",
    "commit",
    "--quiet",
    "-m",
    "base",
  );
  return live;
}

test("the scratch worktree carries live changes, never writes the live checkout and detects drift", (context) => {
  // Arrange
  const live = committedRepository(context, "guard-witness-live-");
  const scratchRoot = temporaryDirectory(context, "guard-witness-scratch-");
  write(live, "src/guard.rs", `${guardedSource}// live edit\n`);
  rmSync(join(live, "src/gone.rs"));
  write(live, "tests/new_witness.rs", "#[test] fn witness() {}\n");

  // Act
  const first = prepareScratch(runProcess, live, scratchRoot);
  rmSync(join(live, "tests/new_witness.rs"));
  const second = prepareScratch(runProcess, live, scratchRoot);
  verifyScratchUnchanged(runProcess, second);
  const scratchGuard = readFileSync(join(second.root, "src/guard.rs"), "utf8");
  writeFileSync(join(second.root, "src/guard.rs"), guardedSource);

  // Assert
  assert.deepEqual([...first.overlayPaths].sort(), [
    "src/gone.rs",
    "src/guard.rs",
    "tests/new_witness.rs",
  ]);
  assert.ok(existsSync(join(first.root, scratchOwnerMarkerName)));
  assert.equal(scratchGuard, `${guardedSource}// live edit\n`);
  assert.equal(existsSync(join(second.root, "src/gone.rs")), false);
  assert.equal(existsSync(join(second.root, "tests/new_witness.rs")), false);
  assert.equal(readFileSync(join(live, "src/guard.rs"), "utf8"), `${guardedSource}// live edit\n`);
  assert.throws(() => verifyScratchUnchanged(runProcess, second), /changed during the guard run/);
});

test("an existing scratch directory without the runner's owner marker is never checked out or cleaned", (context) => {
  // Arrange: a Git checkout the runner did not create, then a copied marker in another repository.
  const live = committedRepository(context, "guard-witness-live-");
  const scratchRoot = temporaryDirectory(context, "guard-witness-scratch-");
  const unowned = join(scratchRoot, "worktree");
  mkdirSync(unowned);
  git(unowned, "init", "--quiet");
  write(unowned, "src/guard.rs", "// someone else's work\n");
  writeFileSync(
    join(scratchRoot, "overlay.json"),
    JSON.stringify({ untrackedPaths: ["src/guard.rs"] }),
  );
  const forged = { owner: "approval-guard-witness", repositoryRoot: live, worktree: unowned };

  // Act
  const withoutMarker = () => prepareScratch(runProcess, live, scratchRoot);
  assert.throws(withoutMarker, /refusing to reuse .*has no \.approval-guard-scratch-owner\.json/);
  writeFileSync(join(unowned, scratchOwnerMarkerName), JSON.stringify(forged));
  const withForgedMarker = () => prepareScratch(runProcess, live, scratchRoot);

  // Assert
  assert.throws(withForgedMarker, /belongs to another repository/);
  assert.equal(readFileSync(join(unowned, "src/guard.rs"), "utf8"), "// someone else's work\n");
});
