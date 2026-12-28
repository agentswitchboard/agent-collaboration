import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { type CheckRow, type FeatureReport } from "../observations/features/report.ts";
import { evaluatePromotion, type HostEvidence, type PromotionInput } from "./promotion-gate.ts";
import { classifyChanges } from "./release-changes.ts";
import {
  sha512,
  type ReportProvenance,
  type ReleaseChangesReport,
  type SwitchboardPersonReport,
  promotionDecisionSchema,
  type PromotionExceptionsFile,
} from "./release-schemas.ts";

const router = "a".repeat(40),
  website = "b".repeat(40),
  prod = "c".repeat(40),
  prodWeb = "d".repeat(40);
const version = "0.1.259",
  instant = "2026-12-27T00:00:00.000Z";
function scratch(t: TestContext): string {
  const dir = mkdtempSync(join(tmpdir(), "release-proof-"));
  t.after(() => rmSync(dir, { recursive: true }));
  return dir;
}
function row(feature: CheckRow["feature"], subject: string): CheckRow {
  return { feature, subject, check: "check", status: "passed", observed: "evidence" };
}
function report(rows: CheckRow[]): FeatureReport {
  return { target: "staging", routerVersion: version, startedAt: instant, endedAt: instant, rows };
}
function person(
  check: SwitchboardPersonReport["rows"][number]["check"],
): SwitchboardPersonReport["rows"][number] {
  return {
    feature: "person",
    subject: "switchboard",
    check,
    status: "passed",
    observed: "browser.png",
  };
}
const complete = [
  ...["Claude", "Codex", "Cursor", "Antigravity"].flatMap((name) => [
    row("tools", name),
    row("sessions", name + ", this Mac"),
    row("sessions", name + ", remote"),
  ]),
  row("approvals", "Claude"),
  row("upgrade", "this Mac"),
  row("time", "Claude"),
  row("board", "workspace"),
];
const allPeople = [
  person("sign-in"),
  person("approvals"),
  person("people"),
  person("machines"),
  person("boards"),
  person("assistant"),
];
function proof(
  rows = complete,
  people = allPeople,
  host: ReportProvenance["stagingHost"] = "cloudflare",
): HostEvidence {
  const selfHosted = host === "self-hosted-tokio-node";
  const observations = selfHosted
    ? rows.map((row) => ({ ...row, observed: "self-hosted " + row.observed }))
    : rows;
  const websiteRows = selfHosted
    ? people.map((row) => ({ ...row, observed: "self-hosted/" + row.observed }))
    : people;
  const bytes = Buffer.from(JSON.stringify(report(observations)));
  const sw = Buffer.from(
    JSON.stringify({ target: "staging", switchboardCommit: website, rows: websiteRows }),
  );
  return {
    report: bytes,
    switchboardReport: sw,
    provenance: {
      schemaVersion: 1,
      target: "staging",
      stagingHost: host,
      routerCommit: router,
      switchboardCommit: website,
      targetOrigin: selfHosted ? "https://self-hosted.example" : "https://staging.example",
      centralOrigin: selfHosted ? "https://self-hosted-central.example" : "https://central.example",
      routerDirty: false,
      switchboardDirty: false,
      routerVersion: version,
      expectedRouterBinarySha512: sha512("binary"),
      runningHostBinarySha512: sha512("binary"),
      cliBinarySha512: sha512("cli"),
      recordedAt: instant,
      reportSha512: sha512(bytes),
      switchboardReportSha512: sha512(sw),
      externalVerificationLimits: ["otherMac", "workerDeployReceipt", "operator-supplied origins"],
    },
  };
}
function candidate(cloudflare = proof()): PromotionInput {
  const changes: ReleaseChangesReport = {
    schemaVersion: 1,
    router: {
      sinceSha: prod,
      untilSha: router,
      changedPaths: [],
      commits: [],
      hasProductChanges: true,
    },
    switchboard: {
      sinceSha: prodWeb,
      untilSha: website,
      changedPaths: [],
      commits: [],
      hasProductChanges: true,
    },
    requiredRouterJourneys: ["board", "time"],
    requiredSwitchboardFeatures: ["people", "machines", "boards", "assistant"],
    switchboardTouchesRouterCoupledPaths: false,
    requiresDualHostStagingParity: false,
    warnings: ["Missing Ticket / Deliverable: #1"],
  };
  return {
    changes,
    cloudflare,
    selfHosted: {},
    prodRouterSha: prod,
    candidateRouterSha: router,
    candidateRouterVersion: version,
    prodSwitchboardSha: prodWeb,
    candidateSwitchboardSha: website,
    exceptions: [],
  };
}
function cli(t: TestContext, input: PromotionInput) {
  const dir = scratch(t);
  const args = [
    join(import.meta.dirname, "release-promote.ts"),
    "--check-only",
    "--json",
    "--prod-router-sha",
    prod,
    "--candidate-router-sha",
    router,
    "--prod-switchboard-sha",
    prodWeb,
    "--candidate-switchboard-sha",
    website,
    "--candidate-router-version",
    version,
  ];
  function add(name: string, value: unknown): void {
    if (value === undefined) return;
    const path = join(dir, name);
    writeFileSync(path, Buffer.isBuffer(value) ? value : JSON.stringify(value));
    args.push("--" + name, path);
  }
  add("changes", input.changes);
  add("exceptions", { exceptions: input.exceptions });
  for (const [prefix, host] of [
    ["", input.cloudflare],
    ["self-hosted-", input.selfHosted],
  ] as const) {
    add(prefix + "report", host.report);
    add(prefix + "provenance", host.provenance);
    add(prefix + "switchboard-report", host.switchboardReport);
  }
  return spawnSync(process.execPath, args, { encoding: "utf8" });
}
function verify(t: TestContext, input: PromotionInput, ...refusals: string[]): void {
  const decision = evaluatePromotion(input);
  const result = cli(t, input);
  assert.equal(result.status, refusals.length ? 1 : 0, result.stderr + result.stdout);
  assert.deepEqual(promotionDecisionSchema.parse(JSON.parse(result.stdout)), decision);
  for (const expected of refusals)
    assert.ok(
      decision.reasons.some((reason) => reason.includes(expected)),
      expected + " missing from " + decision.reasons.join(),
    );
  assert.equal(decision.uncoveredStagingTableSteps.length, 4);
  assert.ok(decision.warnings.some((message) => message.includes("Missing Ticket")));
  assert.ok(!decision.reasons.some((message) => message.includes("Missing Ticket")));
}
test("complete staging proof allows missing ticket and receipt warnings", (t) => {
  const input = candidate();
  verify(t, input);
  const warnings = evaluatePromotion(input).warnings.join();
  assert.match(warnings, /otherMacReceipt/u);
  assert.match(warnings, /workerDeployReceipt/u);
});
test("all range, target, dirty, version, binary and digest mismatches surface together", (t) => {
  const site = proof();
  Object.assign(site.provenance, {
    target: "preview",
    routerDirty: true,
    switchboardDirty: true,
    routerCommit: prod,
    routerVersion: "0.1.258",
    switchboardCommit: prodWeb,
    runningHostBinarySha512: sha512("old"),
  });
  const input = candidate({
    ...site,
    report: Buffer.from(JSON.stringify({ ...report([]), target: "preview", routerVersion: "old" })),
    switchboardReport: Buffer.from(
      JSON.stringify({ target: "preview", switchboardCommit: prodWeb, rows: allPeople }),
    ),
  });
  for (const range of [input.changes.router, input.changes.switchboard])
    Object.assign(range, { sinceSha: website, untilSha: prod });
  verify(
    t,
    input,
    "router.sinceSha",
    "router.untilSha",
    "switchboard.sinceSha",
    "switchboard.untilSha",
    "provenance: target",
    "Router report target",
    "routerDirty",
    "switchboardDirty",
    "runningHostBinarySha512",
    "routerCommit",
    "provenance: routerVersion",
    "report routerVersion",
    "provenance: switchboardCommit",
    "reportSha512",
    "switchboardReportSha512",
    "Switchboard target",
    "Switchboard switchboardCommit",
    "emptyRouterReport",
  );
});
const waiver = {
  commitSha: router,
  ownerQuote: "I waive this specific check",
  decidedAt: instant,
  sessionId: "session",
};
test("dual-host parity requires primary Cloudflare and separate passing Tokio/Node approvals", (t) => {
  const input = candidate();
  input.changes.requiresDualHostStagingParity = true;
  verify(t, input, "missingSelfHostedStagingParity");
  const secondary = proof([row("approvals", "Claude")], allPeople, "self-hosted-tokio-node");
  verify(t, { ...input, cloudflare: secondary }, "missingCloudflareStagingProof");
  verify(t, { ...input, selfHosted: secondary });
  verify(
    t,
    { ...input, selfHosted: proof([row("tools", "Claude")], allPeople, "self-hosted-tokio-node") },
    "missingSelfHostedApprovalsProof",
  );
  verify(
    t,
    { ...input, selfHosted: { ...secondary, switchboardReport: undefined } },
    "missingSwitchboardReport",
  );
  verify(t, { ...input, selfHosted: proof() }, "missingSelfHostedStagingParity");
  const parity = {
    ...waiver,
    kind: "ownerWaiverDualHostParity",
    switchboardCommitSha: website,
  } as const;
  verify(t, { ...input, exceptions: [parity] });
  verify(
    t,
    { ...input, exceptions: [{ ...parity, switchboardCommitSha: prodWeb }] },
    "missingSelfHostedStagingParity",
  );
  secondary.provenance.routerDirty = true;
  verify(t, { ...input, selfHosted: secondary, exceptions: [parity] }, "routerDirty");
});
test("relabelling Cloudflare as self-hosted reports every duplicate", (t) => {
  const input = candidate();
  input.changes.requiresDualHostStagingParity = true;
  const selfHosted = {
    ...input.cloudflare,
    provenance: { ...input.cloudflare.provenance, stagingHost: "self-hosted-tokio-node" as const },
  };
  verify(
    t,
    { ...input, selfHosted },
    "duplicateDualHostTargetOrigin",
    "duplicateDualHostCentralOrigin",
    "duplicateDualHostReportSha512",
    "duplicateDualHostSwitchboardReportSha512",
  );
});
test("each reused origin or report independently refuses even optional parity evidence", (t) => {
  const input = candidate();
  const primary = input.cloudflare;
  const secondary = proof(complete, allPeople, "self-hosted-tokio-node");
  const run = (
    patch: Partial<ReportProvenance>,
    files: Partial<HostEvidence>,
    reason: string,
  ): void => {
    const selfHosted = {
      ...secondary,
      ...files,
      provenance: { ...secondary.provenance, ...patch },
    };
    const attempt = { ...input, selfHosted };
    verify(t, attempt, reason);
    assert.deepEqual(evaluatePromotion(attempt).reasons, [reason]);
  };
  run({ targetOrigin: primary.provenance.targetOrigin }, {}, "duplicateDualHostTargetOrigin");
  run({ centralOrigin: primary.provenance.centralOrigin }, {}, "duplicateDualHostCentralOrigin");
  run(
    { reportSha512: primary.provenance.reportSha512 },
    { report: primary.report },
    "duplicateDualHostReportSha512",
  );
  run(
    { switchboardReportSha512: primary.provenance.switchboardReportSha512 },
    { switchboardReport: primary.switchboardReport },
    "duplicateDualHostSwitchboardReportSha512",
  );
});
test("equivalent dual-host origins refuse despite trailing slashes or hostname case", (t) => {
  const input = candidate();
  input.changes.requiresDualHostStagingParity = true;
  const selfHosted = proof(complete, allPeople, "self-hosted-tokio-node");
  for (const [targetOrigin, centralOrigin] of [
    ["https://staging.example/", "https://central.example/"],
    ["https://STAGING.example", "https://CENTRAL.example"],
  ] as const) {
    selfHosted.provenance.targetOrigin = targetOrigin;
    selfHosted.provenance.centralOrigin = centralOrigin;
    verify(
      t,
      { ...input, selfHosted },
      "duplicateDualHostTargetOrigin",
      "duplicateDualHostCentralOrigin",
    );
  }
});

