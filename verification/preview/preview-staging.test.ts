import assert from "node:assert/strict";
import {
  chmodSync,
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import {
  buildReceiptSchema,
  readJson,
  sha512,
  type BuildReceipt,
} from "../release/release-schemas.ts";
import {
  defaultRouterStageCacheRoot,
  stageRouterBinaries,
  type RouterBuild,
} from "./preview-build.ts";
import { main as runPreviewMain, prepareCandidate } from "./preview.ts";

let scratch: string | undefined;
after(() => {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});
let folders = 0;
function folder(name = "case"): string {
  scratch ??= mkdtempSync("/private/tmp/sbp-stage-");
  const path = join(scratch, `${name}${(folders += 1)}`);
  mkdirSync(path, { mode: 0o700 });
  return path;
}

const commit = "0123456789abcdef0123456789abcdef01234567";

function makeSourceBuild(
  sourceDir: string,
  tag = "v1",
): {
  readonly build: RouterBuild;
  readonly digests: {
    readonly codexRouter: string;
    readonly agentCollaboration: string;
    readonly previewRouterHost: string;
  };
} {
  const routerBytes = `codex-router-${tag}`;
  const cliBytes = `agent-collaboration-${tag}`;
  const hostBytes = `preview-router-host-${tag}`;
  const routerPath = join(sourceDir, "codex-router");
  const cliPath = join(sourceDir, "agent-collaboration");
  const hostPath = join(sourceDir, "preview-router-host");
  writeFileSync(routerPath, routerBytes, { mode: 0o700 });
  writeFileSync(cliPath, cliBytes, { mode: 0o700 });
  writeFileSync(hostPath, hostBytes, { mode: 0o700 });
  const digests = {
    codexRouter: sha512(routerBytes),
    agentCollaboration: sha512(cliBytes),
    previewRouterHost: sha512(hostBytes),
  };
  const receipt: BuildReceipt = {
    schemaVersion: 1,
    routerCommit: commit,
    routerDirty: false,
    routerVersion: "0.1.294",
    routerBinaryPath: hostPath,
    routerBinaryInode: String(statSync(hostPath, { bigint: true }).ino),
    expectedRouterBinarySha512: digests.previewRouterHost,
    cliBinaryPath: cliPath,
    cliBinaryInode: String(statSync(cliPath, { bigint: true }).ino),
    cliBinarySha512: digests.agentCollaboration,
    recordedAt: "2027-01-02T09:00:00.000Z",
  };
  return {
    digests,
    build: {
      checkout: { directory: sourceDir, commit, dirty: false },
      receipt,
      binaries: {
        codexRouter: { path: routerPath, sha512: digests.codexRouter },
        agentCollaboration: { path: cliPath, sha512: digests.agentCollaboration },
        previewRouterHost: { path: hostPath, sha512: digests.previewRouterHost },
      },
    },
  };
}

test("defaultRouterStageCacheRoot uses XDG_CACHE_HOME then home .cache", () => {
  assert.equal(
    defaultRouterStageCacheRoot({ XDG_CACHE_HOME: "/xdg-cache" }, "/owner"),
    "/xdg-cache/switchboard-preview/router-bins",
  );
  assert.equal(
    defaultRouterStageCacheRoot({}, "/owner"),
    "/owner/.cache/switchboard-preview/router-bins",
  );
  assert.equal(
    defaultRouterStageCacheRoot({ XDG_CACHE_HOME: "" }, "/owner"),
    "/owner/.cache/switchboard-preview/router-bins",
  );
});

test("stageRouterBinaries stages once at a fixed key path, reuses exact inodes across runs, and survives source eviction", () => {
  const sourceDir = folder("src");
  const cacheRoot = join(folder("cache"), "router-bins");
  const { build, digests } = makeSourceBuild(sourceDir, "fixed-build");
  const originalSnapshot = structuredClone(build);
  const firstVerified: {
    readonly executable: string;
    readonly ids: readonly string[] | undefined;
  }[] = [];

  const first = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable, expectedIdentifiers) => {
      firstVerified.push({ executable, ids: expectedIdentifiers });
      return executable;
    },
    nowMs: () => 1_700_000_000_000,
  });

  assert.deepEqual(build, originalSnapshot, "input RouterBuild must not be mutated");
  assert.equal(statSync(cacheRoot).mode & 0o777, 0o700);
  const key = sha512(
    `${digests.codexRouter}:${digests.agentCollaboration}:${digests.previewRouterHost}`,
  ).slice(0, 24);
  const expectedBuildDir = join(cacheRoot, key);
  assert.equal(statSync(expectedBuildDir).mode & 0o777, 0o700);
  assert.equal(firstVerified.length, 3);
  assert.deepEqual(
    firstVerified.map((entry) => entry.ids),
    [
      ["dev.shravansunder.codex-router.debug", "dev.shravansunder.codex-router"],
      ["dev.shravansunder.agent-collaboration.debug", "dev.shravansunder.agent-collaboration"],
      ["dev.shravansunder.test.preview-router-host"],
    ],
  );

  for (const [name, binary, expectedDigest] of [
    ["codex-router", first.binaries.codexRouter, digests.codexRouter],
    ["agent-collaboration", first.binaries.agentCollaboration, digests.agentCollaboration],
    ["preview-router-host", first.binaries.previewRouterHost, digests.previewRouterHost],
  ] as const) {
    assert.equal(binary.path, join(expectedBuildDir, name));
    assert.equal(binary.sha512, expectedDigest);
    assert.equal(statSync(binary.path).mode & 0o777, 0o700);
  }

  const firstReceipt = buildReceiptSchema.parse(first.receipt);
  assert.equal(firstReceipt.routerBinaryPath, join(expectedBuildDir, "preview-router-host"));
  assert.equal(
    firstReceipt.routerBinaryInode,
    String(statSync(first.binaries.previewRouterHost.path, { bigint: true }).ino),
  );
  assert.notEqual(firstReceipt.routerBinaryInode, build.receipt.routerBinaryInode);
  assert.equal(firstReceipt.cliBinaryPath, join(expectedBuildDir, "agent-collaboration"));
  assert.equal(
    firstReceipt.cliBinaryInode,
    String(statSync(first.binaries.agentCollaboration.path, { bigint: true }).ino),
  );
  assert.notEqual(firstReceipt.cliBinaryInode, build.receipt.cliBinaryInode);

  // Simulate concurrent `mbx gc --automatic` evicting target/debug binaries.
  rmSync(sourceDir, { recursive: true, force: true });
  assert.ok(!existsSync(build.binaries.codexRouter.path));

  // Second run on the same build reuses the exact same fixed path and inodes without recopying.
  const secondVerified: string[] = [];
  const second = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => {
      secondVerified.push(executable);
      return executable;
    },
    nowMs: () => 1_700_000_010_000,
  });

  assert.deepEqual(secondVerified, [
    join(expectedBuildDir, "codex-router"),
    join(expectedBuildDir, "agent-collaboration"),
    join(expectedBuildDir, "preview-router-host"),
  ]);
  assert.deepEqual(second.binaries, first.binaries);
  assert.equal(second.receipt.routerBinaryInode, firstReceipt.routerBinaryInode);
  assert.equal(second.receipt.cliBinaryInode, firstReceipt.cliBinaryInode);
  assert.equal(
    String(statSync(second.binaries.codexRouter.path, { bigint: true }).ino),
    String(statSync(first.binaries.codexRouter.path, { bigint: true }).ino),
  );
  assert.deepEqual(readdirSync(cacheRoot), [key], "no leftover staging or evict dirs");
});

