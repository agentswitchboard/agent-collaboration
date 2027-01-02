import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { userInfo } from "node:os";
import { join, resolve, sep } from "node:path";
import { z } from "zod";
import { requestIdentity } from "../clients/request-identity.ts";
import { runtimeClock, saveRecord } from "../observations/runtime/runtime-plan.ts";
import { realOwnerHome } from "./preview-accounts.ts";
import { assertTlsProviderGraph, runGatedBuild } from "../tooling/assert-tls-provider-graph.ts";
import {
  changedPaths,
  checked,
  checkout,
  localInspector,
  prepareCandidateBuild,
  type RunCommand,
} from "../release/candidate-binaries.ts";
import {
  buildReceiptSchema,
  readJson,
  sha512,
  type BuildReceipt,
} from "../release/release-schemas.ts";
import type { Binary, Checkout, RouterBinaries } from "./preview-schemas.ts";

/** A caller's compiler or an inherited Host lock would change what is built. */
const unwantedVariables = ["CC", "CXX", "CODEX_ROUTER_HOST_INHERITED_LOCK"];

/** Runs one build command at a time with two jobs, and shows its progress. */
export const runBuildCommand: RunCommand = (cwd, command, args) => {
  const environment: NodeJS.ProcessEnv = { ...process.env, CARGO_BUILD_JOBS: "2" };
  for (const name of unwantedVariables) delete environment[name];
  const result = spawnSync(command, args, {
    cwd,
    env: environment,
    encoding: "utf8",
    stdio: ["ignore", "pipe", command === "cargo" ? "inherit" : "pipe"],
    maxBuffer: 256 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.status === null) throw new Error(`${command} was interrupted: ${result.signal}`);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr ?? "" };
};

const developerTeam = "974QD84WVC";
const routerIdentifiers = [
  "dev.shravansunder.codex-router.debug",
  "dev.shravansunder.codex-router",
];
const collaborationIdentifiers = [
  "dev.shravansunder.agent-collaboration.debug",
  "dev.shravansunder.agent-collaboration",
];
const hostIdentifiers = ["dev.shravansunder.test.preview-router-host"];

export function verifySignatureOutput(
  executable: string,
  metadataStderr: string,
  expectedIdentifiers?: readonly string[],
): void {
  const lines = metadataStderr.split("\n");
  const identifier = lines
    .find((line) => line.startsWith("Identifier="))
    ?.slice("Identifier=".length);
  if (
    !lines.includes(`TeamIdentifier=${developerTeam}`) ||
    !lines.some((line) => line.startsWith("Authority=Developer ID Application:")) ||
    !lines.some((line) =>
      /^CodeDirectory .*\bflags=0x[0-9a-f]+\([^)]*\bruntime\b[^)]*\)/u.test(line),
    ) ||
    !identifier ||
    !(expectedIdentifiers
      ? expectedIdentifiers.includes(identifier)
      : identifier.startsWith("dev.shravansunder."))
  )
    throw new Error(
      `${executable} is not signed by team ${developerTeam} with the required Developer ID, runtime and identifier; it was not started`,
    );
}

/**
 * Stops before macOS would: every unsigned program it meets opens a "Verifying" window that takes
 * the owner's focus. Reads the signature and never runs the program.
 */
export function requireSigned(executable: string, expectedIdentifiers?: readonly string[]): string {
  const verified = spawnSync("/usr/bin/codesign", ["--verify", "--strict", executable], {
    encoding: "utf8",
  });
  const shown = spawnSync("/usr/bin/codesign", ["-dvv", executable], { encoding: "utf8" });
  if (verified.status !== 0 || shown.status !== 0)
    throw new Error(`${executable} is not signed by team ${developerTeam}; it was not started`);
  verifySignatureOutput(executable, shown.stderr, expectedIdentifiers);
  return executable;
}

export const previewHostBuild = [
  "cargo",
  "build",
  "-p",
  "codex-router-debug-hosts",
  "--features",
  "preview-host",
  "--bin",
  "preview-router-host",
  "--locked",
] as const;

/** Beside the binaries: `--reuse-built` starts from it. */
const cachedBuildSchema = z.strictObject({
  sourceDigest: z.string(),
  receipt: buildReceiptSchema,
  codexRouter: z.strictObject({ path: z.string(), sha512: z.string() }),
});
type CachedBuild = z.infer<typeof cachedBuildSchema>;

