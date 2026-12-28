import { spawnSync } from "node:child_process";
import { accessSync, constants, readFileSync, statSync } from "node:fs";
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

export function automaticWalk(
  state: ReadyState,
  evidence: string,
  override?: string,
  tuiDir?: string,
): WalkReport {
  const scripts = override ?? (tuiDir && join(tuiDir, "scripts/verification/tui"));
  if (!scripts) return walkNotRun("missing --tui-scripts-dir or app checkout");
  const rig = resolve(scripts, "native-journey-rig.ts");
  if (!statSync(rig, { throwIfNoEntry: false })?.isFile()) return walkNotRun("missing " + rig);
  const bun = bunPath();
  if (!bun) return walkNotRun("missing executable bun in /opt/homebrew/bin or PATH");
  const result = spawnSync(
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
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      env: { ...process.env, PREVIEW_NODE: process.execPath },
    },
  );
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error("app walk exited " + result.status);
  const report = readFileSync(join(evidence, "app-walk.json"), "utf8");
  return walkReportSchema.parse(JSON.parse(report));
}