test("stageRouterBinaries self-heals a corrupt cached build atomically and fails closed on bad sources", () => {
  const sourceDir = folder("heal-src");
  const cacheRoot = join(folder("heal-cache"), "router-bins");
  const { build } = makeSourceBuild(sourceDir, "heal");

  const initial = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => executable,
  });
  const initialInode = initial.receipt.routerBinaryInode;

  // 1. Corrupt bytes ONLY (0700 mode intact) triggers clean atomic re-stage.
  writeFileSync(initial.binaries.previewRouterHost.path, "corrupted-bytes", { mode: 0o700 });
  const healedBytes = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => executable,
  });
  assert.equal(
    healedBytes.binaries.previewRouterHost.path,
    initial.binaries.previewRouterHost.path,
  );
  assert.notEqual(healedBytes.receipt.routerBinaryInode, initialInode);
  assert.equal(
    readdirSync(cacheRoot).filter((name) => name.startsWith(".")).length,
    0,
    "no leftover .staging-* or .evict-* directories",
  );

  // 2. Relaxed permissions ONLY triggers re-stage back to 0700.
  chmodSync(healedBytes.binaries.codexRouter.path, 0o755);
  const healedMode = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => executable,
  });
  assert.notEqual(healedMode.receipt.routerBinaryInode, healedBytes.receipt.routerBinaryInode);
  assert.equal(statSync(healedMode.binaries.codexRouter.path).mode & 0o777, 0o700);

  // 3. Missing cached binary ONLY triggers re-stage.
  rmSync(healedMode.binaries.agentCollaboration.path);
  const healedMissing = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => executable,
  });
  assert.ok(existsSync(healedMissing.binaries.agentCollaboration.path));
  assert.notEqual(healedMissing.receipt.routerBinaryInode, healedMode.receipt.routerBinaryInode);

  // 4. Symlink planted at the build key path is evicted and replaced atomically.
  const buildDir = healedMissing.binaries.previewRouterHost.path.slice(
    0,
    -"/preview-router-host".length,
  );
  rmSync(buildDir, { recursive: true, force: true });
  symlinkSync(sourceDir, buildDir);
  const replacedLink = stageRouterBinaries(build, cacheRoot, {
    verifySigned: (executable) => executable,
  });
  assert.equal(
    replacedLink.binaries.previewRouterHost.path,
    healedMissing.binaries.previewRouterHost.path,
  );
  assert.equal(statSync(buildDir).mode & 0o777, 0o700);

  // Unsigned fixture fails closed under real requireSigned and leaves no .staging-* behind.
  const unsignedCache = join(folder("unsigned-cache"), "router-bins");
  assert.throws(() => stageRouterBinaries(build, unsignedCache), /not signed by team 974QD84WVC/u);
  assert.deepEqual(readdirSync(unsignedCache), []);

  // Injected signature rejection fails closed.
  const badSigCache = join(folder("badsig-cache"), "router-bins");
  assert.throws(
    () =>
      stageRouterBinaries(build, badSigCache, {
        verifySigned: () => {
          throw new Error("signature rejected");
        },
      }),
    /signature rejected/u,
  );
  assert.deepEqual(readdirSync(badSigCache), []);

  // Source mutated after buildRouter fails closed on digest mismatch.
  const mutatedDir = folder("mutated-src");
  const { build: mutatedBuild } = makeSourceBuild(mutatedDir, "mut");
  writeFileSync(mutatedBuild.binaries.previewRouterHost.path, "mutated-mid-copy", { mode: 0o700 });
  assert.throws(
    () =>
      stageRouterBinaries(mutatedBuild, join(folder("mutated-cache"), "router-bins"), {
        verifySigned: (executable) => executable,
      }),
    /sha512 mismatch/u,
  );

  // Each of the three source binaries missing individually fails closed.
  for (const key of ["codexRouter", "agentCollaboration", "previewRouterHost"] as const) {
    const missingDir = folder(`missing-${key}`);
    const { build: missingBuild } = makeSourceBuild(missingDir, `missing-${key}`);
    rmSync(missingBuild.binaries[key].path);
    assert.throws(
      () =>
        stageRouterBinaries(missingBuild, join(folder(`missing-cache-${key}`), "router-bins"), {
          verifySigned: (executable) => executable,
        }),
      /ENOENT/u,
      `missing ${key} must fail closed`,
    );
  }
});