export interface RouterBuild {
  readonly checkout: Checkout;
  readonly binaries: RouterBinaries;
  readonly receipt: BuildReceipt;
}

const inputs = [
  "Cargo.toml",
  "Cargo.lock",
  ".cargo",
  "rust-toolchain.toml",
  "scripts/cargo_debug_signing_runner.sh",
  "crates",
  "providers",
  "agent-skills",
];

export function assertSourcesUnchanged(routerDir: string, run: RunCommand, digest: string): void {
  if (sourceDigest(routerDir, run) === digest) return;
  const tracked = changedPaths(
    checked("git", run(routerDir, "git", ["status", "--porcelain", "--untracked-files=no"])),
  );
  const others = checked(
    "git",
    run(routerDir, "git", ["ls-files", "--others", "--exclude-standard", "--", ...inputs]),
  );
  const files =
    [...tracked, ...others.split("\n").filter(Boolean)].join(", ") || "checkout revision changed";
  throw new Error(
    `the Router's sources changed during the build (${files}); run the command again`,
  );
}

/** Hash the committed build inputs and their local changes independently of the branch tip. */
export function sourceDigest(routerDir: string, run: RunCommand): string {
  const git = (...args: string[]): string => checked("git", run(routerDir, "git", args));
  const untracked = git("ls-files", "--others", "--exclude-standard", "-z", "--", ...inputs)
    .split("\0")
    .filter((name) => name !== "");
  return sha512(
    JSON.stringify([
      git("ls-tree", "-r", "HEAD", "--", ...inputs),
      git("diff", "HEAD", "--binary", "--", ...inputs),
      ...untracked.map((name) => [name, sha512(readFileSync(join(routerDir, name)))]),
    ]),
  );
}

export function signedBinary(path: string, expectedIdentifiers?: readonly string[]): Binary {
  return { path: requireSigned(path, expectedIdentifiers), sha512: localInspector.hash(path) };
}

function inodeOf(path: string): string {
  return String(statSync(path, { bigint: true }).ino);
}

/**
 * The receipt that `release-run-features.ts` checks against the listening Host. In a preview that
 * Host is `preview-router-host`, so the receipt names it; `state.json` keeps `codex-router`.
 */
export function receiptForRunningHost(receipt: BuildReceipt, host: string): BuildReceipt {
  return buildReceiptSchema.parse({
    ...receipt,
    routerBinaryPath: host,
    routerBinaryInode: inodeOf(host),
    expectedRouterBinarySha512: localInspector.hash(host),
  });
}

function reusableBuild(file: string, digest: string): CachedBuild | string {
  if (!existsSync(file)) return "no cached build receipt";
  const cached = cachedBuildSchema.safeParse(JSON.parse(readFileSync(file, "utf8")));
  if (!cached.success) return "no valid cached build receipt";
  if (cached.data.sourceDigest !== digest) return "Rust sources changed since last build";
  const { receipt, codexRouter } = cached.data;
  const unchanged =
    [codexRouter.path, receipt.routerBinaryPath, receipt.cliBinaryPath].every(existsSync) &&
    inodeOf(receipt.routerBinaryPath) === receipt.routerBinaryInode &&
    localInspector.hash(receipt.routerBinaryPath) === receipt.expectedRouterBinarySha512 &&
    localInspector.hash(receipt.cliBinaryPath) === receipt.cliBinarySha512 &&
    localInspector.hash(codexRouter.path) === codexRouter.sha512;
  return unchanged ? cached.data : "cached binary missing or modified";
}

