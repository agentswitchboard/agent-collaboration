import assert from "node:assert/strict";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import type { FeatureReport } from "../observations/features/report.ts";
import { targetSchema } from "../observations/features/target.ts";
import { localInspector, runCommand, runningHost, type RunCommand } from "./candidate-binaries.ts";
import { runFeatures } from "./release-run-features.ts";
import {
  readJson,
  reportProvenanceSchema,
  sha512,
  switchboardPersonReportSchema,
  type ReportProvenance,
  type SwitchboardPersonReport,
} from "./release-schemas.ts";

const router = "a".repeat(40);
const website = "b".repeat(40);
const version = "0.1.259";
const instant = "2026-12-27T00:00:00.000Z";
const routerReport = {
  target: "staging",
  routerVersion: version,
  startedAt: instant,
  endedAt: instant,
  rows: [
    { feature: "tools", subject: "Claude", check: "check", status: "passed", observed: "evidence" },
  ],
} satisfies FeatureReport;
const recordedRows = [
  {
    feature: "person",
    subject: "switchboard",
    check: "approvals",
    status: "passed",
    observed: "browser.png",
  },
] satisfies SwitchboardPersonReport["rows"];

function serviceManifest(dir: string, port: number): void {
  const url = "http://127.0.0.1:" + port + "/mcp/session";
  writeFileSync(join(dir, "service.json"), JSON.stringify({ mcp: { session: { url } } }));
}

function runnerFiles(t: TestContext) {
  const dir = mkdtempSync(join(tmpdir(), "release-run-")),
    sw = join(dir, "website"),
    evidence = join(dir, "proof"),
    bin = join(dir, "target/debug");
  const host = join(bin, "codex-router"),
    cli = join(bin, "agent-collaboration"),
    live = join(dir, "live");
  const target = join(dir, "target.json"),
    results = join(dir, "results.json");
  t.after(() => rmSync(dir, { recursive: true }));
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
  serviceManifest(dir, 32123);
  writeFileSync(results, JSON.stringify({ rows: recordedRows }));
  writeFileSync(live, "signed");
  return { dir, sw, evidence, bin, host, cli, live, target, results };
}
function featureArguments({ dir, sw, target, evidence }: ReturnType<typeof runnerFiles>): string[] {
  return [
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
}

function runnerFixture(
  t: TestContext,
  duringChecks?: (state: { dirty: boolean; routerHead: string }) => void,
) {
  const files = runnerFiles(t);
  const { dir, sw, evidence, bin, host, cli, live, target, results } = files;
  const events: string[] = [];
  const state = {
    dirty: false,
    oldInode: false,
    exit: 0,
    routerHead: router,
    listeners: "p42\nf13\n",
  };
  const run: RunCommand = (cwd, command, args) => {
    const ok = (stdout = "") => ({ status: 0, stdout, stderr: "" });
    if (command === "git") {
      if (args[0] === "status") return ok(state.dirty ? " M file" : "");
      return ok(cwd === dir ? state.routerHead : website);
    }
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
      if (args.includes("-iTCP:32123")) {
        if (state.listeners === "") return { status: 1, stdout: "", stderr: "" };
        return ok(state.listeners);
      }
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
    duringChecks?.(state);
    writeFileSync(join(evidence, "report.json"), JSON.stringify(routerReport));
    return ok();
  };
  const inspector = {
    ...localInspector,
    hash: (file: string): string => {
      events.push("hash");
      return localInspector.hash(file);
    },
  };
  const args = featureArguments(files);
  const execute = (...extra: string[]): number =>
    runFeatures([...args, ...extra], { run, inspector, now: () => Date.parse(instant) });
  const receipt = (): ReportProvenance =>
    readJson(join(evidence, "report-provenance.json"), reportProvenanceSchema);
  return { execute, events, state, live, evidence, receipt, results, target };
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

test("runningHost resolves the executable serving a real loopback socket via lsof", async (t) => {
  const { dir, target } = runnerFiles(t);
  const listener = createServer();
  listener.listen(0, "127.0.0.1");
  await once(listener, "listening");
  try {
    const address = listener.address();
    assert.ok(address && typeof address === "object");
    serviceManifest(dir, address.port);
    const path = runningHost(readJson(target, targetSchema), runCommand);
    assert.equal(realpathSync(path), realpathSync(process.execPath));
    assert.equal(
      statSync(path, { bigint: true }).ino,
      statSync(process.execPath, { bigint: true }).ino,
    );
  } finally {
    const closed = once(listener, "close");
    listener.close();
    await closed;
  }
  assert.equal(listener.listening, false);
});

test("Host lookup refuses no PID and multiple distinct PIDs before feature checks", (t) => {
  const f = runnerFixture(t);
  for (const lines of ["", "f13\n", "p42\nf13\np43\nf14\n"]) {
    f.state.listeners = lines;
    assert.throws(() => f.execute(), /Cannot identify one listening Host/u);
  }
  assert.ok(!f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("multiple descriptors and repeated PID records still identify one Host", (t) => {
  const f = runnerFixture(t);
  f.state.listeners = "p42\nf13\nf14\np42\nf15\n";
  assert.equal(f.execute(), 0);
  assert.equal(f.receipt().runningHostBinarySha512, sha512("signed"));
});

test("target CLI with different bytes refuses before running features", (t) => {
  const f = runnerFixture(t);
  const target = readJson(f.target, targetSchema);
  const staleCli = join(target.folder, "old-cli");
  writeFileSync(staleCli, "old CLI");
  writeFileSync(f.target, JSON.stringify({ ...target, cli: staleCli }));
  assert.throws(() => f.execute(), /target\.cli differs from candidate/u);
  assert.ok(!f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("moving HEAD during a run invalidates the report even with --allow-dirty", (t) => {
  const f = runnerFixture(t, (state) => {
    state.routerHead = "e".repeat(40);
  });
  assert.throws(() => f.execute("--allow-dirty"), /Candidate changed during checks/u);
  assert.ok(f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("checkout dirtied by the checks cannot receive clean provenance", (t) => {
  const f = runnerFixture(t, (state) => {
    state.dirty = true;
  });
  assert.throws(() => f.execute(), /Dirty checkout after checks/u);
  assert.ok(f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("existing evidence stops the run before build and stays intact", (t) => {
  const f = runnerFixture(t);
  mkdirSync(f.evidence);
  const path = join(f.evidence, "report.json");
  writeFileSync(path, "previous report");
  assert.throws(() => f.execute(), /fresh evidence folder/u);
  assert.deepEqual(f.events, []);
  assert.equal(readFileSync(path, "utf8"), "previous report");
});
test("recorded website evidence must match both the target and candidate", (t) => {
  for (const mismatch of [{ target: "preview" }, { switchboardCommit: router }]) {
    const f = runnerFixture(t);
    const recorded = {
      target: "staging",
      switchboardCommit: website,
      rows: recordedRows,
      ...mismatch,
    };
    writeFileSync(f.results, JSON.stringify(recorded));
    assert.throws(
      () => f.execute("--switchboard-results", f.results),
      /Recorded Switchboard target or commit differs/u,
    );
    assert.ok(!existsSync(join(f.evidence, "switchboard-report.json")));
    assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
  }
});
