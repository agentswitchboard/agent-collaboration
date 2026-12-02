import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { z } from "zod";
import type { CommandRunner } from "./process-command.ts";

/**
 * The scratch checkout guard removals are applied to.
 *
 * It is a detached Git worktree at the live checkout's HEAD with the live checkout's
 * uncommitted changes copied over it, so unfinished tests are witnessed too. The live
 * checkout is never written.
 */
export interface ScratchCheckout {
  readonly root: string;
  readonly sourceCommit: string;
  readonly overlayPaths: readonly string[];
  readonly snapshot: ScratchSnapshot;
}

/** Git's view of the scratch checkout plus a digest of every file Git reports as changed. */
export interface ScratchSnapshot {
  readonly status: string;
  readonly digests: ReadonlyMap<string, string>;
}

interface LiveChange {
  readonly path: string;
  readonly deleted: boolean;
  readonly untracked: boolean;
}

const overlayStateSchema = z.strictObject({ untrackedPaths: z.array(z.string()) });

function git(runner: CommandRunner, cwd: string, arguments_: readonly string[]): string {
  const result = runner(["git", ...arguments_], { cwd });
  if (result.status !== 0)
    throw new Error(`git ${arguments_.join(" ")} exited ${result.status}: ${result.stderr.trim()}`);
  return result.stdout;
}

/** Parses `git status --porcelain=v1 -z`, following each rename to its new path. */
export function parsePorcelainStatus(output: string): LiveChange[] {
  const fields = output.split("\0");
  const changes: LiveChange[] = [];
  for (let index = 0; index < fields.length; index++) {
    const field = fields[index];
    if (field === undefined || field.length < 4) continue;
    const code = field.slice(0, 2);
    const path = field.slice(3);
    if (code.startsWith("R") || code.startsWith("C")) index++;
    changes.push({ path, deleted: code.includes("D"), untracked: code === "??" });
  }
  return changes;
}

