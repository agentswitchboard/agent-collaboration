import { execFileSync } from "node:child_process";
import { randomUUIDv7 } from "node:crypto";
import {
  closeSync,
  fchmodSync,
  openSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { parse as parseToml } from "smol-toml";
import { z } from "zod";
import { compareSemver, highestReleaseTag, parseStrictSemver } from "./validate-release-ref.ts";
import {
  classifyLockfileChange,
  classifyWorkspaceManifestChange,
  memberInheritsWorkspaceVersion,
} from "./workspace-version-change.ts";

const manifestSchema = z.object({
  workspace: z.object({
    members: z.array(z.string()).min(1),
    package: z.object({ version: z.string() }),
  }),
});
const memberSchema = z.object({
  package: z.object({
    name: z.string().min(1),
    version: z.union([z.string(), z.object({ workspace: z.literal(true) })]),
  }),
});
const lockSchema = z.object({
  package: z.array(
    z.object({
      name: z.string(),
      version: z.string(),
      source: z.string().optional(),
      dependencies: z.array(z.string()).optional(),
    }),
  ),
});
const observationSchema = z.object({ "x-router-version": z.string() });
const snapshotPath =
  "crates/collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json";

function inheritingMembers(root: string, members: readonly string[]): Set<string> {
  const names = new Set<string>();
  for (const member of members) {
    const manifest = readFileSync(join(root, member, "Cargo.toml"), "utf8");
    const { name } = memberSchema.parse(parseToml(manifest)).package;
    if (memberInheritsWorkspaceVersion(manifest)) names.add(name);
  }
  if (!names.size) throw new Error("No workspace members inherit the release version");
  return names;
}

function checkLock(lock: string, names: ReadonlySet<string>, version: string): void {
  const missing = new Set(names);
  for (const entry of lockSchema.parse(parseToml(lock)).package) {
    if (entry.source !== undefined || !names.has(entry.name)) continue;
    if (!missing.delete(entry.name))
      throw new Error(`Duplicate local Cargo.lock package ${entry.name}`);
    if (entry.version !== version)
      throw new Error(`Cargo.lock ${entry.name} is ${entry.version}, expected ${version}`);
  }
  if (missing.size)
    throw new Error(`Missing local Cargo.lock packages: ${[...missing].join(", ")}`);
}

function checkSnapshot(snapshot: string, version: string): void {
  if (observationSchema.parse(JSON.parse(snapshot))["x-router-version"] !== version)
    throw new Error(`Expected x-router-version ${version}`);
}

function checkIncrease(root: string, current: string, next: string, skipTags: boolean): void {
  const proposed = parseStrictSemver(next);
  if (compareSemver(proposed, parseStrictSemver(current)) <= 0)
    throw new Error(`Version must be strictly greater than ${current}`);
  if (skipTags) return;
  const tags = execFileSync("git", ["tag", "--list", "v*"], { cwd: root, encoding: "utf8" });
  const highest = highestReleaseTag(tags);
  if (!highest) {
    console.warn(
      "Warning: no local v<major>.<minor>.<patch> tags found; run 'git fetch --tags origin' to verify tag monotonicity against remote releases",
    );
    return;
  }
  if (compareSemver(proposed, highest.version) <= 0)
    throw new Error(`Version must be strictly greater than tag ${highest.tag}`);
}

function bumpManifest(before: string, current: string, next: string): string {
  const after = before.replace(
    /(^\[workspace\.package\][^\n]*\n(?:^(?!\[).*\n)*?^version\s*=\s*)"[^"]+"/mu,
    `$1"${next}"`,
  );
  const change = classifyWorkspaceManifestChange(before, after);
  if (
    change.kind !== "version_only" ||
    change.baseVersion !== current ||
    change.headVersion !== next
  )
    throw new Error("Expected only [workspace.package].version to change");
  return after;
}

function bumpLock(
  before: string,
  names: ReadonlySet<string>,
  current: string,
  next: string,
): string {
  const entries = lockSchema.parse(parseToml(before)).package;
  const blocks = before.split(/(?=^\[\[package\]\])/mu);
  const preamble = blocks[0]?.startsWith("[[package]]") ? "" : (blocks.shift() ?? "");
  if (entries.length !== blocks.length) throw new Error("Unexpected Cargo.lock package layout");
  const after =
    preamble +
    blocks
      .map((block, index) => {
        const entry = entries[index];
        if (!entry) throw new Error("Missing Cargo.lock package");
        for (const dependency of entry.dependencies ?? []) {
          const [name, version] = dependency.split(" ");
          if (name && names.has(name) && version === current)
            throw new Error(`Cargo.lock has version-qualified dependency ${dependency}`);
        }
        if (entry.source !== undefined || !names.has(entry.name)) return block;
        return block.replace(/^(version\s*=\s*)"[^"]+"/mu, `$1"${next}"`);
      })
      .join("");
  const change = classifyLockfileChange(before, after, names);
  if (change.kind !== "local_versions_only" || change.changedMemberVersions.size !== names.size)
    throw new Error("Expected only inheriting Cargo.lock versions to change");
  checkLock(after, names, next);
  return after;
}

function bumpSnapshot(before: string, current: string, next: string): string {
  const field = `"x-router-version":"${current}"`;
  if (before.split(field).length !== 2)
    throw new Error("Expected exactly one compact x-router-version field");
  const after = before.replace(field, `"x-router-version":"${next}"`);
  checkSnapshot(after, next);
  return after;
}

function replaceReleaseFiles(files: readonly { path: string; contents: string }[]): void {
  const staged = new Map<string, string>();
  try {
    for (const { path, contents } of files) {
      const temporary = join(dirname(path), `.${basename(path)}.${randomUUIDv7()}`);
      const descriptor = openSync(temporary, "wx", 0o600);
      staged.set(path, temporary);
      try {
        writeFileSync(descriptor, contents);
        fchmodSync(descriptor, statSync(path).mode & 0o7777);
      } finally {
        closeSync(descriptor);
      }
    }
    for (const [path, temporary] of staged) {
      renameSync(temporary, path);
      staged.delete(path);
    }
  } finally {
    for (const temporary of staged.values()) rmSync(temporary, { force: true });
  }
}

function main(): void {
  const args = process.argv.slice(2);
  const { values, positionals } = parseArgs({
    args: args[0] === "--" ? args.slice(1) : args,
    allowPositionals: true,
    options: {
      repo: { type: "string", default: resolve(import.meta.dirname, "../..") },
      check: { type: "boolean", default: false },
      "dry-run": { type: "boolean", default: false },
      "skip-tag-check": { type: "boolean", default: false },
    },
  });
  const [next] = positionals;
  if (values.check ? positionals.length !== 0 || values["dry-run"] : positionals.length !== 1)
    throw new Error(
      "Usage: set-release-version.ts [--repo DIR] (--check | VERSION [--dry-run] [--skip-tag-check])",
    );
  const root = values.repo;
  const manifestPath = join(root, "Cargo.toml");
  const lockPath = join(root, "Cargo.lock");
  const schemaPath = join(root, snapshotPath);
  const manifest = readFileSync(manifestPath, "utf8");
  const workspace = manifestSchema.parse(parseToml(manifest)).workspace;
  const current = workspace.package.version;
  parseStrictSemver(current);
  if (next !== undefined) checkIncrease(root, current, next, values["skip-tag-check"]);
  const names = inheritingMembers(root, workspace.members);
  const lock = readFileSync(lockPath, "utf8");
  const snapshot = readFileSync(schemaPath, "utf8");
  checkLock(lock, names, current);
  checkSnapshot(snapshot, current);
  if (next === undefined) {
    console.log(
      `Version ${current} matches ${names.size} inheriting packages and provider observation schema`,
    );
    return;
  }
  const nextManifest = bumpManifest(manifest, current, next);
  const nextLock = bumpLock(lock, names, current, next);
  const nextSnapshot = bumpSnapshot(snapshot, current, next);
  if (!values["dry-run"]) {
    replaceReleaseFiles([
      { path: manifestPath, contents: nextManifest },
      { path: lockPath, contents: nextLock },
      { path: schemaPath, contents: nextSnapshot },
    ]);
  }
  console.log(
    `${values["dry-run"] ? "Dry run" : "Updated"}: ${current} -> ${next} (${names.size} inheriting packages)`,
  );
}

if (import.meta.main) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
