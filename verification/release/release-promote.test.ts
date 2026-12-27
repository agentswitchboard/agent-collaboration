import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { type CheckRow, type FeatureReport } from "../observations/features/report.ts";
import { localInspector, type RunCommand } from "./candidate-binaries.ts";
import { evaluatePromotion, type HostEvidence, type PromotionInput } from "./promotion-gate.ts";
import { runFeatures } from "./release-run-features.ts";
import {
  readJson,
  reportProvenanceSchema,
  sha512,
  switchboardPersonReportSchema,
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
function runnerFiles(t: TestContext) {
  const dir = scratch(t),
    sw = join(dir, "website"),
    evidence = join(dir, "proof"),
    bin = join(dir, "target/debug");
  const host = join(bin, "codex-router"),
    cli = join(bin, "agent-collaboration"),
    live = join(dir, "live");
  const target = join(dir, "target.json"),
    results = join(dir, "results.json");
  mkdirSync(bin, { recursive: true });
  mkdirSync(sw);
  writeFileSync(join(dir, "Cargo.toml"), '[workspace.package]\nversion="' + version + '"');
  writeFileSync(
    target,
    JSON.stringify({
      name: "staging",
      cli,
      serviceDirectory: dir,
      workspaceId: "w",
      areaId: "a",
      folder: dir,
      programs: [{ name: "Claude", endpoint: "claude-local", auto: {} }],
    }),
  );
  writeFileSync(
    join(dir, "service.json"),
    JSON.stringify({ mcp: { session: { url: "http://127.0.0.1:32123/mcp/session" } } }),
  );
  writeFileSync(results, JSON.stringify({ rows: [person("approvals")] }));
  writeFileSync(live, "signed");
  return { dir, sw, evidence, bin, host, cli, live, target, results };
}
function runnerFixture(t: TestContext) {
  const { dir, sw, evidence, bin, host, cli, live, target, results } = runnerFiles(t);
  const events: string[] = [];
  const state = { dirty: false, oldInode: false, exit: 0 };
  const run: RunCommand = (cwd, command, args) => {
    const ok = (stdout = "") => ({ status: 0, stdout, stderr: "" });
    if (command === "git")
      return ok(
        args[0] === "status" ? (state.dirty ? " M file" : "") : cwd === dir ? router : website,
      );
    if (command === "cargo") {
      assert.match(args.join(" "), /build -p codex-router-cli -p agent-collaboration/u);
      events.push("build");
      writeFileSync(host, "unsigned");
      writeFileSync(cli, "CLI");
      return ok(
        ["codex-router", "agent-collaboration"]
          .map((name) =>
            JSON.stringify({
              reason: "compiler-artifact",
              target: { name, kind: ["bin"] },
              executable: join(bin, name),
            }),
          )
          .join("\n"),
      );
    }
    if (command === "scripts/cargo_debug_signing_runner.sh") {
      assert.deepEqual(args, ["--sign-only", host, cli]);
      events.push("sign");
      writeFileSync(host, "signed");
      return ok();
    }
    if (command === "lsof") {
      if (args.includes("-iTCP:32123")) return ok("p42\n");
      assert.equal(args[1], "42");
      return ok(
        "p42\nftxt\ni" +
          (state.oldInode ? "0" : statSync(live, { bigint: true }).ino) +
          "\nn" +
          live +
          "\n",
      );
    }
    if (command === "/bin/sh") {
      assert.equal(cwd, sw);
      return { ...ok("website"), status: state.exit };
    }
    assert.equal(command, process.execPath);
    assert.deepEqual(args, [
      "verification/observations/features/run.ts",
      "tools",
      "--target",
      target,
      "--evidence",
      evidence,
    ]);
    events.push("features");
    writeFileSync(join(evidence, "report.json"), JSON.stringify(report([row("tools", "Claude")])));
    return ok();
  };
  const inspector = {
    ...localInspector,
    hash: (file: string): string => {
      events.push("hash");
      return localInspector.hash(file);
    },
  };
  const args = [
    "tools",
    "--router-dir",
    dir,
    "--switchboard-dir",
    sw,
    "--target",
    target,
    "--evidence",
    evidence,
    "--target-origin",
    "https://staging.example",
    "--central-origin",
    "https://central.example",
    "--staging-host",
    "cloudflare",
  ];
  const execute = (...extra: string[]): number =>
    runFeatures([...args, ...extra], { run, inspector, now: () => Date.parse(instant) });
  const receipt = (): ReportProvenance =>
    readJson(join(evidence, "report-provenance.json"), reportProvenanceSchema);
  return { execute, events, state, live, evidence, receipt, results };
}
test("fresh build and signing precede live binding and feature checks, with per-feature evidence", (t) => {
  const f = runnerFixture(t);
  assert.equal(
    f.execute("--switchboard-feature-cmd", "sign-in=check", "--switchboard-results", f.results),
    0,
  );
  assert.deepEqual(f.events, ["build", "sign", "hash", "hash", "hash", "hash", "features"]);
  const receipt = f.receipt();
  assert.equal(receipt.expectedRouterBinarySha512, sha512("signed"));
  assert.equal(receipt.runningHostBinarySha512, sha512("signed"));
  assert.equal(receipt.cliBinarySha512, sha512("CLI"));
  assert.equal(receipt.recordedAt, instant);
  assert.equal(receipt.reportSha512, sha512(readFileSync(join(f.evidence, "report.json"))));
  const file = join(f.evidence, "switchboard-report.json");
  assert.equal(receipt.switchboardReportSha512, sha512(readFileSync(file)));
  assert.deepEqual(
    readJson(file, switchboardPersonReportSchema).rows.map((r) => r.check),
    ["approvals", "sign-in"],
  );
  for (const name of [
    "switchboard-report.json",
    "switchboard-sign-in.log",
    "report-provenance.json",
  ])
    assert.equal(statSync(join(f.evidence, name)).mode & 0o777, 0o600);
});
test("dirty checkouts stop before build and stay dirty in preview provenance", (t) => {
  const f = runnerFixture(t);
  f.state.dirty = true;
  assert.throws(() => f.execute(), /Dirty/u);
  assert.deepEqual(f.events, []);
  f.state.exit = 1;
  assert.equal(f.execute("--allow-dirty", "--switchboard-feature-cmd", "sign-in=check"), 1);
  assert.ok(f.receipt().routerDirty && f.receipt().switchboardDirty);
  assert.equal(
    readJson(join(f.evidence, "switchboard-report.json"), switchboardPersonReportSchema).rows[0]
      ?.status,
    "failed",
  );
});
test("unbuilt path, stale live image and replaced inode stop before checks", (t) => {
  const f = runnerFixture(t);
  assert.throws(() => f.execute("--router-binary", f.live), /produced/u);
  writeFileSync(f.live, "old host");
  assert.throws(() => f.execute(), /Running Host/u);
  f.state.oldInode = true;
  assert.throws(() => f.execute(), /inode/u);
  assert.ok(!f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});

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
  const bytes = Buffer.from(JSON.stringify(report(rows)));
  const sw = Buffer.from(
    JSON.stringify({ target: "staging", switchboardCommit: website, rows: people }),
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
      targetOrigin: "https://staging.example",
      centralOrigin: "https://central.example",
      routerDirty: false,
      switchboardDirty: false,
      routerVersion: version,
      expectedRouterBinarySha512: sha512("binary"),
      runningHostBinarySha512: sha512("binary"),
      cliBinarySha512: sha512("cli"),
      recordedAt: instant,
      reportSha512: sha512(bytes),
      switchboardReportSha512: sha512(sw),
      externalVerificationLimits: ["otherMac", "workerDeployReceipt"],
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
