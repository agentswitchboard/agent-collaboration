import { execFileSync } from "node:child_process";
import { lstatSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, posix, relative, resolve, sep } from "node:path";
import { z } from "zod";
import {
  countPhysicalLines,
  findRepositoryRoot,
  quotedSourcePath,
} from "./check-rust-file-size.ts";
import { sortedAsciiJson } from "./sorted-ascii-json.ts";

export interface FolderFileCountConfig {
  readonly maxSrcRootFiles: number;
  readonly maxSubfolderFiles: number;
  readonly nonGrowthRoots: readonly string[];
  readonly maxLibRsLines: number;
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
  nonGrowthRoots: ["crates/codex-router-host/src"],
  maxLibRsLines: 100,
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

interface CheckFindings {
  readonly errors: readonly string[];
  readonly shrinkErrors: readonly string[];
  readonly warnings: readonly string[];
}

interface FolderEvaluation extends CheckFindings {
  readonly folders: ReadonlyMap<string, SourceFolder>;
  readonly foldersChecked: number;
  readonly overLimit: Readonly<Record<string, number>>;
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
  return { folders, foldersChecked: folders.size, overLimit, errors, shrinkErrors, warnings };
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

const crateCeilingSchema = z.strictObject({
  files: z.int().nonnegative(),
  lines: z.int().nonnegative(),
});
const exceptionCounts = z.record(z.string().min(1), z.int().positive());
const baselineSchema = z.strictObject({
  folders: exceptionCounts,
  crateCeilings: z.record(z.string().min(1), crateCeilingSchema).optional(),
  libFiles: exceptionCounts.optional(),
  limits: z
    .strictObject({
      maxSrcRootFiles: z.int().positive(),
      maxSubfolderFiles: z.int().positive(),
      maxLibRsLines: z.int().positive().optional(),
      excludeUnitTestSiblings: z.boolean(),
    })
    .optional(),
});

type Baseline = z.infer<typeof baselineSchema>;
type CrateCeiling = z.infer<typeof crateCeilingSchema>;
const numericLimitKeys = ["maxSrcRootFiles", "maxSubfolderFiles", "maxLibRsLines"] as const;

function evaluateLimits(
  recorded: Baseline["limits"],
  config: FolderFileCountConfig,
): CheckFindings {
  const errors: string[] = [];
  const shrinkErrors: string[] = [];
  if (!recorded) return { errors, shrinkErrors, warnings: [] };

  const prefix = "Folder file count error: live config";
  const remedy = `Record the tighter limit with: ${config.blessCommand}`;
  for (const key of numericLimitKeys) {
    const previous = recorded[key];
    const live = config[key];
    if (previous === undefined || live === previous) continue;
    if (live > previous) {
      errors.push(
        `${prefix} ${key} (${live}) exceeds baseline limit (${previous}). Do not raise the limit.`,
      );
    } else {
      shrinkErrors.push(
        `${prefix} ${key} (${live}) is below baseline limit (${previous}). ${remedy}`,
      );
    }
  }
  if (config.excludeUnitTestSiblings !== recorded.excludeUnitTestSiblings) {
    if (config.excludeUnitTestSiblings) {
      errors.push(
        `${prefix} excludeUnitTestSiblings (true) excludes tests counted by the baseline. Do not relax the limit.`,
      );
    } else {
      shrinkErrors.push(
        `${prefix} excludeUnitTestSiblings (false) counts tests excluded by the baseline. ${remedy}`,
      );
    }
  }
  return { errors, shrinkErrors, warnings: [] };
}

interface ProductionSizes {
  readonly crateCeilings: Readonly<Record<string, CrateCeiling>>;
  readonly libraries: ReadonlyMap<string, number>;
}

function measureProduction(
  root: string,
  folders: FolderEvaluation["folders"],
  config: FolderFileCountConfig,
): ProductionSizes {
  const crateCeilings: Record<string, CrateCeiling> = {};
  for (const path of config.nonGrowthRoots) crateCeilings[path] = { files: 0, lines: 0 };
  const roots = Object.entries(crateCeilings);
  const libraries = new Map<string, number>();
  for (const [directory, { files }] of folders) {
    if (directory.split("/").includes("tests")) continue;
    const ceilings = roots
      .filter(([path]) => directory === path || directory.startsWith(`${path}/`))
      .map(([, ceiling]) => ceiling);
    for (const file of files) {
      const isLibrary = file === "lib.rs" && posix.basename(directory) === "src";
      if (file.endsWith("_test.rs") || (!isLibrary && ceilings.length === 0)) continue;
      const path = posix.join(directory, file);
      const lines = countPhysicalLines(readFileSync(join(root, path)));
      if (isLibrary) libraries.set(path, lines);
      for (const ceiling of ceilings) {
        ceiling.files++;
        ceiling.lines += lines;
      }
    }
  }
  return { crateCeilings, libraries };
}

function evaluateProduction(
  sizes: ProductionSizes,
  baseline: Baseline | undefined,
  config: FolderFileCountConfig,
): CheckFindings & { readonly overLimitLibFiles: Readonly<Record<string, number>> } {
  const errors: string[] = [];
  const shrinkErrors: string[] = [];
  const warnings: string[] = [];
  const remedy = `Record the lower baseline with: ${config.blessCommand}`;
  for (const [root, { files, lines }] of Object.entries(sizes.crateCeilings)) {
    const previous = baseline?.crateCeilings?.[root];
    const label = `Non-growth ceiling error: ${quotedSourcePath(root)}`;
    if (!previous) {
      if (baseline) errors.push(`${label} is missing its production file and line ceilings.`);
    } else if (files > previous.files || lines > previous.lines) {
      errors.push(
        `${label} has ${files} production files (baseline ${previous.files}) and ${lines} physical lines (baseline ${previous.lines}). Move domain logic into its owning crate; do not raise the ceiling.`,
      );
    } else if (files < previous.files || lines < previous.lines) {
      shrinkErrors.push(
        `${label} shrank from ${previous.files} files and ${previous.lines} lines to ${files} files and ${lines} lines. ${remedy}`,
      );
    }
  }
  for (const root of Object.keys(baseline?.crateCeilings ?? {})) {
    if (!Object.hasOwn(sizes.crateCeilings, root))
      shrinkErrors.push(
        `Non-growth ceiling error: ${quotedSourcePath(root)} is no longer configured. ${remedy}`,
      );
  }

  const limit = config.maxLibRsLines;
  const overLimitLibFiles: Record<string, number> = {};
  for (const [path, lines] of sizes.libraries) {
    if (lines <= limit) continue;
    overLimitLibFiles[path] = lines;
    const previous = baseline?.libFiles?.[path];
    const allowance = previous === undefined ? "" : `, baseline ${previous}`;
    const details = `${quotedSourcePath(path)} has ${lines} physical lines (limit ${limit}${allowance}).`;
    if (previous === undefined || lines > previous) {
      errors.push(
        `Lib file size error: ${details} Keep src/lib.rs thin (module declarations and re-exports); split logic into submodules and do not raise the baseline.`,
      );
    } else if (lines < previous) {
      shrinkErrors.push(`Lib file size error: ${details} ${remedy}`);
    } else {
      warnings.push(`Lib file size warning: ${details}`);
    }
  }
  for (const [path, previous] of Object.entries(baseline?.libFiles ?? {})) {
    if (!Object.hasOwn(overLimitLibFiles, path))
      shrinkErrors.push(
        `Lib file size error: ${quotedSourcePath(path)} is no longer over the limit (baseline ${previous}, now ${sizes.libraries.get(path) ?? 0}). ${remedy}`,
      );
  }
  return { overLimitLibFiles, errors, shrinkErrors, warnings };
}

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

function canonicalBaselinePath(path: string): string {
  // A first bless can create missing directories. Stop at any symlink so a dangling link fails closed.
  let ancestor = path;
  while (!lstatSync(ancestor, { throwIfNoEntry: false })) {
    const parent = dirname(ancestor);
    if (parent === ancestor) break;
    ancestor = parent;
  }
  return join(realpathSync(ancestor), relative(ancestor, path));
}

function readBaseBaseline(root: string, path: string, ref: string): Baseline | undefined {
  const gitPath = relative(realpathSync(root), canonicalBaselinePath(path)).split(sep).join("/");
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

function compareBaseLimits(
  base: Baseline["limits"],
  candidate: Baseline["limits"],
  ref: string,
): string[] {
  const prefix = "Folder file count baseline error:";
  if (!base) return [];
  if (!candidate) return [`${prefix} limits were removed compared to ${ref}.`];

  const errors: string[] = [];
  for (const key of numericLimitKeys) {
    const previous = base[key];
    const current = candidate[key];
    if (previous === undefined) continue;
    if (current === undefined)
      errors.push(`${prefix} ${key} limit was removed compared to ${ref}.`);
    else if (current > previous)
      errors.push(
        `${prefix} ${key} raised its limit from ${previous} to ${current} compared to ${ref}.`,
      );
  }
  if (!base.excludeUnitTestSiblings && candidate.excludeUnitTestSiblings) {
    errors.push(
      `${prefix} excludeUnitTestSiblings changed from false to true compared to ${ref}. Do not relax the limit.`,
    );
  }
  return errors;
}

function compareBaseline(base: Baseline, candidate: Baseline | undefined, ref: string): string[] {
  const prefix = "Folder file count baseline error:";
  if (!candidate) return [`${prefix} baseline file was deleted compared to ${ref}.`];

  const errors = compareBaseLimits(base.limits, candidate.limits, ref);
  for (const [root, previous] of Object.entries(base.crateCeilings ?? {})) {
    const current = candidate.crateCeilings?.[root];
    if (!current)
      errors.push(`${prefix} ${quotedSourcePath(root)} lost its ceiling compared to ${ref}.`);
    else if (current.files > previous.files || current.lines > previous.lines)
      errors.push(
        `${prefix} ${quotedSourcePath(root)} raised its ceiling from ${previous.files} files and ${previous.lines} lines to ${current.files} files and ${current.lines} lines compared to ${ref}.`,
      );
  }
  for (const key of ["folders", "libFiles"] as const) {
    for (const [path, count] of Object.entries(candidate[key] ?? {})) {
      const previous = base[key]?.[path];
      if (previous === undefined) {
        errors.push(
          `${prefix} ${quotedSourcePath(path)} was added to the baseline (${count}) compared to ${ref}. Do not add new ${key === "folders" ? "folders" : "lib.rs files"} to the baseline.`,
        );
      } else if (count > previous) {
        errors.push(
          `${prefix} ${quotedSourcePath(path)} raised its baseline from ${previous} to ${count} compared to ${ref}. Do not raise the baseline.`,
        );
      }
    }
  }
  return errors;
}

function proposedBaseline(
  folders: FolderEvaluation["overLimit"],
  crateCeilings: ProductionSizes["crateCeilings"],
  libFiles: Readonly<Record<string, number>>,
): Baseline {
  const { maxSrcRootFiles, maxSubfolderFiles, maxLibRsLines, excludeUnitTestSiblings } =
    folderFileCountConfig;
  const limits = { maxSrcRootFiles, maxSubfolderFiles, maxLibRsLines, excludeUnitTestSiblings };
  return { folders, crateCeilings, libFiles, limits };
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
    const limits = evaluateLimits(baseline?.limits, folderFileCountConfig);
    const result = evaluateFolderFileCounts(gitPaths(root), baseline?.folders);
    const sizes = measureProduction(root, result.folders, folderFileCountConfig);
    const production = evaluateProduction(sizes, baseline, folderFileCountConfig);
    const proposed = proposedBaseline(
      result.overLimit,
      sizes.crateCeilings,
      production.overLimitLibFiles,
    );
    const errors: string[] = [];
    if (base && baseRef) {
      errors.push(...compareBaseline(base, baseline, baseRef));
      if (bless) errors.push(...compareBaseline(base, proposed, baseRef));
      else errors.push(...compareBaseLimits(base.limits, proposed.limits, baseRef));
    }
    const initializing = bless && baseline === undefined && base === undefined;
    for (const findings of [limits, result, production]) {
      if (!initializing) errors.push(...findings.errors);
      if (!bless) {
        for (const warning of findings.warnings) console.error(warning);
        errors.push(...findings.shrinkErrors);
      }
    }
    if (errors.length > 0) {
      for (const error of new Set(errors)) console.error(error);
      return 1;
    }
    if (bless) {
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, sortedAsciiJson(proposed));
      console.log(
        `Wrote ${quotedSourcePath(options.baselinePath)} (over-limit folders: ${Object.keys(result.overLimit).length}, crate ceilings: ${Object.keys(sizes.crateCeilings).length}, lib.rs exceptions: ${Object.keys(production.overLimitLibFiles).length}).`,
      );
    }
    console.log(
      `Folder file count check passed: ${result.foldersChecked} folders, ${sizes.libraries.size} lib.rs files.`,
    );
    return 0;
  } catch (error) {
    console.error(
      `Folder file count check failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return 2;
  }
}

if (import.meta.main) process.exitCode = main();