test("stageRouterBinaries prunes old cached builds by LRU while keeping active builds and fresh staging dirs", () => {
  const cacheRoot = join(folder("prune-cache"), "router-bins");
  let clockMs = 1_700_000_000_000;
  const stageBuild = (tag: string, activePaths?: () => ReadonlySet<string>): string => {
    const { build } = makeSourceBuild(folder(`prune-${tag}`), tag);
    const staged = stageRouterBinaries(build, cacheRoot, {
      verifySigned: (executable) => executable,
      maxCachedBuilds: 2,
      nowMs: () => (clockMs += 10_000),
      activePaths,
    });
    return staged.binaries.previewRouterHost.path.slice(0, -"/preview-router-host".length);
  };

  const b1 = stageBuild("b1");
  const b2 = stageBuild("b2");

  // Plant a leftover .evict-*, a stale (>1h) .staging-*, and a fresh .staging-* dir.
  const evictLeftover = join(cacheRoot, ".evict-old");
  const staleStaging = join(cacheRoot, ".staging-stale");
  const freshStaging = join(cacheRoot, ".staging-fresh");
  for (const dir of [evictLeftover, staleStaging, freshStaging]) mkdirSync(dir, { mode: 0o700 });
  const twoHoursAgo = new Date(clockMs - 2 * 60 * 60 * 1000);
  const oneMinuteAgo = new Date(clockMs - 60 * 1000);
  utimesSync(staleStaging, twoHoursAgo, twoHoursAgo);
  utimesSync(freshStaging, oneMinuteAgo, oneMinuteAgo);

  // Stage b3 while b1 is active: b1 must be preserved, b2 evicted (exceeds maxCachedBuilds=2).
  const b3 = stageBuild("b3", () => new Set([join(b1, "preview-router-host")]));
  assert.ok(existsSync(b1), "active oldest build must be preserved");
  assert.ok(!existsSync(b2), "inactive excess build must be pruned");
  assert.ok(existsSync(b3), "current build must be preserved");
  assert.ok(!existsSync(evictLeftover), "leftover .evict-* must be cleaned");
  assert.ok(!existsSync(staleStaging), "stale .staging-* older than 1h must be cleaned");
  assert.ok(existsSync(freshStaging), "fresh in-flight .staging-* must not be touched");

  // If the open-file check itself fails (e.g. lsof missing or erroring), excess builds are kept.
  const { build: b4Build } = makeSourceBuild(folder("prune-b4"), "b4");
  const b4Staged = stageRouterBinaries(b4Build, cacheRoot, {
    verifySigned: (executable) => executable,
    maxCachedBuilds: 1,
    nowMs: () => (clockMs += 10_000),
    runOpenCheck: () => {
      throw new Error("lsof unavailable");
    },
  });
  assert.ok(existsSync(b1), "must keep old build when open-file check fails");
  assert.ok(existsSync(b3), "must keep old build when open-file check fails");
  assert.ok(existsSync(b4Staged.binaries.previewRouterHost.path));
});

