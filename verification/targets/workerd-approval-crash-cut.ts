// Physical crash cuts for the Workerd approval witness. The witness Durable
// Object holds its approval commit on a barrier fetch this fixture never
// answers; the test then kills the owning workerd process with OS SIGKILL and
// takes the first logical SQLite snapshot of the Durable Object's files (a
// separate `sqlite3 .dump` under `PRAGMA query_only = ON`) before any product
// reopen or retry.
import assert from "node:assert/strict";
import childProcess, { ChildProcess, execFileSync } from "node:child_process";
import { once } from "node:events";
import { chmod, cp, readdir } from "node:fs/promises";
import { basename, join, relative } from "node:path";
import { Response, type V4FetchHandler } from "miniflare";
import { centralTestBundle, WorkerdStorage } from "./workerd-storage.ts";
import type { WitnessCrashCut } from "./workerd-approval-store-witness.ts";

const barrierPaths: Readonly<Record<WitnessCrashCut, string>> = {
  beforeCommit: "/before-commit",
  afterCommit: "/after-commit",
};

/** The service the witness fetches at its cut; it answers only after the kill. */
class CrashCutBarrier {
  private reached: ((path: string) => void) | undefined;
  readonly held: Promise<string>;
  private readonly releases: (() => void)[] = [];

  constructor() {
    this.held = new Promise((resolve) => {
      this.reached = resolve;
    });
  }

  readonly handler: V4FetchHandler = async (request): Promise<Response> => {
    this.reached?.(new URL(request.url).pathname);
    return new Promise((resolve) => {
      this.releases.push(() => resolve(new Response(null, { status: 503 })));
    });
  };

  /** Settles the fixture's own pending answers once their caller is dead. */
  release(): void {
    for (const release of this.releases.splice(0)) release();
  }
}

/**
 * Starts a host whose one workerd child is captured, so the test can kill
 * exactly that process. `spawn` is wrapped only while this host starts.
 */
async function startCapturingWorkerd(
  persistenceDirectory: string,
  barrier: CrashCutBarrier | undefined,
): Promise<{ storage: WorkerdStorage; runtime: ChildProcess | undefined }> {
  const original = childProcess.spawn;
  const spawned: ChildProcess[] = [];
  Reflect.set(childProcess, "spawn", function capture(this: unknown, ...args: unknown[]): unknown {
    const child: unknown = Reflect.apply(original, this, args);
    if (child instanceof ChildProcess && basename(String(args[0])) === "workerd")
      spawned.push(child);
    return child;
  });
  let storage: WorkerdStorage;
  try {
    storage = await WorkerdStorage.start(
      {
        ...centralTestBundle(),
        ...(barrier === undefined ? {} : { approvalCrashCut: barrier.handler }),
      },
      undefined,
      undefined,
      { persistenceDirectory },
    );
  } finally {
    Reflect.set(childProcess, "spawn", original);
  }
  assert.equal(spawned.length, 1, "exactly one workerd process must own the store");
  return { storage, runtime: spawned[0] };
}

/** Runs `work` on a host over `persistenceDirectory`, then disposes it in order. */
export async function withWorkerd<T>(
  persistenceDirectory: string,
  work: (storage: WorkerdStorage) => Promise<T>,
): Promise<T> {
  const { storage } = await startCapturingWorkerd(persistenceDirectory, undefined);
  try {
    return await work(storage);
  } finally {
    await storage.close();
  }
}

/**
 * Sends `dispatch` to a fresh host with a barrier, waits until the witness
 * holds at `cut`, kills the owning workerd with SIGKILL and observes its exit.
 * The dispatched call must end without a reply.
 */
