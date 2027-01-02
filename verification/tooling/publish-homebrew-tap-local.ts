import { createHash } from "node:crypto";
import { chmodSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";
import { runChecked, runProcess, type CommandRunner } from "./process-command.ts";
import { parseReleaseKind, verifyReleaseRef } from "./validate-release-ref.ts";
import { updateFormulaFile } from "./update-homebrew-formula.ts";

export const repository = "ShravanSunder/codex-router";
export const tapName = "shravansunder/taps";
export const formulaName = `${tapName}/codex-router`;
export const formulaRelativePath = "Formula/codex-router.rb";
export const installedExecutables = ["codex-router", "agent-collaboration", "agent-sessions"];
export class PublishError extends Error {}

export function workspaceVersion(cargoText: string): string {
  const match =
    /^\[workspace\.package\]\s*$(?:\n(?!\[).*)*?\nversion = "([0-9]+\.[0-9]+\.[0-9]+)"/m.exec(
      cargoText,
    );
  if (match?.[1] === undefined)
    throw new PublishError("Cargo.toml has no [workspace.package] version");
  return match[1];
}

export function releaseAssetName(version: string): string {
  return `codex-router-v${version}-aarch64-apple-darwin.tar.gz`;
}

export function publishedAssetSha256(release: unknown, assetName: string): string {
  const parsed = z.object({ assets: z.array(z.unknown()) }).safeParse(release);
  if (!parsed.success) throw new PublishError("release response has no assets");
  for (const asset of parsed.data.assets) {
    const candidate = z
      .object({ name: z.unknown().optional(), digest: z.unknown().optional() })
      .safeParse(asset);
    if (!candidate.success || candidate.data.name !== assetName) continue;
    const digest = candidate.data.digest;
    const match = typeof digest === "string" ? /^sha256:([0-9a-f]{64})$/.exec(digest) : null;
    if (match?.[1] === undefined || match[0] !== digest)
      throw new PublishError(`${assetName} has no sha256 digest`);
    return match[1];
  }
  throw new PublishError(`release has no asset named ${assetName}`);
}

export function verifyTaggedCommit(
  repositoryRoot: string,
  tag: string,
  runner: CommandRunner = runProcess,
  options: { releaseKind?: "normal" | "hotfix"; baseTag?: string } = {},
): string {
  try {
    return verifyReleaseRef(
      {
        repositoryRoot,
        tag,
        releaseKind: options.releaseKind ?? "normal",
        baseTag: options.baseTag ?? "",
        fetchOrigin: true,
        dryRun: false,
        requireHeadMatch: false,
      },
      (args, cwd) => runner(["git", ...args], { cwd }),
    ).sourceCommit;
  } catch (error) {
    throw new PublishError(error instanceof Error ? error.message : String(error), {
      cause: error,
    });
  }
}

export function downloadVerifiedAsset(
  tag: string,
  directory: string,
  runner: CommandRunner = runProcess,
): string {
  const assetName = releaseAssetName(tag.slice(1));
  const release: unknown = JSON.parse(
    runChecked(["gh", "api", `repos/${repository}/releases/tags/${tag}`], {}, runner),
  );
  const expected = publishedAssetSha256(release, assetName);
  runChecked(
    [
      "gh",
      "release",
      "download",
      tag,
      "--repo",
      repository,
      "--pattern",
      assetName,
      "--dir",
      directory,
    ],
    {},
    runner,
  );
  const actual = createHash("sha256")
    .update(readFileSync(join(directory, assetName)))
    .digest("hex");
  if (actual !== expected)
    throw new PublishError(`${assetName} sha256 ${actual} does not match release ${expected}`);
  return actual;
}

export function prepareTap(tapPath: string, runner: CommandRunner = runProcess): void {
  if (runChecked(["git", "status", "--porcelain"], { cwd: tapPath }, runner))
    throw new PublishError(`tap checkout ${tapPath} has uncommitted changes`);
  runChecked(["git", "fetch", "--quiet", "origin"], { cwd: tapPath }, runner);
  runChecked(["git", "merge", "--ff-only", "--quiet", "origin/main"], { cwd: tapPath }, runner);
  if (
    runChecked(["git", "rev-parse", "HEAD"], { cwd: tapPath }, runner) !==
    runChecked(["git", "rev-parse", "origin/main"], { cwd: tapPath }, runner)
  )
    throw new PublishError(`tap checkout ${tapPath} is not at origin/main`);
}

export function releaseSignatureProblem(details: string, executable: string): string | undefined {
  const lines = new Set(details.split(/\r?\n/));
  if (!lines.has(`Identifier=dev.shravansunder.${executable}`))
    return `${executable} is not signed as dev.shravansunder.${executable}`;
  if (!lines.has("TeamIdentifier=974QD84WVC"))
    return `${executable} is not signed by team 974QD84WVC`;
  return undefined;
}

export function unexpectedLinkageLibraries(otoolOutput: string): readonly string[] {
  const nonEmptyLines = otoolOutput.split(/\r?\n/).filter((line) => line.trim().length > 0);
  const header = nonEmptyLines[0]?.trim();
  if (nonEmptyLines.length < 2 || header === undefined || !header.endsWith(":")) {
    throw new PublishError("otool -L output is missing a Mach-O header or linked libraries");
  }
  const unexpected: string[] = [];
  for (const rawLine of nonEmptyLines.slice(1)) {
    const libraryPath = rawLine
      .trimEnd()
      .replace(/(?:^|\s+)\([^)]*\)$/, "")
      .trim();
    if (libraryPath.length === 0) {
      throw new PublishError(`otool -L output contains an empty library entry: ${rawLine.trim()}`);
    }
    const isSystemPrefix =
      libraryPath.startsWith("/usr/lib/") || libraryPath.startsWith("/System/Library/");
    const hasTraversal = libraryPath
      .split("/")
      .some((segment) => segment === ".." || segment === ".");
    if (!isSystemPrefix || hasTraversal) {
      unexpected.push(libraryPath);
    }
  }
  return unexpected;
}

export function validateStagedRelease(
  version: string,
  archivePath: string,
  runner: CommandRunner = runProcess,
): void {
  runChecked(["brew", "style", formulaName], {}, runner);
  runChecked(["brew", "audit", "--strict", formulaName], {}, runner);
  const stagingDirectory = mkdtempSync(join(tmpdir(), "codex-router-staged-"));
  chmodSync(stagingDirectory, 0o700);
  try {
    runChecked(["tar", "-xzf", archivePath, "-C", stagingDirectory], {}, runner);
    for (const executable of installedExecutables) {
      const binary = join(stagingDirectory, executable);
      if (!runChecked(["file", binary], {}, runner).includes("Mach-O 64-bit executable arm64")) {
        throw new PublishError(`staged ${executable} is not an arm64 Mach-O executable`);
      }
      runChecked(["codesign", "--verify", "--strict", "--verbose=2", binary], {}, runner);
      const details = runner(["codesign", "-dv", "--verbose=2", binary], {});
      if (details.status !== 0) {
        throw new PublishError(
          `codesign -dv failed for staged ${executable} (exit ${details.status}): ${details.stderr.trim()}`,
        );
      }
      const problem = releaseSignatureProblem(details.stderr, executable);
      if (problem !== undefined) {
        throw new PublishError(
          `staged archive contains a binary with the wrong signature: ${problem}`,
        );
      }
      const linkageOutput = runChecked(["otool", "-L", binary], {}, runner);
      const unexpected = unexpectedLinkageLibraries(linkageOutput);
      if (unexpected.length > 0) {
        throw new PublishError(
          `staged ${executable} links non-system libraries: ${unexpected.join(", ")}`,
        );
      }
      const reported = runChecked([binary, "--version"], {}, runner);
      if (reported !== `${executable} ${version}`) {
        throw new PublishError(
          `staged archive reported '${reported}', expected ${executable} ${version}`,
        );
      }
    }
  } finally {
    rmSync(stagingDirectory, { recursive: true, force: true });
  }
}

export function commitAndPushFormula(
  tapPath: string,
  version: string,
  push: boolean,
  runner: CommandRunner = runProcess,
): string {
  runChecked(["git", "add", "--", formulaRelativePath], { cwd: tapPath }, runner);
  const staged = runChecked(["git", "diff", "--cached", "--name-only"], { cwd: tapPath }, runner);
  if (!staged) return "already published";
  if (staged !== formulaRelativePath)
    throw new PublishError(`tap update staged unexpected paths: ${staged}`);
  runChecked(
    ["git", "commit", "--quiet", "-m", `codex-router ${version}`],
    { cwd: tapPath },
    runner,
  );
  if (!push) return "committed locally, not pushed (--no-push)";
  if (
    runner(["git", "push", "--quiet", "origin", "HEAD:main"], { cwd: tapPath, inherit: true })
      .status === 0
  )
    return "pushed";
  runChecked(["git", "fetch", "--quiet", "origin"], { cwd: tapPath }, runner);
  const published = runChecked(
    ["git", "show", `origin/main:${formulaRelativePath}`],
    { cwd: tapPath },
    runner,
  );
  if (published !== readFileSync(join(tapPath, formulaRelativePath), "utf8").trim())
    throw new PublishError("push rejected and origin/main holds a different formula");
  runChecked(["git", "reset", "--soft", "--quiet", "origin/main"], { cwd: tapPath }, runner);
  return "already published by CI";
}

export function main(): number {
  if (process.argv.slice(2).some((argument) => argument === "--help" || argument === "-h")) {
    console.log(
      "usage: publish-homebrew-tap-local.ts [--version VERSION] [--release-kind normal|hotfix] [--base-tag vVERSION] [--no-push]",
    );
    return 0;
  }
  const { values } = parseArgs({
    options: {
      "release-kind": { type: "string", default: "normal" },
      "base-tag": { type: "string", default: "" },
      version: { type: "string" },
      "no-push": { type: "boolean", default: false },
    },
  });
  const repositoryRoot = resolve(import.meta.dirname, "../..");
  let tapPath: string | undefined;
  let formulaWritten = false;
  let downloadDirectory: string | undefined;
  try {
    const version =
      values.version || workspaceVersion(readFileSync(join(repositoryRoot, "Cargo.toml"), "utf8"));
    const tag = `v${version}`;
    const commit = verifyTaggedCommit(repositoryRoot, tag, runProcess, {
      releaseKind: parseReleaseKind(values["release-kind"]),
      baseTag: values["base-tag"],
    });
    tapPath = runChecked(["brew", "--repository", tapName]);
    downloadDirectory = mkdtempSync(join(tmpdir(), "codex-router-release-"));
    chmodSync(downloadDirectory, 0o700);
    const sha256 = downloadVerifiedAsset(tag, downloadDirectory);
    prepareTap(tapPath);
    formulaWritten = updateFormulaFile(join(tapPath, formulaRelativePath), {
      version,
      sha256,
      sourceCommit: commit,
    });
    runChecked(["ruby", "-c", join(tapPath, formulaRelativePath)]);
    validateStagedRelease(version, join(downloadDirectory, releaseAssetName(version)));
    const outcome = commitAndPushFormula(tapPath, version, !values["no-push"]);
    console.log(
      `codex-router ${version}: ${outcome}; validated formula and staged binaries without modifying installed Homebrew binaries.`,
    );
    console.log(
      "Installed Homebrew binaries and the running production Router were not modified; run `brew update && brew upgrade codex-router` and restart separately when ready.",
    );
    return 0;
  } catch (error) {
    if (formulaWritten && tapPath !== undefined) {
      if (
        runProcess(["git", "checkout", "HEAD", "--", formulaRelativePath], {
          cwd: tapPath,
          inherit: true,
        }).status !== 0
      )
        console.error(`could not restore ${join(tapPath, formulaRelativePath)}`);
    }
    console.error(`publish failed: ${error instanceof Error ? error.message : String(error)}`);
    return 1;
  } finally {
    if (downloadDirectory !== undefined) {
      rmSync(downloadDirectory, { recursive: true, force: true });
    }
  }
}

if (import.meta.main) process.exitCode = main();
