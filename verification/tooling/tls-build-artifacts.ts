/**
 * Target exclusion for production builds (pq-cryptography/DEL-03 N3, F6).
 *
 * A package graph cannot see build targets, so exclusion of the provider owner's negative
 * control is proven from Cargo's own `--message-format=json-render-diagnostics` output of the
 * actual production build. The JSON lines must be one complete successful build: every line
 * parses, `build-finished` is last and successful, and every expected root package and the
 * owner's library were built in it. Any owner artifact that is a test or bench target, or
 * built with `profile.test`, fails, as does any target named after the negative control.
 *
 * Node built-ins only, so a release checkout can run it before `pnpm install`.
 */
import { runUngatedProcess, type CommandRunner } from "./ungated-process.ts";

export const providerOwnerPackage = "switchboard-outbound-tls";
export const negativeControlTarget = "foreign_provider_preinstalled";

interface CompilerArtifact {
  readonly package_id: string;
  readonly target: { readonly name: string; readonly kind: readonly string[] };
  readonly profile?: { readonly test?: boolean };
}

function isCompilerArtifact(
  message: Record<string, unknown>,
): message is Record<string, unknown> & CompilerArtifact {
  const target = message["target"] as { name?: unknown; kind?: unknown } | undefined;
  return (
    typeof message["package_id"] === "string" &&
    typeof target?.name === "string" &&
    Array.isArray(target.kind) &&
    target.kind.every((kind) => typeof kind === "string")
  );
}

/** Workspace package id → name, from `cargo metadata --no-deps`. */
export function workspacePackageNames(
  runner: CommandRunner = runUngatedProcess,
): Map<string, string> {
  const result = runner(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
    {},
  );
  if (result.status !== 0)
    throw new Error(`cargo metadata exited ${result.status}: ${result.stderr}`);
  const metadata = JSON.parse(result.stdout) as { packages: { id: string; name: string }[] };
  return new Map(metadata.packages.map((pkg) => [pkg.id, pkg.name]));
}

/**
 * Checks one production build's JSON lines. `packageNames` maps the workspace's package ids
 * to names; `expectedRoots` are the packages the build was asked for. Returns a summary.
 */
export function checkProductionBuildArtifacts(
  jsonLines: string,
  packageNames: ReadonlyMap<string, string>,
  expectedRoots: readonly string[],
): string {
  if (expectedRoots.length === 0) throw new Error("a production build names at least one root");
  let finished: boolean | undefined;
  let artifacts = 0;
  const builtRoots = new Set<string>();
  let ownerLibrary = false;
  const lines = jsonLines.split("\n");
  for (const [index, line] of lines.entries()) {
    if (line.trim() === "") continue;
    let message: Record<string, unknown>;
    try {
      message = JSON.parse(line) as Record<string, unknown>;
    } catch (cause) {
      throw new Error(`Cargo JSON line ${index + 1} does not parse (truncated build output?)`, {
        cause,
      });
    }
    if (typeof message["reason"] !== "string")
      throw new Error(`Cargo JSON line ${index + 1} has no reason`);
    if (finished !== undefined) throw new Error("Cargo emitted a message after build-finished");
    if (message["reason"] === "build-finished") {
      finished = message["success"] === true;
      continue;
    }
    if (message["reason"] !== "compiler-artifact") continue;
    if (!isCompilerArtifact(message))
      throw new Error(`Cargo JSON line ${index + 1} is a malformed compiler-artifact`);
    artifacts++;
    const name = packageNames.get(message.package_id);
    if (message.target.name === negativeControlTarget)
      throw new Error(`production build compiled the ${negativeControlTarget} negative control`);
    if (name === undefined) continue;
    const testHarness =
      message.target.kind.some((kind) => kind === "test" || kind === "bench") ||
      message.profile?.test === true;
    if (name === providerOwnerPackage && testHarness)
      throw new Error(
        `production build compiled ${providerOwnerPackage} test target ${message.target.name}`,
      );
    if (name === providerOwnerPackage && message.target.kind.includes("lib")) ownerLibrary = true;
    if (
      expectedRoots.includes(name) &&
      !testHarness &&
      message.target.kind.some((kind) => kind === "bin" || kind === "lib")
    )
      builtRoots.add(name);
  }
  if (finished === undefined)
    throw new Error("Cargo JSON lines end without build-finished (truncated build output?)");
  if (!finished) throw new Error("Cargo reported a failed build");
  if (artifacts === 0) throw new Error("Cargo JSON lines contain no compiler artifacts");
  const missing = expectedRoots.filter((root) => !builtRoots.has(root));
  if (missing.length > 0)
    throw new Error(`Cargo JSON lines are not a build of ${missing.join(", ")}`);
  if (!ownerLibrary)
    throw new Error(`Cargo JSON lines do not build the ${providerOwnerPackage} library`);
  return `Production build of ${expectedRoots.join(", ")}: ${artifacts} artifacts, no ${providerOwnerPackage} test target`;
}