test("stageRouterBinaries default lsof check keeps a partially open build and prunes a fully closed build", () => {
  const cacheRoot = join(folder("lsof-cache"), "router-bins");
  let clockMs = 1_700_000_000_000;
  const stageBuild = (
    tag: string,
    extra: { readonly runOpenCheck?: Parameters<typeof stageRouterBinaries>[2] } = {},
  ): RouterBuild => {
    const { build } = makeSourceBuild(folder(`lsof-${tag}`), tag);
    return stageRouterBinaries(build, cacheRoot, {
      verifySigned: (executable) => executable,
      maxCachedBuilds: 2,
      nowMs: () => (clockMs += 10_000),
      ...extra.runOpenCheck,
    });
  };

  // Real default lsof path: hold codex-router & preview-router-host open while agent-collaboration
  // is closed (the normal state of a running preview; on macOS lsof exits 1 with open files on stdout).
  const first = stageBuild("one");
  const firstDir = first.binaries.codexRouter.path.slice(0, -"/codex-router".length);
  const fdRouter = openSync(first.binaries.codexRouter.path, "r");
  const fdHost = openSync(first.binaries.previewRouterHost.path, "r");
  try {
    const second = stageBuild("two");
    const secondDir = second.binaries.codexRouter.path.slice(0, -"/codex-router".length);
    const third = stageBuild("three");
    const thirdDir = third.binaries.codexRouter.path.slice(0, -"/codex-router".length);
    assert.ok(existsSync(firstDir), "partially open oldest build must survive real lsof pruning");
    assert.ok(!existsSync(secondDir), "fully closed excess build must be pruned by real lsof");
    assert.ok(existsSync(thirdDir), "current build must survive");
  } finally {
    closeSync(fdRouter);
    closeSync(fdHost);
  }

  // Once all handles to the first build are closed, real lsof allows pruning it.
  const fourth = stageBuild("four");
  const fourthDir = fourth.binaries.codexRouter.path.slice(0, -"/codex-router".length);
  assert.ok(!existsSync(firstDir), "fully closed old build must now be pruned by real lsof");
  assert.ok(existsSync(fourthDir));

  // Deterministic check for the runOpenCheck branch with macOS lsof partial-open exit 1 + stdout.
  const fifth = stageBuild("five", {
    runOpenCheck: {
      runOpenCheck: () => ({
        status: 1,
        stdout: `p123\nf0\nn${fourth.binaries.codexRouter.path}\n`,
        stderr: "",
      }),
    },
  });
  assert.ok(existsSync(fourthDir), "status 1 with open path on stdout must keep the build");
  assert.ok(existsSync(fifth.binaries.codexRouter.path));
});

