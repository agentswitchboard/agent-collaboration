import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, posix, relative, resolve, sep } from "node:path";
import { z } from "zod";
import { findRepositoryRoot, quotedSourcePath } from "./check-rust-file-size.ts";
import { sortedAsciiJson } from "./sorted-ascii-json.ts";

export interface FolderFileCountConfig {
  readonly maxSrcRootFiles: number;
  readonly maxSubfolderFiles: number;
  readonly excludeUnitTestSiblings: boolean;
  readonly sourceExtensions: readonly string[];
  readonly baselineRelativePath: string;
  readonly blessCommand: string;
  readonly excludedTopLevelDirectories: readonly string[];
  readonly excludedDirectorySegments: readonly string[];
}

export const folderFileCountConfig: FolderFileCountConfig = {
  maxSrcRootFiles: 8,
  maxSubfolderFiles: 16,
  excludeUnitTestSiblings: true,
  sourceExtensions: [".rs"],
  baselineRelativePath: "architecture/folder-file-count-baseline.json",
  blessCommand: "node verification/tooling/check-folder-file-count.ts --bless",
  excludedTopLevelDirectories: ["docs", "tmp", ".agents", ".claude", "review"],
  excludedDirectorySegments: [
    "generated",
    "__generated__",
    "vendor",
    "vendors",
    "target",
    "node_modules",
    "dist",
    "build",
    "test-fixtures",
  ],
};

interface SourceFolder {
  readonly kind: "src-root" | "subfolder";
  readonly files: string[];
}

function groupSourceFiles(
  paths: readonly string[],
  config: FolderFileCountConfig,
): Map<string, SourceFolder> {
  const folders = new Map<string, SourceFolder>();
  for (const path of [...new Set(paths)].sort()) {
    const base = posix.basename(path);
    const extension = config.sourceExtensions.find((suffix) => base.endsWith(suffix));
    if (!extension) continue;

    const directory = posix.dirname(path);
    const segments = directory.split("/");
    if (
      directory === "." ||
      config.excludedTopLevelDirectories.includes(segments[0] ?? "") ||
      segments.some((segment) => config.excludedDirectorySegments.includes(segment))
    )
      continue;
    const srcIndex = segments.indexOf("src");
    const inTests = segments.includes("tests");
    if (!inTests && srcIndex === -1) continue;
    if (!inTests && config.excludeUnitTestSiblings && base.endsWith("_test.rs")) continue;

    const folder: SourceFolder = folders.get(directory) ?? {
      kind: !inTests && srcIndex === segments.length - 1 ? "src-root" : "subfolder",
      files: [],
    };
    folder.files.push(base);
    folders.set(directory, folder);
  }
  return folders;
}

function sharedPrefixes(files: readonly string[]): string {
  const frequencies = new Map<string, number>();
  for (const file of files) {
    if (["mod.rs", "lib.rs", "main.rs", "index.ts", "index.tsx"].includes(file)) continue;
    const stem = posix.parse(file).name;
    const separator = stem.search(/[_-]/);
    const token =
      separator === -1 ? stem.match(/^[A-Za-z][a-z0-9]*/)?.[0] : stem.slice(0, separator);
    if (!token) continue;
    const prefix = token.toLowerCase();
    frequencies.set(prefix, (frequencies.get(prefix) ?? 0) + 1);
  }
  return (
    [...frequencies]
      .filter(([, count]) => count >= 2)
      .sort(([left, a], [right, b]) => b - a || (left < right ? -1 : 1))
      .slice(0, 3)
      .map(([prefix, count]) => `${quotedSourcePath(prefix).slice(1, -1)}_* (${count})`)
      .join(", ") || "(none)"
  );
}

interface FolderEvaluation {
  readonly foldersChecked: number;
  readonly overLimit: Readonly<Record<string, number>>;
  readonly errors: readonly string[];
  readonly shrinkErrors: readonly string[];
  readonly warnings: readonly string[];
}