function buildAndSign(routerDir: string, allowDirty: boolean, run: RunCommand): CachedBuild {
  const digest = sourceDigest(routerDir, run);
  const routerReceipt = prepareCandidateBuild({
    routerDir,
    routerBinary: join(routerDir, "target/debug/codex-router"),
    run,
    inspector: localInspector,
    allowDirty,
    now: runtimeClock.wallNow,
  });
  // A second invocation on purpose: one would unify the Keychain guard into codex-router.
  runGatedBuild(
    { cwd: routerDir, command: previewHostBuild },
    "native-tls",
    ({ command: [executable = "", ...args] }) =>
      checked("cargo build", run(routerDir, executable, args)),
    assertTlsProviderGraph,
  );
  const host = realpathSync(join(routerDir, "target/debug/preview-router-host"));
  checked(
    "signing",
    run(routerDir, "scripts/cargo_debug_signing_runner.sh", ["--sign-only", host]),
  );
  requireSigned(routerReceipt.routerBinaryPath, routerIdentifiers);
  requireSigned(routerReceipt.cliBinaryPath, collaborationIdentifiers);
  requireSigned(host, hostIdentifiers);
  if (
    localInspector.hash(routerReceipt.routerBinaryPath) !== routerReceipt.expectedRouterBinarySha512
  )
    throw new Error("the preview Host's build replaced codex-router");
  assertSourcesUnchanged(routerDir, run, digest);
  return {
    sourceDigest: digest,
    receipt: receiptForRunningHost(routerReceipt, host),
    codexRouter: {
      path: routerReceipt.routerBinaryPath,
      sha512: routerReceipt.expectedRouterBinarySha512,
    },
  };
}

/** Scope tracked-only status to preview, including the release builder's before/after checks. */
export function trackedStatus(run: RunCommand): RunCommand {
  return (cwd, command, args) =>
    run(
      cwd,
      command,
      command === "git" && args[0] === "status"
        ? ["status", "--porcelain", "--untracked-files=no"]
        : args,
    );
}

export function buildRouter(options: {
  readonly routerDir: string;
  readonly reuseBuilt: boolean;
  readonly say?: (message: string) => void;
  readonly allowDirty: boolean;
  readonly run?: RunCommand;
}): RouterBuild {
  const { routerDir, reuseBuilt, allowDirty } = options;
  const run = trackedStatus(options.run ?? runBuildCommand);
  const { commit, dirty } = checkout(routerDir, run);
  if (dirty && !allowDirty)
    throw new Error("the Router checkout has uncommitted changes; pass --allow-dirty");
  const cacheFile = join(routerDir, "target/debug/preview-build.json");
  const cached = reuseBuilt
    ? reusableBuild(cacheFile, sourceDigest(routerDir, run))
    : "--rebuild requested";
  const programs = "Router binaries (codex-router, agent-collaboration, preview-router-host)";
  let build: CachedBuild;
  if (typeof cached === "string") {
    options.say?.(`building ${programs} — reason: ${cached}`);
    build = buildAndSign(routerDir, allowDirty, run);
    rmSync(cacheFile, { force: true });
    writeFileSync(cacheFile, `${JSON.stringify(build, null, 2)}\n`, { mode: 0o600 });
  } else {
    options.say?.(`reusing cached ${programs} — Rust inputs unchanged`);
    build = cached;
  }
  return {
    checkout: { directory: routerDir, commit, dirty },
    receipt: { ...build.receipt, routerDirty: dirty || build.receipt.routerDirty },
    binaries: {
      codexRouter: signedBinary(build.codexRouter.path, routerIdentifiers),
      agentCollaboration: signedBinary(build.receipt.cliBinaryPath, collaborationIdentifiers),
      previewRouterHost: signedBinary(build.receipt.routerBinaryPath, hostIdentifiers),
    },
  };
}

export type VerifySigned = (executable: string, expectedIdentifiers?: readonly string[]) => string;

export interface StageRouterOptions {
  readonly verifySigned?: VerifySigned | undefined;
  readonly maxCachedBuilds?: number | undefined;
  readonly activePaths?: (() => ReadonlySet<string>) | undefined;
  readonly nowMs?: (() => number) | undefined;
  readonly runOpenCheck?: RunCommand | undefined;
}

const defaultMaxCachedBuilds = 3;
const staleStagingAgeMs = 60 * 60 * 1000;
const buildKeyPattern = /^[0-9a-f]{24}$/u;

/** Durable cache root outside `target/` and `/tmp` so each build is staged once at a fixed path. */
export function defaultRouterStageCacheRoot(
  environment: NodeJS.ProcessEnv = process.env,
  home: string = realOwnerHome(),
): string {
  return resolve(
    join(
      environment["XDG_CACHE_HOME"] || join(home, ".cache"),
      "switchboard-preview",
      "router-bins",
    ),
  );
}

