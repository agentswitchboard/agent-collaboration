import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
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

/**
 * Creates or refreshes the scratch worktree under `scratchRoot` and overlays live changes.
 *
 * Refreshing only removes the untracked files a previous overlay recorded writing, then
 * force-checks-out HEAD inside the scratch worktree; nothing outside `scratchRoot` changes.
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
  if (existsSync(join(root, ".git"))) {
    forgetPreviousOverlay(statePath, root);
    git(runner, root, ["checkout", "--quiet", "--force", "--detach", sourceCommit]);
  } else {
    git(runner, repositoryRoot, ["worktree", "add", "--quiet", "--detach", root, sourceCommit]);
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