export async function killWorkerdAtCut(
  persistenceDirectory: string,
  cut: WitnessCrashCut,
  dispatch: (storage: WorkerdStorage) => Promise<unknown>,
): Promise<void> {
  const barrier = new CrashCutBarrier();
  const { storage, runtime } = await startCapturingWorkerd(persistenceDirectory, barrier);
  assert.ok(runtime !== undefined && runtime.pid !== undefined);
  try {
    const call = dispatch(storage).then(
      (reply) => ({ replied: true as const, reply }),
      () => ({ replied: false as const }),
    );
    const reached = await Promise.race([
      barrier.held,
      call.then((ended) => {
        throw new Error(`the witness answered before holding at ${cut}: ${JSON.stringify(ended)}`);
      }),
    ]);
    assert.equal(reached, barrierPaths[cut]);
    const exited = once(runtime, "exit");
    assert.equal(runtime.kill("SIGKILL"), true);
    const [code, signal] = await exited;
    assert.deepEqual({ code, signal }, { code: null, signal: "SIGKILL" });
    assert.deepEqual(await call, { replied: false }, "a killed owner must not reply");
  } finally {
    barrier.release();
    await storage.close().catch((error: unknown) => {
      // Disposal after the owner's death may report the lost runtime; the
      // test's oracle is the store image, not disposal.
      assert.ok(error instanceof Error);
    });
  }
}

/** A byte copy of a closed store directory for an uncut control apply. */
export async function copyStore(from: string, to: string): Promise<void> {
  await cp(from, to, { recursive: true, errorOnExist: true, force: false });
  await chmod(to, 0o700);
}

/**
 * sqlite3 can exit 0 after printing an error (`ERROR:` or its `/**** ERROR:`
 * banner) and `ROLLBACK;`. Only a dump with no error line whose last non-empty
 * line is exactly `COMMIT;` is a whole image.
 */
function isCompleteDump(dump: string): boolean {
  const lines = dump.split("\n");
  if (lines.some((line) => line.startsWith("ERROR:") || line.startsWith("/**** ERROR:")))
    return false;
  return lines.map((line) => line.trim()).findLast((line) => line !== "") === "COMMIT;";
}

/**
 * Every schema object and row of every SQLite file under the persistence
 * directory, read by a separate sqlite3 process with `PRAGMA query_only = ON`.
 * No workerd runs: this is the first logical SQLite snapshot before any product
 * reopen, migration, recovery or retry. It does not claim the file and WAL
 * bytes stay untouched; sqlite3 itself may checkpoint or recover the WAL.
 * Each dump must pass `isCompleteDump`.
 */
export async function wholeStoreImage(persistenceDirectory: string): Promise<string> {
  const entries = await readdir(persistenceDirectory, { recursive: true, withFileTypes: true });
  const files = entries
    .filter((entry) => entry.isFile() && entry.name.endsWith(".sqlite"))
    .map((entry) => join(entry.parentPath, entry.name))
    .sort();
  assert.ok(files.length > 0, "the persistence directory must hold a SQLite store");
  const images = files.map((file) => {
    const dump = execFileSync(
      "sqlite3",
      ["-batch", "-cmd", ".timeout 5000", "-cmd", "PRAGMA query_only = ON;", file, ".dump"],
      { encoding: "utf8" },
    );
    assert.ok(
      isCompleteDump(dump),
      `sqlite3 printed an incomplete or failed dump of ${file}:\n${dump}`,
    );
    return `-- ${relative(persistenceDirectory, file)}\n${dump}`;
  });
  const image = images.join("");
  assert.match(image, /approval_lifecycle_requests/);
  return image;
}

const uuidPattern = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
/** 2001-09-09: the witness mints on its injected clock, far below any fixture-supplied id. */
const injectedClockCeilingMs = 1_000_000_000_000;

/**
 * An image comparable with one from another copy of the store. The witness
 * mints identifiers from its injected clock with random bits, so two copies
 * mint different ones. Each such UUIDv7 absent from `preImage` is renamed by
 * first appearance; fixture-supplied identifiers and every other value stay
 * exact.
 */
export function comparableAcrossCopies(image: string, preImage: string): string {
  const existing = new Set(preImage.match(uuidPattern) ?? []);
  const renamed = new Map<string, string>();
  return image.replace(uuidPattern, (id) => {
    if (existing.has(id)) return id;
    const timestampMs = Number.parseInt(id.slice(0, 8) + id.slice(9, 13), 16);
    if (id[14] !== "7" || timestampMs >= injectedClockCeilingMs) return id;
    const name = renamed.get(id) ?? `<minted ${renamed.size + 1}>`;
    renamed.set(id, name);
    return name;
  });
}
