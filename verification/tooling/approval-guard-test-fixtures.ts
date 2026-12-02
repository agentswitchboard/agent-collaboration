import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { TestContext } from "node:test";
import type { WitnessedRemoval } from "./approval-guard-manifest.ts";

/**
 * Fixtures shared by the guard witness runner's tests: one guarded source file and the
 * witnessed removal that targets it.
 */

/** The guarded source every fixture workspace and fixture repository starts from. */
export const guardedSource = "fn admit(organization: u8) -> bool {\n    organization == 1\n}\n";

/** The test the fixture removal names. */
export const guardSelector = "scope::other_organization_is_refused";

/** A witnessed removal of the fixture's organization check, with `overrides` applied. */
export function witnessedRemoval(overrides: Partial<WitnessedRemoval> = {}): WitnessedRemoval {
  return {
    site: "organization check",
    file: "src/guard.rs",
    find: "organization == 1",
    replace: "true",
    package: "fleet-approvals",
    testTarget: "integration",
    testSelector: guardSelector,
    expectedFailureSignal: "RunNotRegistered",
    ...overrides,
  };
}

/** A fresh directory under the system temporary directory, removed after the test. */
export function temporaryDirectory(context: TestContext, prefix: string): string {
  const path = mkdtempSync(join(tmpdir(), prefix));
  context.after(() => rmSync(path, { recursive: true, force: true }));
  return path;
}
