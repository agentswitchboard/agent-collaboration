import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { isDirectoryCount, type SealCheck } from "./approval-guard-manifest.ts";

/**
 * Machine checks behind a sealed site's argument.
 *
 * A seal says no test can witness a guard because other code already decides every input
 * that reaches it. Each check pins one piece of that code: an anchor that must still occur
 * exactly once, or a caller or emitter pattern whose count across a crate must not change.
 */

export function countOccurrences(text: string, find: string): number {
  let count = 0;
  for (let index = text.indexOf(find); index !== -1; index = text.indexOf(find, index + 1)) count++;
  return count;
}

function rustFilesUnder(directory: string): string[] {
  return readdirSync(directory, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".rs"))
    .map((entry) => join(entry.parentPath, entry.name))
    .sort();
}

function isDirectory(path: string): boolean {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

function readText(path: string): string | undefined {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return undefined;
  }
}

/** Why one check no longer holds in the checkout at `root`, or `undefined` while it holds. */
export function sealCheckFailure(root: string, check: SealCheck): string | undefined {
  if (!isDirectoryCount(check)) {
    const source = readText(join(root, check.file));
    if (source === undefined) return `sealedBy ${check.file} is missing`;
    const occurrences = countOccurrences(source, check.find);
    return occurrences === 1
      ? undefined
      : `sealedBy anchor occurs ${occurrences} times in ${check.file}; expected exactly once`;
  }
  const directory = join(root, check.directory);
  if (!isDirectory(directory)) return `sealedBy directory ${check.directory} is missing`;
  const perFile = rustFilesUnder(directory)
    .map((path) => ({
      path: relative(root, path),
      count: countOccurrences(readFileSync(path, "utf8"), check.pattern),
    }))
    .filter((file) => file.count > 0);
  const total = perFile.reduce((sum, file) => sum + file.count, 0);
  if (total === check.expectedCount) return undefined;
  const where = perFile.map((file) => `${file.path} ${file.count}`).join(", ");
  return (
    `sealedBy "${check.pattern}" occurs ${total} times in .rs files under ${check.directory}` +
    ` (${where || "none"}); expected ${check.expectedCount}`
  );
}

/** Every check of a seal that no longer holds, in manifest order. */
export function failedSealChecks(root: string, checks: readonly SealCheck[]): string[] {
  return checks.flatMap((check) => sealCheckFailure(root, check) ?? []);
}

export function describeSealCheck(check: SealCheck): string {
  return isDirectoryCount(check)
    ? `${check.directory} has ${check.expectedCount}× "${check.pattern}"`
    : check.file;
}
