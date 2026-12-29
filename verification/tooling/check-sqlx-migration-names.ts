import { execFileSync } from "node:child_process";
import { posix } from "node:path";
import { parseArgs } from "node:util";

const expected = "YYYYMMDDHHMMSS_<snake_case_slug>.sql";
function isMigration(path: string) {
  return (
    /^crates\/[^/]+\/migrations\/(?:[^/]+\/)*[^/]+\.sql$/u.test(path) &&
    !path.includes("/tests/fixtures/")
  );
}
function validUtcVersion(prefix: string) {
  const year = Number(prefix.slice(0, 4));
  const pair = (offset: number) => Number(prefix.slice(offset, offset + 2));
  const date = new Date(Date.UTC(year, pair(4) - 1, pair(6), pair(8), pair(10), pair(12)));
  return year >= 2026 && date.toISOString().slice(0, 19).replace(/\D/gu, "") === prefix;
}

export function validateAddedSqlxMigrations(input: {
  readonly addedPaths: readonly string[];
  readonly existingFilesByDir: ReadonlyMap<string, readonly string[]>;
}): string[] {
  const errors: string[] = [];
  const seen = new Set<string>();
  for (const path of input.addedPaths.filter(isMigration)) {
    const dir = posix.dirname(path);
    const prefix = /^(\d{14})_([a-z0-9]+(?:_[a-z0-9]+)*)\.sql$/u.exec(posix.basename(path))?.[1];
    const report = (reason: string) =>
      errors.push(path + ": " + reason + ". Expected " + expected + " (UTC, year >= 2026)");
    if (!prefix || !validUtcVersion(prefix)) {
      report("Invalid migration name or timestamp");
      continue;
    }
    const key = dir + "/" + prefix;
    if (seen.has(key)) report("Duplicate migration version " + prefix);
    seen.add(key);
    let maximum = 0n;
    for (const existing of input.existingFilesByDir.get(dir) ?? []) {
      const version = /^(\d+)_.*\.sql$/u.exec(posix.basename(existing))?.[1];
      if (version && BigInt(version) > maximum) maximum = BigInt(version);
    }
    if (BigInt(prefix) <= maximum) report("Version must exceed " + String(maximum));
  }
  return errors;
}

function git(...args: string[]) {
  return execFileSync("git", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
}
function revisionRange() {
  const { values } = parseArgs({ options: { base: { type: "string" }, head: { type: "string" } } });
  const { CI_EVENT_NAME, CI_DIFF_BASE, CI_DIFF_HEAD } = process.env;
  if (values.base !== undefined || values.head !== undefined || CI_EVENT_NAME === "pull_request") {
    const { base, head } =
      values.base === undefined && values.head === undefined
        ? { base: CI_DIFF_BASE, head: CI_DIFF_HEAD }
        : values;
    if (!base || !head || base.startsWith("-") || head.startsWith("-"))
      throw new Error("Provide --base <rev> --head <rev>");
    return { base, range: base + "..." + head };
  }
  if (CI_EVENT_NAME !== "push" && CI_EVENT_NAME !== "merge_group")
    throw new Error("Expected CI event or --base <rev> --head <rev>");
  if (!/^parent /mu.test(git("cat-file", "-p", "HEAD").split("\n\n", 1)[0] ?? "")) return undefined;
  return { base: "HEAD~1", range: "HEAD~1..HEAD" };
}
function main() {
  const revisions = revisionRange();
  if (!revisions) {
    console.log("Root commit has no parent, skipping migration check");
    return 0;
  }
  const addedPaths = git(
    "diff",
    "--diff-filter=A",
    "--name-only",
    "--no-renames",
    "-z",
    revisions.range,
    "--",
  )
    .split("\0")
    .filter(isMigration);
  const existingFilesByDir = new Map<string, string[]>();
  for (const dir of new Set(addedPaths.map((path) => posix.dirname(path)))) {
    const files = git(
      "--literal-pathspecs",
      "ls-tree",
      "-z",
      "--name-only",
      revisions.base,
      "--",
      dir + "/",
    )
      .split("\0")
      .filter(Boolean);
    existingFilesByDir.set(dir, files);
  }
  const errors = validateAddedSqlxMigrations({ addedPaths, existingFilesByDir });
  if (errors.length) {
    console.error(errors.join("\n"));
    return 1;
  }
  console.log("Validated added SQLx migrations:", addedPaths.length);
  return 0;
}
if (import.meta.main) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 2;
  }
}