function stagedBuildKey(binaries: RouterBinaries): string {
  return sha512(
    `${binaries.codexRouter.sha512}:${binaries.agentCollaboration.sha512}:${binaries.previewRouterHost.sha512}`,
  ).slice(0, 24);
}

function stagedReceipt(receipt: BuildReceipt, binaries: RouterBinaries): BuildReceipt {
  return buildReceiptSchema.parse({
    ...receipt,
    routerBinaryPath: binaries.previewRouterHost.path,
    routerBinaryInode: inodeOf(binaries.previewRouterHost.path),
    expectedRouterBinarySha512: binaries.previewRouterHost.sha512,
    cliBinaryPath: binaries.agentCollaboration.path,
    cliBinaryInode: inodeOf(binaries.agentCollaboration.path),
    cliBinarySha512: binaries.agentCollaboration.sha512,
  });
}

function verifyCachedBuild(
  directory: string,
  binaries: RouterBinaries,
  verifySigned: VerifySigned,
): RouterBinaries | undefined {
  const dirEntry = lstatSync(directory, { throwIfNoEntry: false });
  if (
    !dirEntry?.isDirectory() ||
    dirEntry.uid !== userInfo().uid ||
    (dirEntry.mode & 0o7777) !== 0o700
  )
    return undefined;
  const checkOne = (
    name: string,
    source: Binary,
    expectedIdentifiers: readonly string[],
  ): Binary | undefined => {
    const target = join(directory, name);
    const entry = lstatSync(target, { throwIfNoEntry: false });
    if (!entry?.isFile() || entry.uid !== userInfo().uid || (entry.mode & 0o7777) !== 0o700)
      return undefined;
    try {
      const verifiedPath = verifySigned(target, expectedIdentifiers);
      const stagedHash = localInspector.hash(verifiedPath);
      return stagedHash === source.sha512 ? { path: verifiedPath, sha512: stagedHash } : undefined;
    } catch {
      return undefined;
    }
  };
  const codexRouter = checkOne("codex-router", binaries.codexRouter, routerIdentifiers);
  const agentCollaboration = checkOne(
    "agent-collaboration",
    binaries.agentCollaboration,
    collaborationIdentifiers,
  );
  const previewRouterHost = checkOne(
    "preview-router-host",
    binaries.previewRouterHost,
    hostIdentifiers,
  );
  if (!codexRouter || !agentCollaboration || !previewRouterHost) return undefined;
  return { codexRouter, agentCollaboration, previewRouterHost };
}

function isOpenFromLsofResult(result: {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly error?: Error | undefined;
}): boolean {
  if (result.error || result.status === null) return true;
  // On macOS, `lsof -w -Fn -- a b c` exits 1 with empty stderr when any listed file is closed
  // even though other listed files ARE open and printed on stdout. Check stdout first.
  if (/^n/mu.test(result.stdout)) return true;
  if (result.status === 0) return false;
  if (result.status === 1 && result.stderr.trim() === "") return false;
  return true;
}

function isBuildInUse(
  directory: string,
  activePaths?: () => ReadonlySet<string>,
  runOpenCheck?: RunCommand,
): boolean {
  if (activePaths) {
    for (const active of activePaths()) {
      if (active === directory || active.startsWith(`${directory}${sep}`)) return true;
    }
    return false;
  }
  const files = [
    join(directory, "codex-router"),
    join(directory, "agent-collaboration"),
    join(directory, "preview-router-host"),
  ].filter(existsSync);
  if (files.length === 0) return false;
  if (runOpenCheck) {
    try {
      return isOpenFromLsofResult(runOpenCheck(directory, "lsof", ["-w", "-Fn", "--", ...files]));
    } catch {
      return true;
    }
  }
  return isOpenFromLsofResult(
    spawnSync("lsof", ["-w", "-Fn", "--", ...files], {
      encoding: "utf8",
      timeout: 2000,
    }),
  );
}

