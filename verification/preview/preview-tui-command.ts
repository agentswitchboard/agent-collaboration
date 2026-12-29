import { spawn, spawnSync } from "node:child_process";
import { accessSync, existsSync, constants, readFileSync, statSync } from "node:fs";
import { join, resolve, isAbsolute } from "node:path";
import { walkNotRun } from "./preview-report.ts";
import { type ReadyState, type WalkReport, walkReportSchema } from "./preview-schemas.ts";

function bunPath(): string | undefined {
  for (const dir of ["/opt/homebrew/bin", ...(process.env["PATH"] ?? "").split(":")]) {
    if (!isAbsolute(dir)) continue;
    const binary = join(dir, "bun");
    try {
      accessSync(binary, constants.X_OK);
      if (statSync(binary).isFile()) return binary;
    } catch {
      continue;
    }
  }
  return undefined;
}

export async function automaticWalk(
  state: ReadyState,
  evidence: string,
  override?: string,
  tuiDir?: string,
  signal?: AbortSignal,
): Promise<WalkReport> {
  if (signal?.aborted) throw new Error("stopped by signal");
  const scripts = override ?? (tuiDir && join(tuiDir, "scripts/verification/tui"));
  if (!scripts) return walkNotRun("missing --tui-scripts-dir or app checkout");
  const rig = resolve(scripts, "native-journey-rig.ts");
  if (!statSync(rig, { throwIfNoEntry: false })?.isFile()) return walkNotRun("missing " + rig);
  const bun = bunPath();
  if (!bun) return walkNotRun("missing executable bun in /opt/homebrew/bin or PATH");
  const child = spawn(
    bun,
    [
      join(import.meta.dirname, "preview-tui-walk.ts"),
      "--state-dir",
      state.stateDirectory,
      "--evidence",
      evidence,
      "--tui-scripts-dir",
      resolve(scripts),
    ],
    {
      stdio: ["ignore", "ignore", "inherit"],
      env: { ...process.env, PREVIEW_NODE: process.execPath },
    },
  );
  await new Promise<void>((done, fail) => {
    const abort = () => {
      child.kill("SIGTERM");
    };
    const cleanup = () => signal?.removeEventListener("abort", abort);
    signal?.addEventListener("abort", abort, { once: true });
    child.once("error", (error) => {
      cleanup();
      fail(error);
    });
    child.once("close", (code, reason) => {
      cleanup();
      if (signal?.aborted) fail(new Error("stopped by signal"));
      else if (code !== 0) fail(new Error("app walk exited " + (reason ?? code)));
      else done();
    });
  });
  const report = readFileSync(join(evidence, "app-walk.json"), "utf8");
  return walkReportSchema.parse(JSON.parse(report));
}

/** Runs a walk that somebody else wrote. It gets the state and says where it wrote its rows. */
export function runWalkCommand(command: string, stateDirectory: string, output: string): void {
  if (existsSync(output))
    throw new Error(`stale ${output} already exists; use a fresh --evidence folder`);
  const result = spawnSync("/bin/sh", ["-c", command], {
    stdio: "inherit",
    env: {
      ...process.env,
      PREVIEW_STATE_FILE: join(stateDirectory, "state.json"),
      PREVIEW_WALK_OUTPUT: output,
    },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`the walk ended with ${result.signal ?? result.status}`);
  if (!existsSync(output))
    throw new Error(`the walk ended with ${result.status} and wrote no ${output}`);
}

export async function withInterruptSignal<Value>(
  work: (signal: AbortSignal) => Promise<Value>,
): Promise<Value> {
  const controller = new AbortController();
  const stopped = Promise.withResolvers<never>();
  const onSignal = (name: NodeJS.Signals): void => {
    const error = new Error(`stopped by ${name}`);
    stopped.reject(error);
    controller.abort(error);
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  try {
    return await Promise.race([stopped.promise, work(controller.signal)]);
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }
}