test("stageRouterBinaries refreshes LRU mtime on reuse so a reused older build outlives an unused newer build", () => {
  const cacheRoot = join(folder("lru-cache"), "router-bins");
  let clockMs = 1_700_000_000_000;
  const b1 = makeSourceBuild(folder("lru-b1"), "lru-b1").build;
  const b2 = makeSourceBuild(folder("lru-b2"), "lru-b2").build;
  const b3 = makeSourceBuild(folder("lru-b3"), "lru-b3").build;

  const staged1 = stageRouterBinaries(b1, cacheRoot, {
    verifySigned: (executable) => executable,
    maxCachedBuilds: 2,
    nowMs: () => (clockMs += 10_000),
    activePaths: () => new Set(),
  });
  const staged2 = stageRouterBinaries(b2, cacheRoot, {
    verifySigned: (executable) => executable,
    maxCachedBuilds: 2,
    nowMs: () => (clockMs += 10_000),
    activePaths: () => new Set(),
  });
  // Reuse b1 so its mtime becomes newer than b2.
  stageRouterBinaries(b1, cacheRoot, {
    verifySigned: (executable) => executable,
    maxCachedBuilds: 2,
    nowMs: () => (clockMs += 10_000),
    activePaths: () => new Set(),
  });
  const staged3 = stageRouterBinaries(b3, cacheRoot, {
    verifySigned: (executable) => executable,
    maxCachedBuilds: 2,
    nowMs: () => (clockMs += 10_000),
    activePaths: () => new Set(),
  });

  const dir1 = staged1.binaries.codexRouter.path.slice(0, -"/codex-router".length);
  const dir2 = staged2.binaries.codexRouter.path.slice(0, -"/codex-router".length);
  const dir3 = staged3.binaries.codexRouter.path.slice(0, -"/codex-router".length);
  assert.ok(existsSync(dir1), "reused older build b1 must outlive unused newer build b2");
  assert.ok(!existsSync(dir2), "unused newer build b2 must be evicted before reused b1");
  assert.ok(existsSync(dir3), "current build b3 must be kept");
});

test("stageRouterBinaries handles a lost rename race by reusing valid winner files or failing closed on corrupt winner", () => {
  const sourceDir = folder("race-src");
  const { build, digests } = makeSourceBuild(sourceDir, "race");
  const key = sha512(
    `${digests.codexRouter}:${digests.agentCollaboration}:${digests.previewRouterHost}`,
  ).slice(0, 24);

  // Case 1: Concurrent winner publishes valid files while loser is finishing verification.
  const validCache = join(folder("race-valid-cache"), "router-bins");
  const winnerBuildDir = join(validCache, key);
  let winnerInode: string | undefined;
  let validCalls = 0;
  const loserResult = stageRouterBinaries(build, validCache, {
    verifySigned: (executable) => {
      validCalls += 1;
      if (validCalls === 3) {
        const winner = stageRouterBinaries(build, validCache, {
          verifySigned: (winnerExec) => winnerExec,
        });
        winnerInode = winner.receipt.routerBinaryInode;
      }
      return executable;
    },
  });
  assert.ok(winnerInode);
  assert.equal(loserResult.receipt.routerBinaryInode, winnerInode);
  assert.equal(
    readdirSync(validCache).filter((name) => name.startsWith(".")).length,
    0,
    "loser cleaned its .staging-* directory",
  );
  assert.ok(existsSync(winnerBuildDir));

  // Case 2: Concurrent racer publishes corrupt files -> loser must fail closed and clean up.
  const corruptCache = join(folder("race-corrupt-cache"), "router-bins");
  const corruptBuildDir = join(corruptCache, key);
  let corruptCalls = 0;
  assert.throws(
    () =>
      stageRouterBinaries(build, corruptCache, {
        verifySigned: (executable) => {
          corruptCalls += 1;
          if (corruptCalls === 3) {
            mkdirSync(corruptBuildDir, { mode: 0o700 });
            writeFileSync(join(corruptBuildDir, "codex-router"), "wrong", { mode: 0o700 });
          }
          return executable;
        },
      }),
    /concurrent staging.*failed verification/u,
  );
  assert.equal(
    readdirSync(corruptCache).filter((name) => name.startsWith(".staging-")).length,
    0,
    "failed race loser cleaned its .staging-* directory",
  );
});

