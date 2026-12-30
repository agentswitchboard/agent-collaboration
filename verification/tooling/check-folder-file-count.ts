import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, posix, resolve } from "node:path";
import { z } from "zod";
import { findRepositoryRoot, quotedSourcePath } from "./check-rust-file-size.ts";
import { sortedAsciiJson } from "./sorted-ascii-json.ts";

export interface FolderFileCountConfig {
  readonly maxSrcRootFiles: number;
  readonly maxSubfolderFiles: number;
  readonly excludeUnitTestSiblings: boolean;
  readonly sourceExtensions: readonly string[];
  readonly baselineRelativePath: string;
  readonly excludedTopLevelDirectories: readonly string[];
  readonly excludedDirectorySegments: readonly string[];
}

export const folderFileCountConfig: FolderFileCountConfig = {
  maxSrcRootFiles: 8,
  maxSubfolderFiles: 16,
  excludeUnitTestSiblings: true,
  sourceExtensions: [".rs"],
  baselineRelativePath: "architecture/folder-file-count-baseline.json",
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
  const warnings: string[] = [];
  for (const [directory, { kind, files }] of folders) {
    const count = files.length;
    const limit = kind === "src-root" ? config.maxSrcRootFiles : config.maxSubfolderFiles;
    if (count <= limit) continue;
    overLimit[directory] = count;
    const previous = baseline[directory];
    const allowance = previous === undefined ? "" : `, baseline ${previous}`;
    const details = `${quotedSourcePath(directory)} (${kind}) has ${count} files (limit ${limit}${allowance}). Shared prefixes: ${sharedPrefixes(files)}.`;
    if (previous !== undefined && count <= previous) {
      warnings.push(`Folder file count warning: ${details}`);
    } else {
      errors.push(
        `Folder file count error: ${details} Split into subfolders. Do not raise the baseline.`,
      );
    }
  }
  return { foldersChecked: folders.size, overLimit, errors, warnings };
}

function gitPaths(root: string): string[] {
  const output = execFileSync(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  return output.split("\0").filter(Boolean);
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

function readBaseline(path: string): z.infer<typeof baselineSchema> | undefined {
  try {
    return baselineSchema.parse(JSON.parse(readFileSync(path, "utf8")));
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") return undefined;
    throw new Error(
      `cannot read baseline ${quotedSourcePath(path)}: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
}

function writeBaseline(path: string, folders: FolderEvaluation["overLimit"]): void {
  const { maxSrcRootFiles, maxSubfolderFiles, excludeUnitTestSiblings } = folderFileCountConfig;
  const limits = { maxSrcRootFiles, maxSubfolderFiles, excludeUnitTestSiblings };
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, sortedAsciiJson({ folders, limits }));
}

interface CheckOptions {
  readonly bless: boolean;
  readonly baselinePath: string;
}

function parseOptions(args: readonly string[]): CheckOptions | undefined {
  let bless = process.env.ARCHITECTURE_BLESS === "1";
  let baselinePath = folderFileCountConfig.baselineRelativePath;
  for (let index = 0; index < args.length; index++) {
    if (args[index] === "--bless") bless = true;
    else if (args[index] === "--baseline") {
      const path = args[++index];
      if (!path || path.startsWith("-")) return undefined;
      baselinePath = path;
    } else return undefined;
  }
  return { bless, baselinePath };
}

export function main(args: readonly string[] = process.argv.slice(2)): number {
  const options = parseOptions(args);
  if (!options) {
    console.error(
      "Usage: node verification/tooling/check-folder-file-count.ts [--bless] [--baseline <path>]",
    );
    return 2;
  }
  try {
    const root = findRepositoryRoot();
    const path = resolve(root, options.baselinePath);
    const baseline = readBaseline(path);
    const result = evaluateFolderFileCounts(gitPaths(root), baseline?.folders);
    if (!options.bless) {
      for (const warning of result.warnings) console.error(warning);
    }
    if (result.errors.length > 0 && !(options.bless && baseline === undefined)) {
      for (const error of result.errors) console.error(error);
      return 1;
    }
    if (options.bless) {
      writeBaseline(path, result.overLimit);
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
