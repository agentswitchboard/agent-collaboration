// Verification entry point. --staging-message DECLARATION observes a Claude notice
// through staging Central; --d1-plan prints the D1 O1-O11 checklist with no launch;
// --d1-readback DECLARATION reads stopped task stores. A bare declaration refuses
// with exit 2: the two-Mac harness is unavailable until deliverable C.
// Usage: node verification/run.ts --help
import { readFile } from "node:fs/promises";
import { encode } from "./exact-json.ts";
import { crossMachineUnavailable } from "./run-setup.ts";
import { assessD1Coverage, d1Observations } from "./observations/central/d1-coverage.ts";
import { d1ReadbackSchema, readD1Stores } from "./observations/central/d1-sqlite-readback.ts";
import { runStagingMessage } from "./observations/central/staging-message.ts";

function printPreparation(): boolean {
  if (process.argv.length === 3 && process.argv[2] === "--help") {
    process.stdout.write(
      "node verification/run.ts PRIVATE_DECLARATION.json\n" +
        `${crossMachineUnavailable}\n` +
        "node verification/run.ts --staging-message PRIVATE_DECLARATION.json\n" +
        "Observe an idle or running Claude notice through staging Central, optionally with a declared sender handoff.\n" +
        "node verification/run.ts --d1-plan\n" +
        "Print D1 O1–O11 requirements and all-open coverage. No launch, network, credentials or writes.\n" +
        "node verification/run.ts --d1-readback PRIVATE_DECLARATION.json\n" +
        "Read exact stopped task stores after consumer checks.\n" +
        "D1 full outcome credit requires declared controls/target. D1 staging remains unavailable.\n",
    );
    return true;
  }
  if (process.argv.length === 3 && process.argv[2] === "--d1-plan") {
    process.stdout.write(
      `${encode({
        suite: "d1-central-layout-and-mail",
        verificationDesign:
          "docs/specs/2026-11-02-central-storage-reset/verification-design/d1-central-layout-and-mail.md",
        executed: false,
        productProofEligible: false,
        observations: d1Observations,
        outcomes: Object.fromEntries(assessD1Coverage({ backend: "tokio", checks: new Map() })),
      })}\n`,
    );
    return true;
  }
  return false;
}
async function runD1Action(): Promise<boolean> {
  if (process.argv.length === 4 && process.argv[2] === "--d1-readback") {
    const path = process.argv[3];
    if (path === undefined) throw new Error("D1 readback declaration absent");
    await readD1Stores(d1ReadbackSchema.parse(JSON.parse(await readFile(path, "utf8"))));
    return true;
  }
  return false;
}
async function main(): Promise<void> {
  if (process.argv.length === 4 && process.argv[2] === "--staging-message") {
    const declaration = process.argv[3];
    if (declaration === undefined) throw new Error("staging message declaration absent");
    await runStagingMessage(declaration);
    return;
  }
  if (await runD1Action()) return;
  if (printPreparation()) return;
  process.stderr.write(`${crossMachineUnavailable}\n`);
  process.exitCode = 2;
}
try {
  await main();
} catch {
  process.stderr.write(
    "Verification stopped with unconfirmed inputs or evidence; no automatic replay.\n",
  );
  process.exitCode = 2;
}