test("prepareCandidate stages binaries into durable cache root and writes staged paths to build-receipt.json", () => {
  const sourceDir = folder("cand-src");
  const stateDir = folder("cand-state");
  const cacheRoot = join(folder("cand-cache"), "router-bins");
  const { build: sourceBuild } = makeSourceBuild(sourceDir, "cand");
  const candidate = prepareCandidate({ "switchboard-dir": "/website" }, stateDir, {
    routerStageCacheRoot: cacheRoot,
    findWebsite: () => ({
      checkout: { directory: "/website", commit, dirty: false },
      signInHost: "/website/sign-in-host.js",
    }),
    buildRouter: () => sourceBuild,
    verifySigned: (executable) => executable,
  });

  assert.ok(candidate.binaries.codexRouter.path.startsWith(cacheRoot));
  assert.ok(candidate.binaries.agentCollaboration.path.startsWith(cacheRoot));
  assert.ok(candidate.binaries.previewRouterHost.path.startsWith(cacheRoot));
  assert.ok(!existsSync(join(stateDir, "router-bin")), "no per-run copy inside stateDirectory");

  const savedReceipt = readJson(join(stateDir, "build-receipt.json"), buildReceiptSchema);
  assert.equal(savedReceipt.routerBinaryPath, candidate.binaries.previewRouterHost.path);
  assert.equal(
    savedReceipt.routerBinaryInode,
    String(statSync(candidate.binaries.previewRouterHost.path, { bigint: true }).ino),
  );
  assert.notEqual(savedReceipt.routerBinaryInode, sourceBuild.receipt.routerBinaryInode);
  assert.equal(savedReceipt.cliBinaryPath, candidate.binaries.agentCollaboration.path);

  rmSync(sourceDir, { recursive: true, force: true });
  assert.ok(existsSync(savedReceipt.routerBinaryPath));
  assert.ok(existsSync(savedReceipt.cliBinaryPath));
  assert.ok(existsSync(candidate.binaries.codexRouter.path));
});

test("init-central stages into durable cache outside centralRoot and leaves a valid build-receipt.json", async () => {
  const missingConfig = join(folder("init-cfg"), "no-cfg.json");
  const cacheRoot = join(folder("init-cache"), "router-bins");
  const sourceDir = folder("init-src");
  const { build: sourceBuild } = makeSourceBuild(sourceDir, "init-central");

  const centralRoot = folder("init-central-root");
  let observedRouterPath: string | undefined;
  const ok = await runPreviewMain(
    [
      "init-central",
      "--config",
      missingConfig,
      "--root",
      centralRoot,
      "--switchboard-dir",
      "/website",
    ],
    {
      routerStageCacheRoot: cacheRoot,
      newCentralRoot: () => centralRoot,
      findWebsite: () => ({
        checkout: { directory: "/website", commit, dirty: false },
        signInHost: "/website/sign-in-host.js",
      }),
      buildRouter: () => sourceBuild,
      verifySigned: (executable) => executable,
      initializeCentral: async (_root, codexRouter) => {
        observedRouterPath = codexRouter;
        assert.ok(existsSync(codexRouter));
        return "";
      },
    },
  );
  assert.equal(ok, true);
  assert.ok(observedRouterPath?.startsWith(cacheRoot));
  assert.ok(!existsSync(join(centralRoot, "init-bin")), "zero binaries staged inside centralRoot");
  const savedReceipt = readJson(join(centralRoot, "build-receipt.json"), buildReceiptSchema);
  assert.ok(savedReceipt.routerBinaryPath.startsWith(cacheRoot));
  assert.ok(
    existsSync(savedReceipt.routerBinaryPath),
    "saved receipt points at durable cached bin",
  );
});

test("up refuses ephemeral mac-a-root and mac-b-root paths before creating state directory", async () => {
  const missingConfig = join(folder("up-cfg"), "no-cfg.json");
  const systemTmp = join(tmpdir(), "sb-ephemeral-mac");
  for (const flag of ["--mac-a-root", "--mac-b-root"] as const) {
    for (const badRoot of ["/tmp/sb-mac", "/private/tmp/sb-mac", systemTmp]) {
      const stateDir = join(folder("up-state"), "must-not-exist");
      await assert.rejects(
        runPreviewMain([
          "up",
          "--config",
          missingConfig,
          "--state-dir",
          stateDir,
          "--switchboard-dir",
          "/website",
          flag,
          badRoot,
        ]),
        /ephemeral temporary storage/u,
        `${flag}=${badRoot}`,
      );
      assert.ok(!existsSync(stateDir), `refused up must not create ${stateDir}`);
    }
  }
});
