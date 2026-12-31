import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, posix } from "node:path";

const limits = {
  filesInSrc: 8,
  filesInSubfolder: 16,
  linesInLib: 200,
  linesInFile: 1000,
  linesInHost: 0,
};
const warnFrom = 0.8;
const host = "crates/codex-router-host/src/";
const skippedFolders =
  /(^|\/)(generated|__generated__|vendor|vendors|target|node_modules|dist|build|test-fixtures)\/|^(docs|tmp|\.agents|\.claude|review)\//;

interface Size {
  readonly limit: number;
  readonly size: number;
  readonly unit: "lines" | "files";
}

export function countPhysicalLines(contents: Buffer): number {
  let lines = 0;
  for (const byte of contents) if (byte === 10) lines++;
  return lines + Number(contents.length > 0 && contents.at(-1) !== 10);
}

function git(cwd: string, ...args: string[]): string {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (args[0] === "grep" && result.status === 1 && !result.stderr) return "";
  if (result.status !== 0) throw new Error(result.stderr.trim() || `git ${args[0]} failed`);
  return result.stdout;
}

function measure(root: string, revision?: string): Map<string, Size> {
  const from = revision ? [] : ["--untracked"];
  const at = revision ? [revision] : [];
  const output = git(root, "grep", ...from, "-z", "-c", "", ...at, "--", "*.rs");
  const sizes = new Map<string, Size>();
  const add = (name: string, limit: number, unit: Size["unit"], amount: number): void => {
    sizes.set(name, { limit, unit, size: (sizes.get(name)?.size ?? 0) + amount });
  };

  const counts = new Map<string, number>();
  for (const row of output.split(/(?<=\0\d+)\n/)) {
    if (!row) continue;
    const nul = row.lastIndexOf("\0");
    const path = row.slice(revision ? revision.length + 1 : 0, nul);
    counts.set(path, Number(row.slice(nul + 1)));
  }
  // grep omits empty files, and --untracked can also omit tracked files matching ignore rules.
  const paths = revision
    ? git(root, "ls-tree", "-r", "--name-only", "-z", revision)
    : git(root, "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--", "*.rs");
  for (const path of new Set(paths.split("\0"))) {
    if (!path.endsWith(".rs")) continue;
    if (!revision && !existsSync(join(root, path))) continue;
    const count =
      counts.get(path) ?? (revision ? 0 : countPhysicalLines(readFileSync(join(root, path))));
    const inTests = path.startsWith("tests/") || path.includes("/tests/");
    const isCrateLib = /(^|\/)src\/lib\.rs$/.test(path) && !inTests && !skippedFolders.test(path);
    add(path, isCrateLib ? limits.linesInLib : limits.linesInFile, "lines", count);

    const unitTest = path.endsWith("_test.rs") && !inTests;
    if (unitTest || skippedFolders.test(path) || !/(^|\/)(src|tests)\//.test(path)) continue;
    const dir = posix.dirname(path);
    const srcRoot = posix.basename(dir) === "src" && !inTests;
    add(dir, srcRoot ? limits.filesInSrc : limits.filesInSubfolder, "files", 1);
    if (path.startsWith(host) && !inTests && !path.endsWith("_test_support.rs"))
      add("The Host", limits.linesInHost, "lines", count);
  }
  return sizes;
}

function main(args: readonly string[]): number {
  if (args.length > 1 || args[0]?.startsWith("-") || args[0] === "") {
    console.error("Usage: node verification/tooling/check-source-sizes.ts [base-rev]");
    return 2;
  }
  try {
    const root = git(process.cwd(), "rev-parse", "--show-toplevel").replace(/\n$/, "");
    const base = args[0] ?? git(root, "merge-base", "origin/main", "HEAD").trim();
    if (args[0]) git(root, "cat-file", "-e", `${base}^{commit}`);
    const before = measure(root, base);
    const now = measure(root);
    let failed = false;
    for (const [name, { limit, size, unit }] of [...now].sort(([a], [b]) =>
      a < b ? -1 : a > b ? 1 : 0,
    )) {
      const earlier = before.get(name)?.size ?? 0;
      if (size > limit && size > earlier) {
        failed = true;
        console.error(
          `error: ${name} has ${size} ${unit}, before ${earlier}, limit ${limit}. Move code to its own folder or crate.`,
        );
      } else if (unit === "lines" && limit > 0 && size >= limit * warnFrom && size > earlier) {
        console.warn(`warning: ${name} has ${size} ${unit}, limit ${limit}.`);
      }
    }
    if (failed) return 1;
    console.log(`Source sizes are fine (${now.size} checked).`);
    return 0;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    return 2;
  }
}

if (import.meta.main) process.exitCode = main(process.argv.slice(2));
