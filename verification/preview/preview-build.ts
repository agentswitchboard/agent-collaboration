import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { runtimeClock, saveRecord } from "../observations/runtime/runtime-plan.ts";
import { assertTlsProviderGraph, runGatedBuild } from "../tooling/assert-tls-provider-graph.ts";
import {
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

/**
 * Stops before macOS would: every unsigned program it meets opens a "Verifying" window that takes
 * the owner's focus. Reads the signature and never runs the program.
 */
export function requireSigned(executable: string): string {
  const verified = spawnSync("/usr/bin/codesign", ["--verify", "--strict", executable], {
    encoding: "utf8",
  });
  const shown = spawnSync("/usr/bin/codesign", ["-dv", executable], { encoding: "utf8" });
  if (
    verified.status !== 0 ||
    shown.status !== 0 ||
    !shown.stderr.split("\n").includes(`TeamIdentifier=${developerTeam}`)
  )
    throw new Error(`${executable} is not signed by team ${developerTeam}; it was not started`);
  return executable;
}

export const previewHostBuild = [
  "cargo",
  "build",
  "-p",
  "codex-router-debug-hosts",
  "--features",
  "local-central-debug-host",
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

/** What Cargo reads of this checkout: the commit, and every change that is not in it. */
export function sourceDigest(routerDir: string, run: RunCommand): string {
  const inputs = ["Cargo.toml", "Cargo.lock", ".cargo", "crates", "providers", "agent-skills"];
  const git = (...args: string[]): string => checked("git", run(routerDir, "git", args));
  const untracked = git("ls-files", "--others", "--exclude-standard", "-z", "--", ...inputs)
    .split("\0")
    .filter((name) => name !== "");
  return sha512(
    JSON.stringify([
      git("rev-parse", "HEAD"),
      git("diff", "HEAD", "--binary", "--", ...inputs),
      ...untracked.map((name) => [name, sha512(readFileSync(join(routerDir, name)))]),
    ]),
  );
}

export function signedBinary(path: string): Binary {
  return { path: requireSigned(path), sha512: localInspector.hash(path) };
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

function reusableBuild(file: string, digest: string): CachedBuild | undefined {
  if (!existsSync(file)) return undefined;
  const cached = cachedBuildSchema.safeParse(JSON.parse(readFileSync(file, "utf8")));
  if (!cached.success || cached.data.sourceDigest !== digest) return undefined;
  const { receipt, codexRouter } = cached.data;
  const unchanged =
    [codexRouter.path, receipt.routerBinaryPath, receipt.cliBinaryPath].every(existsSync) &&
    inodeOf(receipt.routerBinaryPath) === receipt.routerBinaryInode &&
    localInspector.hash(receipt.routerBinaryPath) === receipt.expectedRouterBinarySha512 &&
    localInspector.hash(receipt.cliBinaryPath) === receipt.cliBinarySha512 &&
    localInspector.hash(codexRouter.path) === codexRouter.sha512;
  return unchanged ? cached.data : undefined;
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
  for (const built of [routerReceipt.routerBinaryPath, routerReceipt.cliBinaryPath, host])
    requireSigned(built);
  if (
    localInspector.hash(routerReceipt.routerBinaryPath) !== routerReceipt.expectedRouterBinarySha512
  )
    throw new Error("the preview Host's build replaced codex-router");
  if (sourceDigest(routerDir, run) !== digest)
    throw new Error("the Router's sources changed during the build; run the command again");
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
  readonly allowDirty: boolean;
  readonly run?: RunCommand;
}): RouterBuild {
  const { routerDir, reuseBuilt, allowDirty } = options;
  const run = trackedStatus(options.run ?? runBuildCommand);
  const { commit, dirty } = checkout(routerDir, run);
  if (dirty && !allowDirty)
    throw new Error("the Router checkout has uncommitted changes; pass --allow-dirty");
  const cacheFile = join(routerDir, "target/debug/preview-build.json");
  const reused = reuseBuilt ? reusableBuild(cacheFile, sourceDigest(routerDir, run)) : undefined;
  const build = reused ?? buildAndSign(routerDir, allowDirty, run);
  if (reused === undefined) {
    rmSync(cacheFile, { force: true });
    writeFileSync(cacheFile, `${JSON.stringify(build, null, 2)}\n`, { mode: 0o600 });
  }
  return {
    checkout: { directory: routerDir, commit, dirty },
    receipt: { ...build.receipt, routerDirty: dirty || build.receipt.routerDirty },
    binaries: {
      codexRouter: signedBinary(build.codexRouter.path),
      agentCollaboration: signedBinary(build.receipt.cliBinaryPath),
      previewRouterHost: signedBinary(build.receipt.routerBinaryPath),
    },
  };
}

export interface WebsiteBuild {
  readonly checkout: Checkout;
  readonly signInHost: string;
}

/** Build missing or stale website output before starting Sign-in. */
export function findWebsite(options: {
  readonly switchboardDir: string;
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
  if (builtAt === undefined || builtAt < Number(committedAt) * 1000)
    checked(
      "website build",
      run(switchboardDir, "pnpm", [
        "--filter",
        "@agent-collaboration/sign-in-host-node...",
        "build",
      ]),
    );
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