test("a release workflow commit alone requires all four Router baseline journeys", (t) => {
  const input = candidate(proof([row("time", "Claude")]));
  const changedPaths = [".github/workflows/release.yml"];
  const changes = classifyChanges(
    {
      sinceSha: prod,
      untilSha: router,
      commits: [
        {
          commitSha: router,
          subject: "Update the release workflow",
          number: null,
          metadata: null,
          ticket: null,
          journeysTouched: null,
          changedPaths,
          versionBumpOnly: [],
        },
      ],
      changedPaths,
      warnings: input.changes.warnings,
    },
    { sinceSha: prodWeb, untilSha: website, commits: [], changedPaths: [], warnings: [] },
  );
  assert.equal(changes.router.hasProductChanges, false);
  assert.equal(changes.router.commits.length, 1);
  assert.deepEqual(changes.requiredRouterJourneys, []);
  verify(
    t,
    { ...input, changes },
    "missingRouterJourney: tools",
    "missingRouterJourney: sessions",
    "missingRouterJourney: approvals",
    "missingRouterJourney: upgrade",
  );
});

test("website-only coupling still requires all baseline Router journeys", (t) => {
  for (const link of ["approvals", "person-link", "machine-login", "central-link"]) {
    const input = candidate(proof([row("time", "Claude")]));
    input.changes.router.hasProductChanges = false;
    input.changes.requiredRouterJourneys = [];
    input.changes.requiredSwitchboardFeatures = link === "approvals" ? ["approvals"] : ["machines"];
    input.changes.switchboard.changedPaths = ["packages/sign-in-core/src/" + link + "/index.ts"];
    verify(
      t,
      input,
      ...["tools", "sessions", "approvals", "upgrade"].map(
        (name) => "missingRouterJourney: " + name,
      ),
    );
  }
});
test("every touched feature and both Mac subjects are required", (t) => {
  const short = proof(
    complete.filter(
      (r) =>
        r.subject !== "Cursor, remote" &&
        r.subject !== "Codex, this Mac" &&
        r.subject !== "Claude" &&
        r.feature !== "upgrade" &&
        r.feature !== "board",
    ),
    [person("sign-in")],
  );
  verify(
    t,
    candidate(short),
    "missingOtherMac: sessions Cursor",
    "sessions Codex, this Mac",
    "tools Claude",
    "missingRouterJourney: upgrade",
    "missingRouterJourney: board",
    ...["approvals", "people", "machines", "boards", "assistant"].map(
      (name) => "missingSwitchboardFeature: " + name,
    ),
  );
  verify(
    t,
    candidate({ ...proof(), switchboardReport: undefined }),
    "missingSwitchboardReport",
    "missingSwitchboardFeature: sign-in",
  );
});
test("program waiver covers its exact program and feature only", (t) => {
  const input = candidate(proof(complete.filter((r) => r.subject !== "Claude, remote")));
  const entry = {
    ...waiver,
    kind: "ownerWaiverProgram",
    feature: "sessions",
    program: "Claude",
  } as const;
  verify(t, { ...input, exceptions: [entry] });
  verify(t, { ...input, exceptions: [{ ...entry, feature: "tools" }] }, "missingOtherMac");
});
const failure = {
  kind: "knownProductionFailure",
  feature: "tools",
  subject: "Claude",
  check: "check",
  ticketId: "T-0269",
  commitSha: router,
  prodCommitSha: prod,
  prodObserved: "same error",
  releaseDoesNotClaimFix: true,
} as const;
test("known failure requires the live SHA and cannot excuse notRun, while an exact waiver can", (t) => {
  for (const status of ["failed", "notRun"] as const) {
    const input = candidate(proof([...complete, { ...row("tools", "Claude"), status }]));
    verify(t, input, status);
    verify(t, { ...input, exceptions: [failure] }, ...(status === "failed" ? [] : [status]));
    verify(t, { ...input, exceptions: [{ ...failure, prodCommitSha: prodWeb }] }, status);
    const entry = {
      ...waiver,
      kind: "ownerWaiverCheck",
      feature: "tools",
      subject: "Claude",
      check: "check",
    } as const;
    verify(t, { ...input, exceptions: [entry] });
    const stale = { ...input, exceptions: [{ ...entry, commitSha: prod }] };
    verify(t, stale, status);
    assert.match(evaluatePromotion(stale).warnings.join(), /staleUnusedException/u);
  }
});
test("website failures use website pins, and secondary failures cannot hide", (t) => {
  const failed = [...allPeople, { ...person("people"), status: "failed" as const }];
  const input = candidate(proof(complete, failed));
  const exceptions: PromotionExceptionsFile["exceptions"] = [
    {
      ...failure,
      feature: "person",
      subject: "switchboard",
      check: "people",
      commitSha: website,
      prodCommitSha: prodWeb,
    },
  ];
  verify(t, input, "failed: person");
  verify(t, { ...input, exceptions });
  verify(
    t,
    {
      ...candidate(),
      selfHosted: proof(
        [...complete, { ...row("approvals", "Codex"), status: "notRun" }],
        failed,
        "self-hosted-tokio-node",
      ),
    },
    "notRun: approvals",
    "failed: person",
  );
});
test("invalid schema or arguments exit 2", (t) => {
  const input = candidate();
  input.cloudflare.provenance.reportSha512 = "bad";
  assert.equal(cli(t, input).status, 2);
  assert.equal(
    spawnSync(process.execPath, [join(import.meta.dirname, "release-promote.ts")]).status,
    2,
  );
});