function pruneStagedBuilds(
  cacheRoot: string,
  keepDir: string,
  maxCachedBuilds: number,
  nowMs: number,
  activePaths?: () => ReadonlySet<string>,
  runOpenCheck?: RunCommand,
): void {
  const builds: { readonly path: string; readonly name: string; readonly mtimeMs: number }[] = [];
  for (const entry of readdirSync(cacheRoot, { withFileTypes: true })) {
    const entryPath = join(cacheRoot, entry.name);
    if (entry.name.startsWith(".evict-")) {
      try {
        rmSync(entryPath, { recursive: true, force: true });
      } catch {
        // Another preview may be removing the same directory.
      }
      continue;
    }
    if (entry.name.startsWith(".staging-")) {
      const stat = lstatSync(entryPath, { throwIfNoEntry: false });
      if (stat && nowMs - stat.mtimeMs > staleStagingAgeMs) {
        try {
          rmSync(entryPath, { recursive: true, force: true });
        } catch {
          // Best-effort cleanup of stale staging temp dirs.
        }
      }
      continue;
    }
    if (!entry.isDirectory() || !buildKeyPattern.test(entry.name)) continue;
    const stat = lstatSync(entryPath, { throwIfNoEntry: false });
    if (stat) builds.push({ path: entryPath, name: entry.name, mtimeMs: stat.mtimeMs });
  }
  builds.sort((a, b) => b.mtimeMs - a.mtimeMs || (a.name < b.name ? 1 : -1));
  const kept = new Set<string>([keepDir]);
  const inactive: { readonly path: string }[] = [];
  for (const entry of builds) {
    if (kept.has(entry.path)) continue;
    if (isBuildInUse(entry.path, activePaths, runOpenCheck)) kept.add(entry.path);
    else inactive.push(entry);
  }
  for (const entry of inactive) {
    if (kept.size < maxCachedBuilds) {
      kept.add(entry.path);
      continue;
    }
    try {
      rmSync(entry.path, { recursive: true, force: true });
    } catch {
      // Best-effort eviction; another process may have removed or locked it.
    }
  }
}

function isAlreadyExistsError(error: unknown): boolean {
  return (
    error instanceof Error &&
    "code" in error &&
    (error.code === "EEXIST" || error.code === "ENOTEMPTY" || error.code === "ENOTDIR")
  );
}

/**
 * Stages the three signed Router executables once per unique build inside a durable private cache
 * outside `target/`, reusing the exact files across runs so macOS does not re-verify new copies
 * while remaining immune to concurrent `target/debug` evictions (such as `mbx gc --automatic`).
 */
export function stageRouterBinaries(
  build: RouterBuild,
  cacheRoot: string = defaultRouterStageCacheRoot(),
  options: StageRouterOptions = {},
): RouterBuild {
  const verifySigned = options.verifySigned ?? requireSigned;
  const maxCachedBuilds = options.maxCachedBuilds ?? defaultMaxCachedBuilds;
  if (!Number.isInteger(maxCachedBuilds) || maxCachedBuilds < 1)
    throw new Error("maxCachedBuilds must be an integer >= 1");
  const nowMs = options.nowMs ?? runtimeClock.wallNow;

  mkdirSync(cacheRoot, { recursive: true, mode: 0o700 });
  chmodSync(cacheRoot, 0o700);
  const root = realpathSync(cacheRoot);
  const key = stagedBuildKey(build.binaries);
  const buildDir = join(root, key);

  const touchAndFinalize = (binaries: RouterBinaries): RouterBuild => {
    const now = new Date(nowMs());
    utimesSync(buildDir, now, now);
    pruneStagedBuilds(
      root,
      buildDir,
      maxCachedBuilds,
      now.getTime(),
      options.activePaths,
      options.runOpenCheck,
    );
    return {
      checkout: build.checkout,
      binaries,
      receipt: stagedReceipt(build.receipt, binaries),
    };
  };

  const reused = verifyCachedBuild(buildDir, build.binaries, verifySigned);
  if (reused) return touchAndFinalize(reused);
  const hadCorruptBuild = lstatSync(buildDir, { throwIfNoEntry: false }) !== undefined;

  const tmpDir = join(root, `.staging-${key}-${requestIdentity()}`);
  mkdirSync(tmpDir, { mode: 0o700 });
  chmodSync(tmpDir, 0o700);
  try {
    const copyAndVerify = (
      name: string,
      source: Binary,
      expectedIdentifiers: readonly string[],
    ): void => {
      const destination = join(tmpDir, name);
      copyFileSync(source.path, destination);
      chmodSync(destination, 0o700);
      const verifiedPath = verifySigned(destination, expectedIdentifiers);
      const stagedHash = localInspector.hash(verifiedPath);
      if (stagedHash !== source.sha512)
        throw new Error(`staged binary ${name} sha512 mismatch after copying from ${source.path}`);
    };
    copyAndVerify("codex-router", build.binaries.codexRouter, routerIdentifiers);
    copyAndVerify(
      "agent-collaboration",
      build.binaries.agentCollaboration,
      collaborationIdentifiers,
    );
    copyAndVerify("preview-router-host", build.binaries.previewRouterHost, hostIdentifiers);

    if (hadCorruptBuild) {
      const evictDir = join(root, `.evict-${key}-${requestIdentity()}`);
      try {
        renameSync(buildDir, evictDir);
        rmSync(evictDir, { recursive: true, force: true });
      } catch (error) {
        if (!(error instanceof Error && "code" in error && error.code === "ENOENT")) throw error;
      }
    }
    try {
      renameSync(tmpDir, buildDir);
    } catch (error) {
      if (!isAlreadyExistsError(error)) throw error;
      rmSync(tmpDir, { recursive: true, force: true });
      const raced = verifyCachedBuild(buildDir, build.binaries, verifySigned);
      if (!raced)
        throw new Error(`concurrent staging at ${buildDir} failed verification`, { cause: error });
      return touchAndFinalize(raced);
    }
  } catch (error) {
    rmSync(tmpDir, { recursive: true, force: true });
    throw error;
  }

  const published: RouterBinaries = {
    codexRouter: {
      path: join(buildDir, "codex-router"),
      sha512: build.binaries.codexRouter.sha512,
    },
    agentCollaboration: {
      path: join(buildDir, "agent-collaboration"),
      sha512: build.binaries.agentCollaboration.sha512,
    },
    previewRouterHost: {
      path: join(buildDir, "preview-router-host"),
      sha512: build.binaries.previewRouterHost.sha512,
    },
  };
  return touchAndFinalize(published);
}

