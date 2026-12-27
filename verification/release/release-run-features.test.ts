import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  copyFileSync,
  renameSync,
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
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { test, type TestContext } from "node:test";
import { stringify } from "smol-toml";
import type { FeatureReport } from "../observations/features/report.ts";
import { targetSchema } from "../observations/features/target.ts";
import type { GraphGate } from "../tooling/assert-tls-provider-graph.ts";
import { runChecked } from "../tooling/process-command.ts";
import {
  checked,
  localInspector,
  runCommand,
  runningHost,
  type RunCommand,
} from "./candidate-binaries.ts";
import { runFeatures } from "./release-run-features.ts";
import {
  buildReceiptSchema,
  readJson,
  reportProvenanceSchema,
  sha512,
  switchboardPersonReportSchema,
  type ReportProvenance,
  type SwitchboardPersonReport,
} from "./release-schemas.ts";

const expectedBuild =
  "cargo build -p codex-router-cli -p agent-collaboration --locked --message-format=json-render-diagnostics".split(
    " ",
  );
const approveFixture: GraphGate = (invocation, role) => {
  assert.equal(role, "native-tls");
  assert.deepEqual(invocation.command, expectedBuild);
  return { invocation, role, checked: [] };
};
const router = "a".repeat(40);
const website = "b".repeat(40);
const version = "0.1.259";
const instant = "2026-12-27T00:00:00.000Z";
const now = (): number => Date.parse(instant);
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
  writeFileSync(
    results,
    JSON.stringify({ target: "staging", switchboardCommit: website, rows: recordedRows }),
  );
  writeFileSync(live, "signed");
  return { dir, sw, evidence, bin, host, cli, live, target, results };
}
function featureArguments({ dir, sw, target, evidence }: ReturnType<typeof runnerFiles>): string[] {
  return [
    "tools",
    `--router-dir=${dir}`,
    `--switchboard-dir=${sw}`,
    `--target=${target}`,
    `--evidence=${evidence}`,
    "--target-origin=https://staging.example",
    "--central-origin=https://central.example",
    "--staging-host=cloudflare",
  ];
}

function buildArtifacts(bin: string): string {
  return ["codex-router", "agent-collaboration"]
    .map((name) =>
      JSON.stringify({
        reason: "compiler-artifact",
        target: { name, kind: ["bin"] },
        executable: join(bin, name),
      }),
    )
    .join("\n");
}

