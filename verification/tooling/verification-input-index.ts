import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { posix } from "node:path";

/**
 * Who outside the verification package depends on a file inside it.
 *
 * Rust tests launch verification fixtures by repository path or by file name,
 * those fixtures import modules across the package, and CI jobs run some
 * verification scripts as Rust or Worker guards. The CI planner uses this
 * index so that a verification-only change still reaches the jobs that run it.
 */
export interface VerificationInputIndex {
  /**
   * Repository paths outside `verification/` that launch, read or import this
   * path, directly or through other verification files that do.
   */
  consumersOf(path: string): ReadonlySet<string>;
  /** A guard script a CI job runs (named in the CI workflow), or a module it imports. */
  isCiGuardInput(path: string): boolean;
  /** A Central Worker TypeScript target the Worker job runs, or a module it imports. */
  isWorkerTargetInput(path: string): boolean;
  /**
   * The innermost directory with a tracked Cargo.toml that contains this path
   * (the repository root's workspace manifest excluded), before Cargo
   * metadata is available.
   */
  owningPackageDirectory(path: string): string | undefined;
}

/** Tracked file contents at the revision under test. */
export interface RepositorySnapshot {
  readonly trackedPaths: readonly string[];
  readText(path: string): string | undefined;
}

const verificationRoot = "verification/";
const ciWorkflowPath = ".github/workflows/ci.yml";
const workerTargetDirectory = "verification/targets/";
const scannedExtensions = /\.(?:rs|toml|ts|mts|cts|mjs|js|json|sh|ya?ml)$/;
const importableExtensions = /\.(?:ts|mts|cts|mjs|js)$/;
const unscannedDirectories = ["docs/", "tmp/", "agent-skills/", ".agents/", ".claude/"];
// A repository-relative mention: either at a token start or after "../" or "/"
// that follows a non-name character (concat!(MANIFEST_DIR, "/../../verification/...")).
// "scripts/verification/tui" names a different tree and is not a mention.
const verificationMention =
  /(?<![A-Za-z0-9_-]\/)(?<![A-Za-z0-9_.-])verification\/[A-Za-z0-9_./-]+/g;
