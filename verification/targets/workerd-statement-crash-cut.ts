// The Rust workerd bridge's half of the statement-batch crash cuts
// (crates/collaboration-central-cloudflare/tests/support/workerd-bridge.mts). The Worker holds an
// armed owner's batch on a fetch to this barrier; the barrier reports where it
// was reached and answers only `continue` (an uncut control going on) or, once
// the owning workerd is dead, a refusal that settles its own pending answers.
// The Rust test reads the workerd process ID from stderr, kills that process
// with OS SIGKILL itself, and reads how the bridge saw it exit.
import childProcess, { ChildProcess } from "node:child_process";
import { basename } from "node:path";
import { Response, type V4FetchHandler } from "miniflare";

/** The status the Worker treats as "continue the held commit". */
const continueStatus = 204;

function report(event: string, detail: unknown): void {
  process.stderr.write(`${event} ${JSON.stringify(detail)}\n`);
}

export class StatementCrashCutBarrier {
  private readonly pending: ((response: Response) => void)[] = [];

  readonly handler: V4FetchHandler = async (request): Promise<Response> => {
    report("APPROVAL_CRASH_CUT_HELD", { path: new URL(request.url).pathname });
    return new Promise((resolve) => {
      this.pending.push(resolve);
    });
  };

  /** Lets every held control continue; returns how many were held. */
  continueHeld(): number {
    const held = this.pending.splice(0);
    for (const resolve of held) resolve(new Response(null, { status: continueStatus }));
    return held.length;
  }

  /** Settles the bridge's own pending answers once their caller is dead. */
  release(): void {
    for (const resolve of this.pending.splice(0)) resolve(new Response(null, { status: 503 }));
  }
}

/** The one workerd process a host started, and whether it has exited. */
export interface CapturedWorkerd {
  readonly exited: () => boolean;
}

/**
 * Wraps `spawn` from construction until `stop`, while one host starts, so the
 * bridge knows exactly the workerd process that owns the store.
 */
export class WorkerdSpawnCapture {
  private readonly original = childProcess.spawn;
  private readonly spawned: ChildProcess[] = [];

  constructor() {
    const { original, spawned } = this;
    Reflect.set(
      childProcess,
      "spawn",
      function capture(this: unknown, ...args: unknown[]): unknown {
        const child: unknown = Reflect.apply(original, this, args);
        if (child instanceof ChildProcess && basename(String(args[0])) === "workerd")
          spawned.push(child);
        return child;
      },
    );
  }

  /** Restores the original `spawn`. */
  stop(): void {
    Reflect.set(childProcess, "spawn", this.original);
  }

  /** The one workerd started; reports its PID, then its exit code and signal. */
  workerd(): CapturedWorkerd {
    const [runtime, ...others] = this.spawned;
    if (runtime?.pid === undefined || others.length !== 0)
      throw new Error(`expected exactly one workerd process, started ${this.spawned.length}`);
    let exited = runtime.exitCode !== null || runtime.signalCode !== null;
    runtime.once("exit", (code, signal) => {
      exited = true;
      report("WORKERD_EXITED", { code, signal });
    });
    report("WORKERD_PROCESS", { pid: runtime.pid });
    return { exited: () => exited };
  }
}
