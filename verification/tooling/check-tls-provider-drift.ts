/**
 * TLS provider drift scanner (pq-cryptography/DEL-03 R12, V10): fails when a build site can
 * compile Rust without the TLS provider graph gate.
 *
 * - `.github/workflows/ci.yml` and `release.yml`: every `cargo` / `worker-build` command is
 *   classified and each compiling one has a matching, earlier, non-ignored gate in its step
 *   (`tls-drift-workflows.ts`);
 * - every TypeScript module under `verification/` (tests aside): call sites are classified and
 *   compiling ones can run only through the gate (`tls-drift-typescript.ts`).
 *
 * Usage, from the repository root: node verification/tooling/check-tls-provider-drift.ts
 */
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { typeScriptViolations } from "./tls-drift-typescript.ts";
import { workflowViolations } from "./tls-drift-workflows.ts";

export const scannedWorkflows: readonly string[] = [
  ".github/workflows/ci.yml",
  ".github/workflows/release.yml",
];

function typeScriptModules(repositoryRoot: string, directory: string): string[] {
  const modules: string[] = [];
  for (const entry of readdirSync(join(repositoryRoot, directory))) {
    if (entry === "node_modules") continue;
    const path = join(directory, entry);
    if (statSync(join(repositoryRoot, path)).isDirectory())
      modules.push(...typeScriptModules(repositoryRoot, path));
    else if (/\.(c|m)?ts$/.test(entry) && !/\.test\.(c|m)?ts$/.test(entry)) modules.push(path);
  }
  return modules;
}

/** Every drift violation in the repository at `repositoryRoot`. */
export function driftViolations(repositoryRoot: string): string[] {
  const violations: string[] = [];
  for (const workflow of scannedWorkflows)
    violations.push(
      ...workflowViolations(workflow, readFileSync(join(repositoryRoot, workflow), "utf8")),
    );
  for (const module of typeScriptModules(repositoryRoot, "verification")) {
    const file = relative(repositoryRoot, join(repositoryRoot, module));
    violations.push(
      ...typeScriptViolations(file, readFileSync(join(repositoryRoot, module), "utf8")),
    );
  }
  return violations;
}

export function main(repositoryRoot: string = process.cwd()): number {
  const violations = driftViolations(repositoryRoot);
  if (violations.length > 0) {
    console.error(
      `TLS provider drift: ${violations.length} violations\n  ${violations.join("\n  ")}`,
    );
    return 1;
  }
  console.log("TLS provider drift: every compiling build site is gated");
  return 0;
}

if (import.meta.main) process.exitCode = main();