const quotedFileName = /["'`]([A-Za-z0-9_.-]+\.(?:ts|mts|mjs|js|json|ndjson))["'`]/g;
const relativeImport = /(?:\bfrom|\bimport)\s*\(?\s*["'](\.{1,2}\/[^"']+)["']/g;

function addEdge(edges: Map<string, Set<string>>, from: string, to: string): void {
  const targets = edges.get(from) ?? new Set<string>();
  targets.add(to);
  edges.set(from, targets);
}

function trimMention(mention: string): string {
  return mention.replace(/[./]+$/, "");
}

function resolveImport(
  importer: string,
  specifier: string,
  tracked: ReadonlySet<string>,
): string | undefined {
  const base = posix.normalize(posix.join(posix.dirname(importer), specifier));
  return [base, `${base}.ts`, `${base}.mts`, `${base}/index.ts`].find((candidate) =>
    tracked.has(candidate),
  );
}

function forwardClosure(
  roots: Iterable<string>,
  imports: ReadonlyMap<string, ReadonlySet<string>>,
): Set<string> {
  const closure = new Set<string>();
  const queue = [...roots];
  while (queue.length > 0) {
    const current = queue.pop();
    if (current === undefined || closure.has(current)) continue;
    closure.add(current);
    for (const next of imports.get(current) ?? []) queue.push(next);
  }
  return closure;
}

export function buildVerificationInputIndex(snapshot: RepositorySnapshot): VerificationInputIndex {
  const tracked = new Set(snapshot.trackedPaths);
  // Mentioned path (file or directory) -> files that mention it.
  const mentionedBy = new Map<string, Set<string>>();
  // Quoted file name -> files that quote it (fixtures launched by name).
  const quotedBy = new Map<string, Set<string>>();
  // Importer -> imported verification files, and the reverse.
  const imports = new Map<string, Set<string>>();
  const importedBy = new Map<string, Set<string>>();

  for (const path of snapshot.trackedPaths) {
    if (!scannedExtensions.test(path)) continue;
    if (unscannedDirectories.some((directory) => path.startsWith(directory))) continue;
    const text = snapshot.readText(path);
    if (text === undefined) continue;
    for (const match of text.matchAll(verificationMention)) {
      const mention = trimMention(match[0]);
      if (mention !== path) addEdge(mentionedBy, mention, path);
    }
    if (!path.startsWith(verificationRoot)) {
      for (const match of text.matchAll(quotedFileName)) {
        const name = match[1];
        if (name !== undefined) addEdge(quotedBy, name, path);
      }
    }
    if (importableExtensions.test(path)) {
      for (const match of text.matchAll(relativeImport)) {
        const specifier = match[1];
        if (specifier === undefined) continue;
        const target = resolveImport(path, specifier, tracked);
        if (target === undefined || !target.startsWith(verificationRoot)) continue;
        addEdge(imports, path, target);
        addEdge(importedBy, target, path);
      }
    }
  }

  // Directories that something outside verification/ names as a whole; files
  // under such a directory may be launched by bare file name.
  const launchDirectories = [...mentionedBy.keys()].filter(
    (mention) =>
      !tracked.has(mention) &&
      [...(mentionedBy.get(mention) ?? [])].some((path) => !path.startsWith(verificationRoot)),
  );

  function directReferrers(path: string): Set<string> {
    const referrers = new Set<string>();
    for (const referrer of mentionedBy.get(path) ?? []) referrers.add(referrer);
    for (const importer of importedBy.get(path) ?? []) referrers.add(importer);
    const inLaunchDirectory = launchDirectories.some((directory) =>
      path.startsWith(`${directory}/`),
    );
    if (inLaunchDirectory) {
      for (const referrer of quotedBy.get(posix.basename(path)) ?? []) referrers.add(referrer);
    }
    return referrers;
  }

  const consumerCache = new Map<string, ReadonlySet<string>>();
  function consumersOf(path: string): ReadonlySet<string> {
    const cached = consumerCache.get(path);
    if (cached !== undefined) return cached;
    const consumers = new Set<string>();
    const visited = new Set<string>([path]);
    const queue = [path];
    while (queue.length > 0) {
      const current = queue.pop();
      if (current === undefined) continue;
      for (const referrer of directReferrers(current)) {
        if (!referrer.startsWith(verificationRoot)) {
          consumers.add(referrer);
        } else if (!visited.has(referrer)) {
          visited.add(referrer);
          queue.push(referrer);
        }
      }
    }
    consumerCache.set(path, consumers);
    return consumers;
  }

  const ciText = snapshot.readText(ciWorkflowPath) ?? "";
  const guardRoots = [...ciText.matchAll(verificationMention)]
    .map((match) => trimMention(match[0]))
    .filter((mention) => tracked.has(mention) && importableExtensions.test(mention));
  const guardInputs = forwardClosure(guardRoots, imports);
  const workerTargetInputs = forwardClosure(
    snapshot.trackedPaths.filter((path) => path.startsWith(workerTargetDirectory)),
    imports,
  );

  const packageDirectories = snapshot.trackedPaths
    .filter((path) => path.endsWith("/Cargo.toml"))
    .map((path) => posix.dirname(path))
    .sort((left, right) => right.length - left.length);

  return {
    consumersOf,
    isCiGuardInput: (path) => guardInputs.has(path),
    isWorkerTargetInput: (path) =>
      path.startsWith(workerTargetDirectory) || workerTargetInputs.has(path),
    owningPackageDirectory: (path) =>
      packageDirectories.find((directory) => path.startsWith(`${directory}/`)),
  };
}

export function loadRepositorySnapshot(repositoryRoot: string): RepositorySnapshot {
  const listing = spawnSync("git", ["ls-files", "-z"], {
    cwd: repositoryRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (listing.error !== undefined) throw listing.error;
  if (listing.status !== 0) throw new Error(`git ls-files failed: ${listing.stderr.trim()}`);
  return {
    trackedPaths: listing.stdout.split("\0").filter(Boolean),
    readText(path) {
      try {
        return readFileSync(posix.join(repositoryRoot, path), "utf8");
      } catch {
        // A tracked path deleted from the working tree has no text to scan.
        return undefined;
      }
    },
  };
}