export function evaluateFolderFileCounts(
  paths: readonly string[],
  baseline: Readonly<Record<string, number>> = {},
  config: FolderFileCountConfig = folderFileCountConfig,
): FolderEvaluation {
  const folders = groupSourceFiles(paths, config);
  const overLimit: Record<string, number> = {};
  const errors: string[] = [];
  const shrinkErrors: string[] = [];
  const remedy = `Record the lower baseline with: ${config.blessCommand}`;
  const warnings: string[] = [];
  for (const [directory, { kind, files }] of folders) {
    const count = files.length;
    const limit = kind === "src-root" ? config.maxSrcRootFiles : config.maxSubfolderFiles;
    if (count <= limit) continue;
    overLimit[directory] = count;
    const previous = baseline[directory];
    if (previous !== undefined && count < previous) {
      shrinkErrors.push(
        `Folder file count error: ${quotedSourcePath(directory)} (${kind}) shrank from baseline ${previous} to ${count} (limit ${limit}). ${remedy}`,
      );
      continue;
    }
    const allowance = previous === undefined ? "" : `, baseline ${previous}`;
    const details = `${quotedSourcePath(directory)} (${kind}) has ${count} files (limit ${limit}${allowance}). Shared prefixes: ${sharedPrefixes(files)}.`;
    if (count === previous) {
      warnings.push(`Folder file count warning: ${details}`);
    } else {
      errors.push(
        `Folder file count error: ${details} Split into subfolders. Do not raise the baseline.`,
      );
    }
  }
  for (const directory of Object.keys(baseline).sort()) {
    if (Object.hasOwn(overLimit, directory)) continue;
    const current = folders.get(directory)?.files.length ?? 0;
    shrinkErrors.push(
      `Folder file count error: ${quotedSourcePath(directory)} is no longer over the limit (baseline ${baseline[directory]}, now ${current}). ${remedy}`,
    );
  }
  return { foldersChecked: folders.size, overLimit, errors, shrinkErrors, warnings };
}

function gitOutput(root: string, ...args: string[]): string {
  return execFileSync("git", args, {
    cwd: root,
    encoding: "utf8",
    stdio: "pipe",
    maxBuffer: 64 * 1024 * 1024,
  });
}

function gitPaths(root: string): string[] {
  const output = gitOutput(root, "ls-files", "--cached", "--others", "--exclude-standard", "-z");
  const deleted = new Set(gitOutput(root, "ls-files", "--deleted", "-z").split("\0"));
  return output.split("\0").filter((path) => path !== "" && !deleted.has(path));
}

const baselineSchema = z.strictObject({
  folders: z.record(z.string().min(1), z.int().positive()),
  limits: z
    .strictObject({
      maxSrcRootFiles: z.int().positive(),
      maxSubfolderFiles: z.int().positive(),
      excludeUnitTestSiblings: z.boolean(),
    })
    .optional(),
});

type Baseline = z.infer<typeof baselineSchema>;