export interface WebsiteBuild {
  readonly checkout: Checkout;
  readonly signInHost: string;
}

/** Build missing or stale website output before starting Sign-in. */
export function findWebsite(options: {
  readonly switchboardDir: string;
  readonly say?: (message: string) => void;
  readonly allowDirty: boolean;
  readonly run?: RunCommand;
  readonly modifiedAt?: (file: string) => number | undefined;
}): WebsiteBuild {
  const modifiedAt =
    options.modifiedAt ??
    ((file: string) => {
      const entry = statSync(file, { throwIfNoEntry: false });
      return entry?.isFile() ? entry.mtimeMs : undefined;
    });
  const { switchboardDir, allowDirty } = options;
  const run = trackedStatus(options.run ?? runBuildCommand);
  const { commit, dirty } = checkout(switchboardDir, run);
  if (dirty && !allowDirty)
    throw new Error("the website checkout has uncommitted changes; pass --allow-dirty");
  const signInHost = join(
    switchboardDir,
    "packages/sign-in-host-node/dist/cli/sign-in-host-node.js",
  );
  const committedAt = z
    .string()
    .regex(/^\d+$/u)
    .parse(checked("git", run(switchboardDir, "git", ["log", "-1", "--format=%ct"])).trim());
  const builtAt = modifiedAt(signInHost);
  if (builtAt === undefined || builtAt < Number(committedAt) * 1000) {
    const reason = builtAt === undefined ? "missing dist" : "dist older than HEAD";
    options.say?.(`building website (@agent-collaboration/sign-in-host-node) — reason: ${reason}`);
    checked(
      "website build",
      run(switchboardDir, "pnpm", [
        "--filter",
        "@agent-collaboration/sign-in-host-node...",
        "build",
      ]),
    );
  } else options.say?.("reusing website build");
  if (modifiedAt(signInHost) === undefined) throw new Error("missing website build output");
  return {
    signInHost,
    checkout: {
      directory: switchboardDir,
      commit,
      dirty,
    },
  };
}

export function saveBuildReceipt(stateDirectory: string, receipt: BuildReceipt): string {
  const file = join(stateDirectory, "build-receipt.json");
  saveRecord(file, buildReceiptSchema.parse(receipt));
  readJson(file, buildReceiptSchema);
  return file;
}
