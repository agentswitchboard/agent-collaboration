import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { runtimeClock, saveRecord } from "../observations/runtime/runtime-plan.ts";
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

/**
 * Copies the three signed Router executables into an isolated per-run directory so concurrent
 * `target/debug` evictions (such as `mbx gc --automatic`) cannot delete binaries mid-preview.
 */
export function stageRouterBinaries(
  build: RouterBuild,
  stageDirectory: string,
  verifySigned: (
    executable: string,
    expectedIdentifiers?: readonly string[],
  ) => string = requireSigned,
): RouterBuild {
  mkdirSync(stageDirectory, { recursive: true, mode: 0o700 });
  chmodSync(stageDirectory, 0o700);
  const directory = realpathSync(stageDirectory);

  const stageOne = (
    name: string,
    source: Binary,
    expectedIdentifiers: readonly string[],
  ): Binary => {
    const destination = join(directory, name);
    rmSync(destination, { force: true });
    copyFileSync(source.path, destination);
    chmodSync(destination, 0o700);
    try {
      const verifiedPath = verifySigned(destination, expectedIdentifiers);
      const stagedHash = localInspector.hash(verifiedPath);
      if (stagedHash !== source.sha512)
        throw new Error(`staged binary ${name} sha512 mismatch after copying from ${source.path}`);
      return { path: verifiedPath, sha512: stagedHash };
    } catch (error) {
      rmSync(destination, { force: true });
      throw error;
    }
  };

  const codexRouter = stageOne("codex-router", build.binaries.codexRouter, routerIdentifiers);
  const agentCollaboration = stageOne(
    "agent-collaboration",
    build.binaries.agentCollaboration,
    collaborationIdentifiers,
  );
  const previewRouterHost = stageOne(
    "preview-router-host",
    build.binaries.previewRouterHost,
    hostIdentifiers,
  );
  const receipt = buildReceiptSchema.parse({
    ...build.receipt,
    routerBinaryPath: previewRouterHost.path,
    routerBinaryInode: inodeOf(previewRouterHost.path),
    expectedRouterBinarySha512: previewRouterHost.sha512,
    cliBinaryPath: agentCollaboration.path,
    cliBinaryInode: inodeOf(agentCollaboration.path),
    cliBinarySha512: agentCollaboration.sha512,
  });
  return {
    checkout: build.checkout,
    binaries: { codexRouter, agentCollaboration, previewRouterHost },
    receipt,
  };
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
