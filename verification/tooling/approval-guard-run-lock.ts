import { closeSync, openSync, readFileSync, rmSync, writeSync } from "node:fs";
import { z } from "zod";

/**
 * An exclusive lock a guard witness run holds on its scratch worktree and build directory.
 *
 * Two runs sharing one scratch checkout would apply each other's removals mid-build, so a
 * run takes this lock before touching the scratch checkout and keeps it to the end. The
 * lock file names the holding process; a lock whose process is gone may be reclaimed.
 */

const lockHolderSchema = z.strictObject({
  pid: z.number().int().positive(),
  acquiredAt: z.string().min(1),
});

export type RunLockHolder = z.infer<typeof lockHolderSchema>;

export interface RunLockOptions {
  readonly pid: number;
  /** The run's one clock; the lock records when it was taken, for the refusal message. */
  readonly now: () => Date;
  readonly isProcessAlive: (pid: number) => boolean;
}

/** `process.kill(pid, 0)` throws ESRCH only when no such process exists. */
export function isProcessAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code !== "ESRCH";
  }
}

function isAlreadyExists(error: unknown): boolean {
  return (error as NodeJS.ErrnoException).code === "EEXIST";
}

/** Creates `path` only if it does not exist, writing `holder`; `false` when it exists. */
function createExclusively(path: string, holder: RunLockHolder): boolean {
  let descriptor: number;
  try {
    descriptor = openSync(path, "wx");
  } catch (error) {
    if (isAlreadyExists(error)) return false;
    throw error;
  }
  try {
    writeSync(descriptor, `${JSON.stringify(holder)}\n`);
  } finally {
    closeSync(descriptor);
  }
  return true;
}

function readHolder(path: string): RunLockHolder | undefined {
  try {
    return lockHolderSchema.parse(JSON.parse(readFileSync(path, "utf8")));
  } catch {
    return undefined;
  }
}

function sameHolder(left: RunLockHolder | undefined, right: RunLockHolder): boolean {
  return left?.pid === right.pid && left.acquiredAt === right.acquiredAt;
}

/**
 * Replaces a dead holder's lock with ours. A second, short-lived lock serializes reclaimers,
 * so two runs finding the same dead holder cannot both take the lock.
 */
function reclaimStaleLock(path: string, stale: RunLockHolder, ours: RunLockHolder): void {
  const reclaimPath = `${path}.reclaim`;
  if (!createExclusively(reclaimPath, ours))
    throw new Error(
      `another guard witness run is reclaiming ${path}; if none is running, remove ${reclaimPath}`,
    );
  try {
    if (!sameHolder(readHolder(path), stale))
      throw new Error(`another guard witness run took ${path} first`);
    rmSync(path, { force: true });
    if (!createExclusively(path, ours))
      throw new Error(`another guard witness run took ${path} first`);
  } finally {
    rmSync(reclaimPath, { force: true });
  }
}

/**
 * Takes the lock at `path` for this run and returns the function that releases it.
 *
 * Refuses when a live process holds the lock or the lock file cannot be read; reclaims it
 * when its holder is gone. Release removes the file only while it still names this run.
 */
export function acquireRunLock(path: string, options: RunLockOptions): () => void {
  const ours = { pid: options.pid, acquiredAt: options.now().toISOString() };
  if (!createExclusively(path, ours)) {
    const holder = readHolder(path);
    if (holder === undefined)
      throw new Error(
        `${path} exists but names no guard witness run; if none is running, remove it`,
      );
    if (options.isProcessAlive(holder.pid))
      throw new Error(
        `another guard witness run (pid ${holder.pid}, since ${holder.acquiredAt}) holds ${path}`,
      );
    reclaimStaleLock(path, holder, ours);
  }
  return () => {
    if (sameHolder(readHolder(path), ours)) rmSync(path, { force: true });
  };
}

/** Takes every lock in order, releasing those already taken when a later one is refused. */
export function acquireRunLocks(paths: readonly string[], options: RunLockOptions): () => void {
  const releases: (() => void)[] = [];
  try {
    for (const path of paths) releases.push(acquireRunLock(path, options));
  } catch (error) {
    for (const release of releases.reverse()) release();
    throw error;
  }
  return () => {
    for (const release of releases.reverse()) release();
  };
}