function readBaseline(path: string): Baseline | undefined {
  try {
    return baselineSchema.parse(JSON.parse(readFileSync(path, "utf8")));
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return undefined;
    throw new Error(
      `cannot read baseline ${quotedSourcePath(path)}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

function readBaseBaseline(root: string, path: string, ref: string): Baseline | undefined {
  const gitPath = relative(root, path).split(sep).join("/");
  if (!gitPath || gitPath === ".." || gitPath.startsWith("../") || isAbsolute(gitPath))
    throw new Error(`baseline path must not escape the repository: ${quotedSourcePath(path)}`);

  gitOutput(root, "cat-file", "-e", `${ref}^{commit}`);
  const object = `${ref}:${gitPath}`;
  try {
    gitOutput(root, "cat-file", "-e", object);
  } catch (error) {
    // Only a missing tree entry permits initial adoption. An unreadable blob must fail.
    if (gitOutput(root, "--literal-pathspecs", "ls-tree", "-z", ref, "--", gitPath) === "")
      return undefined;
    throw error;
  }
  try {
    return baselineSchema.parse(JSON.parse(gitOutput(root, "show", object)));
  } catch (error) {
    throw new Error(
      `cannot read baseline ${quotedSourcePath(object)}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

function compareBaseline(base: Baseline, candidate: Baseline | undefined, ref: string): string[] {
  const prefix = "Folder file count baseline error:";
  if (!candidate) return [`${prefix} baseline file was deleted compared to ${ref}.`];

  const errors: string[] = [];
  if (base.limits && !candidate.limits) {
    errors.push(`${prefix} limits were removed compared to ${ref}.`);
  } else if (base.limits && candidate.limits) {
    for (const key of ["maxSrcRootFiles", "maxSubfolderFiles"] as const) {
      if (candidate.limits[key] > base.limits[key])
        errors.push(
          `${prefix} ${key} raised its limit from ${base.limits[key]} to ${candidate.limits[key]} compared to ${ref}.`,
        );
    }
  }
  for (const [directory, count] of Object.entries(candidate.folders)) {
    const previous = base.folders[directory];
    if (previous === undefined) {
      errors.push(
        `${prefix} ${quotedSourcePath(directory)} was added to the baseline (${count}) compared to ${ref}. Do not add new folders to the baseline.`,
      );
    } else if (count > previous) {
      errors.push(
        `${prefix} ${quotedSourcePath(directory)} raised its baseline from ${previous} to ${count} compared to ${ref}. Do not raise the baseline.`,
      );
    }
  }
  return errors;
}

function proposedBaseline(folders: FolderEvaluation["overLimit"]): Baseline {
  const { maxSrcRootFiles, maxSubfolderFiles, excludeUnitTestSiblings } = folderFileCountConfig;
  const limits = { maxSrcRootFiles, maxSubfolderFiles, excludeUnitTestSiblings };
  return { folders, limits };
}

interface CheckOptions {
  readonly bless: boolean;
  readonly baselinePath: string;
  readonly baseRef: string | undefined;
}

function parseOptions(args: readonly string[]): CheckOptions | undefined {
  let bless = process.env.ARCHITECTURE_BLESS === "1";
  let baselinePath = folderFileCountConfig.baselineRelativePath;
  let baseRef: string | undefined;
  for (let index = 0; index < args.length; index++) {
    const flag = args[index];
    if (flag === "--bless") bless = true;
    else if (flag === "--baseline" || flag === "--base-ref") {
      const value = args[++index];
      if (!value || value.startsWith("-")) return undefined;
      if (flag === "--baseline") baselinePath = value;
      else baseRef = value;
    } else return undefined;
  }
  return { bless, baselinePath, baseRef };
}

export function main(args: readonly string[] = process.argv.slice(2)): number {
  const options = parseOptions(args);
  if (!options) {
    console.error(
      "Usage: node verification/tooling/check-folder-file-count.ts [--bless] [--baseline <path>] [--base-ref <rev>]",
    );
    return 2;
  }
  try {
    const root = findRepositoryRoot();
    const path = resolve(root, options.baselinePath);
    const { baseRef, bless } = options;
    const base = baseRef ? readBaseBaseline(root, path, baseRef) : undefined;
    const baseline = readBaseline(path);
    const result = evaluateFolderFileCounts(gitPaths(root), baseline?.folders);
    const proposed = proposedBaseline(result.overLimit);
    const errors: string[] = [];
    if (base && baseRef) {
      errors.push(...compareBaseline(base, baseline, baseRef));
      if (bless) errors.push(...compareBaseline(base, proposed, baseRef));
    }
    const initializing = bless && baseline === undefined && base === undefined;
    if (!initializing) errors.push(...result.errors);
    if (!bless) {
      for (const warning of result.warnings) console.error(warning);
      errors.push(...result.shrinkErrors);
    }
    if (errors.length > 0) {
      for (const error of new Set(errors)) console.error(error);
      return 1;
    }
    if (bless) {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, sortedAsciiJson(proposed));
      console.log(
        `Wrote ${Object.keys(result.overLimit).length} over-limit folders to ${quotedSourcePath(options.baselinePath)}.`,
      );
    }
    console.log(`Folder file count check passed: ${result.foldersChecked} folders.`);
    return 0;
  } catch (error) {
    console.error(
      `Folder file count check failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return 2;
  }
}

if (import.meta.main) process.exitCode = main();
