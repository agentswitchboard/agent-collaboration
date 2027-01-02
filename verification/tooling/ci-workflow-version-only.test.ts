import assert from "node:assert/strict";
import { test } from "node:test";
import { gate, gatePlans, job, step } from "./ci-workflow-stage-b.fixtures.ts";

test("plan job enforces the release-version PR boundary only on pull_request targeting main", (): void => {
  const planJob = job("plan");
  const computePlan = step(planJob, "name: Compute Cargo graph CI plan");
  const guardStep = step(planJob, "name: Enforce release-version PR boundary");

  assert.ok(planJob.indexOf(computePlan) < planJob.indexOf(guardStep));
  assert.ok(
    guardStep.includes("if: github.event_name == 'pull_request' && github.base_ref == 'main'"),
  );
  assert.doesNotMatch(guardStep, /merge_group/u);
  assert.ok(guardStep.includes("CI_EVENT_NAME: ${{ github.event_name }}"));
  assert.ok(guardStep.includes("CI_DIFF_BASE: ${{ github.event.pull_request.base.sha }}"));
  assert.ok(guardStep.includes("CI_DIFF_HEAD: ${{ github.sha }}"));
  assert.ok(guardStep.includes("run: node verification/tooling/check-release-version-pr.ts"));
});

test("checks-version-only runs read-only cached release checks only when mode is version_only", (): void => {
  const versionJob = job("checks-version-only");
  assert.ok(versionJob.includes("    cache-mode: read\n"));
  assert.ok(versionJob.includes("    needs: plan\n"));
  assert.ok(versionJob.includes("    if: needs.plan.outputs.mode == 'version_only'\n"));
  assert.ok(versionJob.includes('      CARGO_BUILD_JOBS: "4"\n'));
  assert.doesNotMatch(versionJob, /actions\/cache\/save/u);
  assert.doesNotMatch(versionJob, /profile: minimal/u);

  const consistencyStep = step(versionJob, "name: Check release version consistency");
  assert.ok(
    consistencyStep.includes("run: node verification/tooling/set-release-version.ts --check"),
  );

  const schemaStep = step(versionJob, "name: Verify provider observation schema snapshot");
  assert.ok(
    schemaStep.includes(
      "mbx test --locked -p collaboration-mcp --lib provider_observation_schema_test",
    ),
  );
  assert.ok(schemaStep.includes("grep -Eq 'test result: ok\\. [1-9][0-9]* passed'"));

  const binsStep = step(versionJob, "name: Check release target binaries");
  assert.ok(binsStep.includes("mbx check --locked -p codex-router-cli -p agent-collaboration"));
});

test("ci-gate accepts version_only on pull_request and merge_group and enforces strict invariants", (): void => {
  const gateJob = job("ci-gate");
  assert.match(gateJob, /^    needs: \[[^\]]*\bchecks-version-only\b[^\]]*\]$/mu);
  assert.ok(gateJob.includes("VERSION_ONLY_RESULT: ${{ needs.checks-version-only.result }}"));

  const { empty, ts, versionOnly, scoped, variants, warm, full } = gatePlans;
  const validSha = "4b704182a7d0a4e60d31bebb29ebb04e97233326";

  // Passes on pull_request and on merge_group with a valid BASE_SHA.
  gate(versionOnly, 0);
  gate({ ...versionOnly, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: validSha }, 0);

  // Rejects version_only on merge_group with empty, zero, or malformed BASE_SHA.
  for (const badSha of ["", "0000000000000000000000000000000000000000", "not-a-sha"]) {
    gate({ ...versionOnly, GITHUB_EVENT_NAME: "merge_group", BASE_SHA: badSha }, 1);
  }

  // Rejects version_only when checks-version-only did not succeed.
  for (const badResult of ["skipped", "failure", "cancelled", ""]) {
    gate({ ...versionOnly, VERSION_ONLY_RESULT: badResult }, 1);
  }

  // Rejects version_only if any heavy flag is true.
  for (const flag of [
    "RUN_TS",
    "RUN_RUST",
    "RUN_VARIANTS",
    "RUN_TESTS",
    "RUN_WIRE",
    "RUN_WORKER",
    "RUN_QUOTA",
    "RUN_E2E",
  ] as const) {
    gate({ ...versionOnly, [flag]: "true" }, 1);
  }

  // Rejects non-version_only plans when VERSION_ONLY_RESULT is neither skipped nor success.
  for (const basePlan of [empty, ts, scoped, variants, warm, full]) {
    for (const badResult of ["failure", "cancelled"]) {
      gate({ ...basePlan, VERSION_ONLY_RESULT: badResult }, 1);
    }
  }
});