function statusOf(runner: CommandRunner, root: string): string {
  return git(runner, root, ["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
}

export function snapshotScratch(runner: CommandRunner, root: string): ScratchSnapshot {
  const status = statusOf(runner, root);
  const digests = new Map<string, string>();
  for (const change of parsePorcelainStatus(status)) {
    if (change.deleted) continue;
    const contents = readFileSync(join(root, change.path));
    digests.set(change.path, createHash("sha256").update(contents).digest("hex"));
  }
  return { status, digests };
}

/** Throws when the scratch checkout differs from the snapshot taken before any removal. */
export function verifyScratchUnchanged(runner: CommandRunner, scratch: ScratchCheckout): void {
  const now = snapshotScratch(runner, scratch.root);
  const changed =
    now.status !== scratch.snapshot.status ||
    now.digests.size !== scratch.snapshot.digests.size ||
    [...now.digests].some(([path, digest]) => scratch.snapshot.digests.get(path) !== digest);
  if (changed) throw new Error(`scratch checkout ${scratch.root} changed during the guard run`);
}

function forgetPreviousOverlay(statePath: string, worktree: string): void {
  if (!existsSync(statePath)) return;
  const state = overlayStateSchema.parse(JSON.parse(readFileSync(statePath, "utf8")));
  for (const path of state.untrackedPaths) rmSync(join(worktree, path), { force: true });
}

/** The file the runner writes into each scratch worktree it creates. */
export const scratchOwnerMarkerName = ".approval-guard-scratch-owner.json";

const scratchOwnerMarkerSchema = z.strictObject({
  owner: z.literal("approval-guard-witness"),
  repositoryRoot: z.string().min(1),
  worktree: z.string().min(1),
});

function writeOwnerMarker(repositoryRoot: string, worktree: string): void {
  const marker = { owner: "approval-guard-witness", repositoryRoot, worktree };
  writeFileSync(join(worktree, scratchOwnerMarkerName), `${JSON.stringify(marker, null, 2)}\n`);
}

function commonGitDirectory(runner: CommandRunner, cwd: string): string {
  return git(runner, cwd, ["rev-parse", "--path-format=absolute", "--git-common-dir"]).trim();
}

/**
 * Refuses an existing directory unless this runner created it as a worktree of this
 * repository: it must hold a valid owner marker naming both, and Git must agree that it is
 * a worktree of the same repository. Only then may it be force-checked-out and cleaned.
 */
export function assertRunnerOwnedScratch(
  runner: CommandRunner,
  repositoryRoot: string,
  worktree: string,
): void {
  const refusal = (reason: string) =>
    new Error(
      `refusing to reuse ${worktree}: ${reason}. The guard witness runner only refreshes ` +
        `worktrees it created; remove this one or choose another --scratch-root`,
    );
  const markerPath = join(worktree, scratchOwnerMarkerName);
  if (!existsSync(join(worktree, ".git"))) throw refusal("it is not a Git worktree");
  if (!existsSync(markerPath)) throw refusal(`it has no ${scratchOwnerMarkerName}`);
  const marker = scratchOwnerMarkerSchema.safeParse(readJson(markerPath));
  if (!marker.success) throw refusal(`its ${scratchOwnerMarkerName} is not a runner owner marker`);
  if (marker.data.repositoryRoot !== repositoryRoot || marker.data.worktree !== worktree)
    throw refusal(`its ${scratchOwnerMarkerName} names another repository or worktree`);
  if (commonGitDirectory(runner, worktree) !== commonGitDirectory(runner, repositoryRoot))
    throw refusal("Git reports it belongs to another repository");
}

function readJson(path: string): unknown {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return undefined;
  }
}

function contains(parent: string, child: string): boolean {
  const path = relative(parent, child);
  return path === "" || (!path.startsWith("..") && !isAbsolute(path));
}

/** How many symbolic links `canonicalizePath` follows before it refuses the path. */
const symlinkLimit = 40;

/**
 * The absolute path `path` names once every symbolic link along it is followed, whether or
 * not the path exists yet.
 *
 * The nearest existing ancestor is resolved through `realpathSync` and the segments below it
 * that do not exist yet are appended unchanged, so `<link>/child` resolves through `<link>`
 * before anything is created. A dangling link is followed to the path it names. Paths are
 * canonicalized before any overlap check, so a symlink cannot route a build directory into
 * the live `target` or another scratch root.
 */
export function canonicalizePath(path: string, followed = 0): string {
  if (followed > symlinkLimit) throw new Error(`too many symbolic links resolving ${path}`);
  const missing: string[] = [];
  let existing = resolve(path);
  for (;;) {
    if (existsSync(existing)) return join(realpathSync(existing), ...missing);
    const dangling = danglingLinkTarget(existing);
    if (dangling !== undefined) return canonicalizePath(join(dangling, ...missing), followed + 1);
    const parent = dirname(existing);
    if (parent === existing) return join(existing, ...missing);
    missing.unshift(basename(existing));
    existing = parent;
  }
}

/** The absolute path a symbolic link at `path` names when that path does not exist. */
function danglingLinkTarget(path: string): string | undefined {
  try {
    if (!lstatSync(path).isSymbolicLink()) return undefined;
  } catch {
    return undefined;
  }
  return resolve(dirname(path), readlinkSync(path));
}

/** Files that mark a directory as some guard witness run's scratch root. */
const scratchRootMarkers = ["run.lock", "overlay.json", join("worktree", scratchOwnerMarkerName)];

/** The nearest directory at or above `path` that is a scratch root or a runner-owned worktree. */
function enclosingScratch(path: string): string | undefined {
  for (let directory = path; ; directory = dirname(directory)) {
    const marked =
      scratchRootMarkers.some((marker) => existsSync(join(directory, marker))) ||
      existsSync(join(directory, scratchOwnerMarkerName));
    if (marked) return directory;
    if (dirname(directory) === directory) return undefined;
  }
}

/**
 * The build directory a scratch run compiles into, refused when it shares artifacts with
 * the live checkout's own builds or with another scratch run.
 *
 * Cargo names workspace-crate artifacts by workspace-relative paths and checks freshness by
 * source mtime, so a build directory shared with the live checkout would let a later live
 * build reuse an artifact compiled with a guard removed. The directory may sit inside the
 * live `target` only inside the runner's own scratch root, never inside `target/debug`,
 * and it may never be or contain the live `target`. It defaults to `<scratchRoot>/target`,
 * beside the scratch worktree, and may not sit inside that worktree (which the runner checks
 * out and cleans) or inside another scratch root or runner-owned worktree. Its `debug`
 * profile directory, where Cargo writes, must resolve inside it and may not overlap the live
 * `target/debug`, the scratch worktree or another scratch root either. Every path is
 * canonicalized (see `canonicalizePath`) before these checks, and the canonical directory is
 * returned. Whichever directory is chosen, a run also locks it (see `buildLockName`), so two
 * runs naming the same build directory by any path contend for one lock.
 */
export function scratchTargetDirectory(
  repositoryRoot: string,
  scratchRoot: string,
  requested: string | undefined,
): string {
  const root = canonicalizePath(scratchRoot);
  const target = canonicalizePath(requested ?? join(root, "target"));
  // The repository's `target` entry may itself be a symlink: check both the entry and the
  // directory it resolves to, and resolve `debug` and the worktree the same way.
  const liveTargetEntry = join(canonicalizePath(repositoryRoot), "target");
  const liveTarget = canonicalizePath(liveTargetEntry);
  const liveDebugEntry = join(liveTarget, "debug");
  const liveDebug = canonicalizePath(liveDebugEntry);
  const worktree = canonicalizePath(join(root, "worktree"));
  // Cargo writes the witness build's `debug` profile here; a symlink there or at the live
  // `target/debug` can make the two profiles share artifacts, so both sides are checked.
  const witnessDebug = canonicalizePath(join(target, "debug"));
  const refusal = (reason: string) => new Error(`refusing build directory ${target}: ${reason}`);
  if (contains(target, liveTarget) || contains(target, liveTargetEntry))
    throw refusal(`it is or contains the live ${liveTarget}`);
  if (contains(liveDebug, target) || contains(liveDebugEntry, target))
    throw refusal(`it is inside the live ${liveDebug}`);
  if (contains(liveTarget, target) && (!contains(root, target) || target === root))
    throw refusal(`it is inside the live ${liveTarget} but outside the scratch root ${root}`);
  if (contains(worktree, target)) throw refusal(`it is inside the scratch worktree ${worktree}`);
  if (!contains(target, witnessDebug))
    throw refusal(`its debug profile directory resolves outside it, to ${witnessDebug}`);
  for (const live of [liveDebug, liveDebugEntry])
    if (overlaps(target, live) || overlaps(witnessDebug, live))
      throw refusal(`it or its debug profile directory ${witnessDebug} overlaps the live ${live}`);
  if (contains(liveTarget, witnessDebug) && !contains(root, witnessDebug))
    throw refusal(`its debug profile directory ${witnessDebug} is inside the live ${liveTarget}`);
  if (overlaps(worktree, target) || overlaps(worktree, witnessDebug))
    throw refusal(`it or its debug profile directory overlaps the scratch worktree ${worktree}`);
  for (const path of [target, witnessDebug]) {
    const enclosing = enclosingScratch(path);
    if (enclosing !== undefined && enclosing !== root)
      throw refusal(`it is inside another guard witness scratch root or worktree ${enclosing}`);
  }
  return target;
}

/** Whether one of the two paths is, or lies inside, the other. */
function overlaps(left: string, right: string): boolean {
  return contains(left, right) || contains(right, left);
}

/** The lock every run takes inside its canonical build directory, whatever path named it. */
export const buildLockName = ".approval-guard-build.lock";

/**
 * Creates or refreshes the scratch worktree under `scratchRoot` and overlays live changes.
 *
 * A new worktree gets the runner's owner marker. An existing one is refreshed only when it
 * carries that marker for this repository: refreshing removes the untracked files a previous
 * overlay recorded writing, then force-checks-out HEAD inside the scratch worktree; nothing
 * outside `scratchRoot` changes. The caller must hold the run lock for `scratchRoot`.
 */
export function prepareScratch(
  runner: CommandRunner,
  repositoryRoot: string,
  scratchRoot: string,
): ScratchCheckout {
  const sourceCommit = git(runner, repositoryRoot, ["rev-parse", "HEAD"]).trim();
  const root = join(scratchRoot, "worktree");
  const statePath = join(scratchRoot, "overlay.json");
  mkdirSync(scratchRoot, { recursive: true });
  if (existsSync(root)) {
    assertRunnerOwnedScratch(runner, repositoryRoot, root);
    forgetPreviousOverlay(statePath, root);
    git(runner, root, ["checkout", "--quiet", "--force", "--detach", sourceCommit]);
  } else {
    git(runner, repositoryRoot, ["worktree", "add", "--quiet", "--detach", root, sourceCommit]);
    writeOwnerMarker(repositoryRoot, root);
  }
  const changes = parsePorcelainStatus(statusOf(runner, repositoryRoot));
  for (const change of changes) {
    const target = join(root, change.path);
    if (change.deleted) {
      rmSync(target, { force: true });
      continue;
    }
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(join(repositoryRoot, change.path), target);
  }
  const untrackedPaths = changes.filter((change) => change.untracked).map((change) => change.path);
  writeFileSync(statePath, `${JSON.stringify({ untrackedPaths }, null, 2)}\n`);
  return {
    root,
    sourceCommit,
    overlayPaths: changes.map((change) => change.path),
    snapshot: snapshotScratch(runner, root),
  };
}