function runnerFixture(
  t: TestContext,
  duringChecks?: (state: { dirty: boolean; routerHead: string }) => void,
  gate: GraphGate = approveFixture,
) {
  const files = runnerFiles(t);
  const { dir, sw, evidence, bin, host, cli, target } = files;
  const events: string[] = [];
  const state = {
    dirty: false,
    oldInode: false,
    changeLiveBytes: false,
    livePath: host,
    exit: 0,
    crash: false,
    routerHead: router,
    listeners: "p42\nf13\n",
  };
  const run: RunCommand = (cwd, command, args) => {
    const ok = (stdout = "") => ({ status: 0, stdout, stderr: "" });
    if (command === "git") {
      if (args[0] === "status") return ok(state.dirty ? " M file" : "");
      return ok(cwd === dir ? state.routerHead : website);
    }
    if (args[0] === "build") {
      events.push("build");
      assert.equal(cwd, dir);
      assert.deepEqual([command, ...args], expectedBuild);
      writeFileSync(host, "unsigned");
      writeFileSync(cli, "CLI");
      return ok(buildArtifacts(bin));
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
      if (state.changeLiveBytes) writeFileSync(host, "changed after disk check");
      const inode = state.oldInode ? "0" : statSync(state.livePath, { bigint: true }).ino;
      return ok(`p42\nftxt\ni${inode}\nn${state.livePath}\n`);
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
    if (state.crash)
      return { status: 1, stderr: "  Host did not answer\n", stdout: "  checking tools\n" };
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
  const build = join(dir, "prepared.json");
  const deps = { run, inspector, now, gate };
  const prepare = (...extra: string[]): number =>
    runFeatures(["--router-dir", dir, "--prepare-build", build, ...extra], deps);
  const execute = (...extra: string[]): number =>
    runFeatures([...featureArguments(files), "--build-receipt", build, ...extra], deps);
  const receipt = (): ReportProvenance =>
    readJson(join(evidence, "report-provenance.json"), reportProvenanceSchema);
  return { ...files, build, prepare, execute, events, state, receipt };
}
test("TLS rejection stops before compilation and approval permits build, signing and live checks", (t) => {
  const rejected = runnerFixture(t, undefined, () => {
    throw new Error("TLS fixture rejected");
  });
  assert.throws(rejected.prepare, /TLS fixture rejected/u);
  assert.deepEqual(rejected.events, []);
  assert.ok(!existsSync(rejected.build));
  const f = runnerFixture(t);
  assert.equal(f.prepare(), 0);
  assert.deepEqual(f.events, ["build", "sign", "hash", "hash"]);
  assert.equal(
    f.execute("--switchboard-feature-cmd", "sign-in=check", "--switchboard-results", f.results),
    0,
  );
  assert.deepEqual(f.events, ["build", "sign", "hash", "hash", "hash", "hash", "hash", "features"]);
  const receipt = f.receipt();
  assert.equal(receipt.expectedRouterBinarySha512, sha512("signed"));
  assert.equal(receipt.runningHostBinarySha512, sha512("signed"));
  assert.equal(receipt.cliBinarySha512, sha512("CLI"));
  assert.equal(receipt.recordedAt, instant);
  assert.equal(receipt.externalVerificationLimits.length, 3);
  assert.match(receipt.externalVerificationLimits.join(), /operator-supplied/u);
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
  assert.throws(() => f.prepare(), /Dirty/u);
  assert.deepEqual(f.events, []);
  f.prepare("--allow-dirty");
  assert.throws(() => f.execute(), /Dirty Router or Switchboard/u);
  f.state.dirty = false;
  assert.throws(() => f.execute(), /Dirty Router build receipt/u);
  f.state.exit = 1;
  assert.equal(f.execute("--allow-dirty", "--switchboard-feature-cmd", "sign-in=check"), 1);
  assert.ok(f.receipt().routerDirty && !f.receipt().switchboardDirty);
  assert.equal(
    readJson(join(f.evidence, "switchboard-report.json"), switchboardPersonReportSchema).rows[0]
      ?.status,
    "failed",
  );
});
test("unbuilt path and mismatched live inodes stop before checks", (t) => {
  const f = runnerFixture(t);
  assert.throws(() => f.prepare("--router-binary", f.live), /produced/u);
  f.prepare();
  f.state.livePath = f.live;
  assert.throws(() => f.execute(), /Running Host inode differs/u);
  f.state.oldInode = true;
  assert.throws(() => f.execute(), /inode/u);
  assert.ok(!f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});

test("the live executable must still hash to the receipt even on the same inode", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  f.state.changeLiveBytes = true;
  assert.throws(() => f.execute(), /Running Host differs from candidate/u);
  assert.ok(!f.events.includes("features"));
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
    const { path, inode } = runningHost(readJson(target, targetSchema), runCommand);
    assert.equal(realpathSync(path), realpathSync(process.execPath));
    assert.equal(inode, String(statSync(process.execPath, { bigint: true }).ino));
  } finally {
    const closed = once(listener, "close");
    listener.close();
    await closed;
  }
  assert.equal(listener.listening, false);
});

test("Host lookup refuses no PID and multiple distinct PIDs before feature checks", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  for (const lines of ["", "f13\n", "p42\nf13\np43\nf14\n"]) {
    f.state.listeners = lines;
    assert.throws(() => f.execute(), /Cannot identify one listening Host/u);
  }
  assert.ok(!f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("multiple descriptors and repeated PID records still identify one Host", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  f.state.listeners = "p42\nf13\nf14\np42\nf15\n";
  assert.equal(f.execute(), 0);
  assert.equal(f.receipt().runningHostBinarySha512, sha512("signed"));
});

test("target CLI with different bytes refuses before running features", (t) => {
  const f = runnerFixture(t);
  f.prepare();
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
  f.prepare();
  assert.throws(() => f.execute("--allow-dirty"), /Candidate changed during checks/u);
  assert.ok(f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("checkout dirtied by the checks cannot receive clean provenance", (t) => {
  const f = runnerFixture(t, (state) => {
    state.dirty = true;
  });
  f.prepare();
  assert.throws(() => f.execute(), /Dirty checkout after checks/u);
  assert.ok(f.events.includes("features"));
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("existing evidence stops the run before live checks and stays intact", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  mkdirSync(f.evidence);
  const path = join(f.evidence, "report.json");
  writeFileSync(path, "previous report");
  assert.throws(() => f.execute(), /fresh evidence folder/u);
  assert.deepEqual(f.events, ["build", "sign", "hash", "hash"]);
  assert.equal(readFileSync(path, "utf8"), "previous report");
});
test("recorded website evidence must match both the target and candidate", (t) => {
  for (const mismatch of [{ target: "preview" }, { switchboardCommit: router }]) {
    const f = runnerFixture(t);
    f.prepare();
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

test("runner surfaces the feature child exit and both streams when no report exists", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  f.state.crash = true;
  assert.throws(() => f.execute(), /exited 1[\s\S]*Host did not answer[\s\S]*checking tools/u);
  assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
});
test("recorded website evidence refuses unbound rows and empty reports", (t) => {
  for (const invalid of [
    recordedRows,
    { rows: recordedRows },
    { target: "staging", switchboardCommit: website, rows: [] },
  ]) {
    const f = runnerFixture(t);
    f.prepare();
    writeFileSync(f.results, JSON.stringify(invalid));
    assert.throws(() => f.execute("--switchboard-results", f.results), { name: "ZodError" });
    assert.ok(!existsSync(join(f.evidence, "report-provenance.json")));
  }
});

test("receipt cannot be overwritten or used for another commit, version or binary", (t) => {
  const f = runnerFixture(t);
  f.prepare();
  const receipt = readJson(f.build, buildReceiptSchema);
  assert.throws(() => f.prepare(), /already exists/u);
  assert.deepEqual(f.events, ["build", "sign", "hash", "hash"]);
  f.state.routerHead = "e".repeat(40);
  assert.throws(() => f.execute(), /commit differs/u);
  f.state.routerHead = router;
  writeFileSync(f.build, JSON.stringify({ ...receipt, routerVersion: "0.1.258" }));
  assert.throws(() => f.execute(), /version differs/u);
  writeFileSync(f.build, JSON.stringify(receipt));
  writeFileSync(f.host, "altered in place");
  assert.throws(() => f.execute(), /digest changed/u);
  assert.ok(!f.events.includes("features"));
});
test("run requires a receipt and a dirty preview stays marked on both checkouts", (t) => {
  const f = runnerFixture(t);
  assert.throws(() => runFeatures(["tools", "--router-dir", "."]), /Missing --build-receipt/u);
  f.prepare();
  f.state.dirty = true;
  assert.equal(f.execute("--allow-dirty"), 0);
  assert.ok(f.receipt().routerDirty && f.receipt().switchboardDirty);
});

const listenerSource = `use std::io::{self, Write};
use std::net::TcpListener;

fn main() -> io::Result<()> {
    let socket = TcpListener::bind("127.0.0.1:0")?;
    println!("{}", socket.local_addr()?.port());
    io::stdout().flush()?;
    io::stdin().read_line(&mut String::new())?;
    Ok(())
}
`;

const repoRoot = resolve(import.meta.dirname, "../..");
const signingRunner = join(repoRoot, "scripts/cargo_debug_signing_runner.sh");
const delegateSigning = `#!/usr/bin/env bash
set -euo pipefail
exec '${signingRunner.replaceAll("'", "'\\''")}' "$@"
`;

function fixtureCommit(cwd: string): string {
  const git = (...args: string[]): string => checked("git", runCommand(cwd, "git", args)).trim();
  git("init", "-q");
  git("add", ".");
  git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.invalid",
    "-c",
    "commit.gpgsign=false",
    "commit",
    "-qm",
    "fixture",
  );
  return git("rev-parse", "HEAD");
}

function cargoWorkspace(t: TestContext) {
  const files = runnerFiles(t);
  const { dir, sw } = files;
  const names = ["codex-router-cli", "agent-collaboration"];
  writeFileSync(
    join(dir, "Cargo.toml"),
    stringify({ workspace: { resolver: "2", members: names, package: { version } } }),
  );
  for (const name of names) {
    mkdirSync(join(dir, name, "src"), { recursive: true });
    const binary = name === "codex-router-cli" ? "codex-router" : name;
    writeFileSync(
      join(dir, name, "Cargo.toml"),
      stringify({
        package: { name, version: { workspace: true }, edition: "2021" },
        bin: [{ name: binary, path: "src/main.rs" }],
      }),
    );
    writeFileSync(
      join(dir, name, "src/main.rs"),
      name === "codex-router-cli" ? listenerSource : "fn main() {}\n",
    );
  }
  mkdirSync(join(dir, "scripts"));
  writeFileSync(join(dir, "scripts/cargo_debug_signing_runner.sh"), delegateSigning, {
    mode: 0o700,
  });
  writeFileSync(join(dir, ".gitignore"), "/website/\n/target/\n/proof*/\n/*.json\n/live\n");
  // Resolve the fixture lockfile before the locked build, without compiling.
  runChecked("cargo metadata --format-version 1 --offline".split(" "), { cwd: dir });
  writeFileSync(join(sw, "README.md"), "fixture");
  const switchboardCommit = fixtureCommit(sw);
  const routerCommit = fixtureCommit(dir);
  writeFileSync(
    files.results,
    JSON.stringify({ target: "staging", switchboardCommit, rows: recordedRows }),
  );
  return { ...files, routerCommit, switchboardCommit };
}

test("prepared Cargo Host remains live through proof and a replaced binary refuses", async (t) => {
  const files = cargoWorkspace(t);
  const { dir, host, cli, evidence, results } = files;
  const buildReceipt = join(dir, "build-receipt.json");
  const args = ["--prepare-build", buildReceipt, "--router-dir", dir];
  const env = { ...process.env, CARGO_NET_OFFLINE: "true", CARGO_TARGET_DIR: join(dir, "target") };
  // The production CLI must reject this workspace: the listener has no TLS dependencies.
  const rejected = spawnSync(
    process.execPath,
    [join(import.meta.dirname, "release-run-features.ts"), ...args],
    { encoding: "utf8", env },
  );
  assert.equal(rejected.status, 2, rejected.stderr);
  assert.match(rejected.stderr, /expected exactly one rustls, found 0/u);
  assert.ok(!existsSync(host) && !existsSync(buildReceipt));
  const prepare: RunCommand = (cwd, command, argv) => {
    const result = spawnSync(command, argv, { cwd, env, encoding: "utf8" });
    if (result.error) throw result.error;
    return { ...result, status: result.status ?? 1 };
  };
  const dependencies = { run: prepare, inspector: localInspector, now, gate: approveFixture };
  assert.equal(runFeatures(args, dependencies), 0);
  assert.equal(statSync(buildReceipt).mode & 0o777, 0o600);
  const build = readJson(buildReceipt, buildReceiptSchema);
  assert.equal(build.routerBinaryPath, realpathSync(host));
  assert.equal(build.cliBinaryPath, realpathSync(cli));
  assert.equal(build.cliBinaryInode, String(statSync(cli, { bigint: true }).ino));
  const child = spawn(build.routerBinaryPath, [], { cwd: dir, stdio: ["pipe", "pipe", "inherit"] });
  const closed = once(child, "close");
  const output = createInterface({ input: child.stdout });
  try {
    const line = await output[Symbol.asyncIterator]().next();
    assert.ok(!line.done, "Cargo Host exited before publishing its port");
    serviceManifest(dir, Number(line.value));
    let checks = 0;
    const run: RunCommand = (cwd, command, args) => {
      if (command !== process.execPath || args[0] !== "verification/observations/features/run.ts")
        return runCommand(cwd, command, args);
      checks++;
      writeFileSync(join(evidence, "report.json"), JSON.stringify(routerReport));
      return { status: 0, stdout: "", stderr: "" };
    };
    const inputs = ["--build-receipt", buildReceipt, "--switchboard-results", results];
    const verify = (folder: string): number => {
      const features = featureArguments({ ...files, evidence: folder });
      return runFeatures([...features, ...inputs], { run, inspector: localInspector, now });
    };
    const initial = statSync(host, { bigint: true }).ino;
    assert.equal(verify(evidence), 0);
    const receipt = readJson(join(evidence, "report-provenance.json"), reportProvenanceSchema);
    assert.equal(receipt.routerCommit, files.routerCommit);
    assert.equal(receipt.switchboardCommit, files.switchboardCommit);
    assert.equal(receipt.runningHostBinarySha512, sha512(readFileSync(host)));
    assert.equal(receipt.cliBinarySha512, sha512(readFileSync(cli)));
    assert.equal(
      receipt.switchboardReportSha512,
      sha512(readFileSync(join(evidence, "switchboard-report.json"))),
    );
    assert.equal(statSync(host, { bigint: true }).ino, initial);
    copyFileSync(host, host + ".new");
    renameSync(host + ".new", host);
    assert.notEqual(statSync(host, { bigint: true }).ino, initial);
    assert.equal(child.exitCode, null);
    assert.throws(() => verify(join(dir, "proof-again")), /inode/u);
    assert.equal(checks, 1);
  } finally {
    output.close();
    child.stdin.end();
    assert.equal((await closed)[0], 0);
  }
});
