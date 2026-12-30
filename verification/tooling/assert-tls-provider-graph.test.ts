import assert from "node:assert/strict";
import { test } from "node:test";
import {
  assertTlsProviderGraph,
  assertTlsProviderGraphAsync,
  main,
  mapWithConcurrency,
  runGatedBuild,
  runGatedBuildAsync,
  type AsyncGraphGate,
  TlsProviderGraphError,
  type BuildInvocation,
  type GraphGate,
} from "./assert-tls-provider-graph.ts";
import { runUngatedProcessAsync } from "./ungated-process.ts";
import type { CommandOptions, CommandResult, CommandRunner } from "./process-command.ts";
import { checkProductionBuildArtifacts } from "./tls-build-artifacts.ts";
import { gatedRunner } from "./tls-build-gate.ts";
import { graphViolations, parseCargoTree } from "./tls-graph-invariants.ts";
import {
  cargoTreeArguments,
  packageNameOfSpec,
  perPackageSelections,
  projectBuildCommand,
  type WorkspaceMember,
} from "./tls-graph-projection.ts";

const words = (text: string): string[] => text.split(" ").filter(Boolean);
const projected = (command: string): string =>
  cargoTreeArguments(projectBuildCommand(words(command))).join(" ");
const prefix = "--locked --prefix none --color never";

test("the five Track 2 command shapes project onto the graph they compile", () => {
  assert.equal(
    projected(
      "cargo clippy --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings",
    ),
    `${prefix} -e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --all-features --target wasm32-unknown-unknown`,
  );
  assert.equal(
    projected("cargo clippy --workspace --all-targets -- -D warnings"),
    `${prefix} -e normal,build,dev --format {p}|{f} --workspace`,
  );
  assert.equal(
    projected(
      "cargo install --debug --target-dir target --path crates/codex-router-cli --all-features --root /tmp/install",
    ),
    `${prefix} -e normal,build --format {p}|{f} --manifest-path crates/codex-router-cli/Cargo.toml --all-features`,
  );
  assert.equal(
    projected(
      "cargo build --locked --release -p collaboration-protocol --example export_protocol_types --timings",
    ),
    `${prefix} -e normal,build,dev --format {p}|{f} -p collaboration-protocol`,
  );
  assert.equal(
    projected(
      "worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features",
    ),
    `${prefix} -e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --no-default-features --target wasm32-unknown-unknown`,
  );
});

/** Track 2 v7 §3 selection rows: id, the build as CI runs it, its projected selection. */
const selectionRows: readonly (readonly [string, string, string])[] = [
  [
    "R1",
    "cargo build --locked --release -p codex-router-cli -p agent-collaboration --bins --timings",
    "-e normal,build --format {p}|{f} -p codex-router-cli -p agent-collaboration",
  ],
  [
    "R2",
    "cargo test --locked --release -p acp-client-runtime --test integration --no-run --message-format=json --timings",
    "-e normal,build,dev --format {p}|{f} -p acp-client-runtime",
  ],
  [
    "C1 bins",
    "cargo build --locked -p agent-collaboration --all-features --bins",
    "-e normal,build --format {p}|{f} -p agent-collaboration --all-features",
  ],
  [
    "C1 e2e",
    "cargo nextest run --locked --profile ci -p agent-collaboration --all-features --test e2e --no-run",
    "-e normal,build,dev --format {p}|{f} -p agent-collaboration --all-features",
  ],
  [
    "C2",
    "cargo build --locked -p codex-router-debug-hosts --features runtime-test-support --bin board-debug-runtime",
    "-e normal,build --format {p}|{f} -p codex-router-debug-hosts --features runtime-test-support",
  ],
  [
    "C3 bin",
    "cargo build --locked -p codex-router-debug-hosts --features signin-test-support --bin central_sign_in_launcher",
    "-e normal,build --format {p}|{f} -p codex-router-debug-hosts --features signin-test-support",
  ],
  [
    "C3 lint",
    "cargo clippy --locked -p codex-router-debug-hosts --features signin-test-support --all-targets -- -D warnings",
    "-e normal,build,dev --format {p}|{f} -p codex-router-debug-hosts --features signin-test-support",
  ],
  [
    "C4",
    "cargo build -p codex-router-cli --bin codex-router",
    "-e normal,build --format {p}|{f} -p codex-router-cli",
  ],
  [
    "C5",
    "cargo build -p codex-router-cli --all-features --bin codex-router",
    "-e normal,build --format {p}|{f} -p codex-router-cli --all-features",
  ],
  [
    "C6 bin",
    "cargo build -p codex-router-quota-reset-test-harness --bin codex-router-quota-reset-test-harness",
    "-e normal,build --format {p}|{f} -p codex-router-quota-reset-test-harness",
  ],
  [
    "C6 dev",
    "cargo nextest run --profile ci -p codex-router-quota-reset-test-harness",
    "-e normal,build,dev --format {p}|{f} -p codex-router-quota-reset-test-harness",
  ],
  [
    "C7 full",
    "cargo nextest archive --locked --workspace --exclude codex-router-quota-reset-test-harness --features codex-router-cli/keychain-test-support --archive-file /tmp/a.tar.zst",
    "-e normal,build,dev --format {p}|{f} --workspace --exclude codex-router-quota-reset-test-harness --features codex-router-cli/keychain-test-support",
  ],
  [
    "C7b",
    "cargo clippy --workspace --all-targets -- -D warnings",
    "-e normal,build,dev --format {p}|{f} --workspace",
  ],
  [
    "C8",
    "cargo nextest archive --locked -p collaboration-central-cloudflare --features test-support --test integration --archive-file /tmp/w.tar.zst",
    "-e normal,build,dev --format {p}|{f} -p collaboration-central-cloudflare --features test-support",
  ],
  [
    "C9",
    "cargo build --locked -p agent-collaboration --bins",
    "-e normal,build --format {p}|{f} -p agent-collaboration",
  ],
  [
    "C10",
    "cargo build --locked -p collaboration-central-tokio --no-default-features",
    "-e normal,build --format {p}|{f} -p collaboration-central-tokio --no-default-features",
  ],
  [
    "C11",
    "cargo build --locked -p codex-router-cli --bin codex-router --no-default-features --target aarch64-apple-darwin --message-format=json-render-diagnostics",
    "-e normal,build --format {p}|{f} -p codex-router-cli --no-default-features --target aarch64-apple-darwin",
  ],
  [
    "S1",
    "cargo build --locked -p central-person-link-client --features test-support",
    "-e normal,build --format {p}|{f} -p central-person-link-client --features test-support",
  ],
  [
    "W1",
    "worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features",
    "-e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --no-default-features --target wasm32-unknown-unknown",
  ],
  [
    "W2",
    "worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt --out-dir build-link -- --locked --no-default-features --features link",
    "-e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --features link --no-default-features --target wasm32-unknown-unknown",
  ],
  [
    "W3",
    "worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-test-support -- --locked --features test-support",
    "-e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --features test-support --target wasm32-unknown-unknown",
  ],
  [
    "W4",
    "worker-build crates/collaboration-central-cloudflare --dev --no-opt --out-dir build-link-test-support -- --locked --no-default-features --features link,test-support",
    "-e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --features link,test-support --no-default-features --target wasm32-unknown-unknown",
  ],
  [
    "W5",
    "cargo clippy --locked --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --target wasm32-unknown-unknown --all-features -- -D warnings",
    "-e normal,build --format {p}|{f} --manifest-path crates/collaboration-central-cloudflare/Cargo.toml --all-features --target wasm32-unknown-unknown",
  ],
  [
    "W6",
    "cargo check --locked -p collaboration-central-conformance --no-default-features --target wasm32-unknown-unknown",
    "-e normal,build --format {p}|{f} -p collaboration-central-conformance --no-default-features --target wasm32-unknown-unknown",
  ],
];

test("every Track 2 selection row projects to its expected cargo tree selection", () => {
  for (const [row, command, selection] of selectionRows)
    assert.equal(projected(command), `${prefix} ${selection}`, row);
});

test("features never imply dev edges and an unknown option fails closed", () => {
  assert.equal(projectBuildCommand(words("cargo build -p x --all-features")).devEdges, false);
  assert.equal(projectBuildCommand(words("cargo build -p x --features a,b")).devEdges, false);
  assert.throws(
    () => projectBuildCommand(words("cargo build -p x --frobnicate")),
    /unsupported cargo option/,
  );
  assert.throws(() => projectBuildCommand(words("cargo frobnicate -p x")), /does not compile/);
  assert.throws(() => projectBuildCommand(words("cargo build stray")), /positional/);
});

const rustlsLine = "rustls v0.23.46|aws_lc_rs,log,prefer-post-quantum,std,tls12";
/** The CLI's reqwest as `cargo tree` prints it today (both OTLP root sources, no provider). */
const cliReqwestLine =
  "reqwest v0.12.28|__rustls,__tls,blocking,json,rustls-tls-native-roots-no-provider,rustls-tls-webpki-roots-no-provider";
const tree = (...lines: string[]) => parseCargoTree(lines.join("\n"));

test("NATIVE-TLS holds only for one rustls 0.23.46 with the post-quantum features and its roots", () => {
  assert.deepEqual(
    graphViolations(
      tree("codex-router-cli v0.1.0 (/c)|", rustlsLine, cliReqwestLine),
      "native-tls",
      ["codex-router-cli"],
    ),
    [],
  );
  assert.match(
    graphViolations(
      tree("codex-router-cli v0.1.0 (/c)|", "rustls v0.23.46|aws_lc_rs,std,tls12"),
      "native-tls",
      ["codex-router-cli"],
    ).join(),
    /lacks feature prefer-post-quantum/,
  );
  assert.match(
    graphViolations(
      tree("x v0.1.0 (/x)|", "rustls v0.23.45|aws_lc_rs,prefer-post-quantum,std,tls12"),
      "native-tls",
      [],
    ).join(),
    /0.23.45 is not 0.23.46/,
  );
  assert.match(
    graphViolations(
      tree("x v0.1.0 (/x)|", rustlsLine, "rustls v0.22.4|ring,std"),
      "native-tls",
      [],
    ).join(),
    /exactly one rustls/,
  );
  assert.match(
    graphViolations(tree("x v0.1.0 (/x)|"), "native-tls", []).join(),
    /exactly one rustls, found 0/,
  );
  assert.match(
    graphViolations(tree(rustlsLine), "native-tls", ["codex-router-cli"]).join(),
    /root codex-router-cli is absent/,
  );
  assert.deepEqual(graphViolations([], "native-tls", []), ["the dependency graph is empty"]);
});

test("NATIVE-NO-RING rejects every ring edge, fips and aws-lc-fips-sys, but not non-fips", () => {
  for (const [line, expected] of [
    ["hyper-rustls v0.27.9|http1,ring", /hyper-rustls 0.27.9 enables ring/],
    ["tokio-rustls v0.26.4|ring", /tokio-rustls 0.26.4 enables ring/],
    ["reqwest v0.12.28|__rustls-ring,blocking", /reqwest 0.12.28 enables __rustls-ring/],
    ["rustls-webpki v0.103.16|ring,std", /rustls-webpki 0.103.16 enables ring/],
    ["quinn v0.11.0|rustls-ring", /quinn 0.11.0 enables rustls-ring/],
    ["rustls v0.23.46|aws_lc_rs,prefer-post-quantum,ring,std,tls12", /rustls 0.23.46 enables ring/],
    ["aws-lc-rs v1.18.2|fips", /aws-lc-rs 1.18.2 enables fips/],
    ["aws-lc-fips-sys v0.13.0|", /aws-lc-fips-sys 0.13.0 is present/],
  ] as const)
    assert.match(
      graphViolations(tree("x v0.1.0 (/x)|", rustlsLine, line), "native-no-ring", []).join(),
      expected,
      line,
    );
  assert.deepEqual(
    graphViolations(
      tree("x v0.1.0 (/x)|", rustlsLine, "aws-lc-rs v1.18.2|aws-lc-sys,non-fips,prebuilt-nasm"),
      "native-no-ring",
      ["x"],
    ),
    [],
  );
  assert.deepEqual(
    graphViolations(tree("message-board v0.1.0 (/m)|"), "native-no-ring", ["message-board"]),
    [],
  );
});

test("WORKER-NONE rejects every TLS provider package in a Worker graph", () => {
  for (const name of ["rustls", "ring", "aws-lc-rs", "aws-lc-sys", "aws-lc-fips-sys"])
    assert.match(
      graphViolations(tree("worker v0.8.7|", `${name} v1.0.0|`), "worker-none", []).join(),
      new RegExp(`${name} 1.0.0 is in the Worker graph`),
    );
  assert.deepEqual(
    graphViolations(tree("worker v0.8.7|", "serde v1.0.228|std"), "worker-none", []),
    [],
  );
});

test("a codex-router-cli graph keeps both OTLP root sources and no provider-bundling roots (F4, O3)", () => {
  const cli = "codex-router-cli v0.1.0 (/c)|";
  for (const role of ["native-tls", "native-no-ring"] as const) {
    assert.deepEqual(
      graphViolations(tree(cli, rustlsLine, cliReqwestLine), role, ["codex-router-cli"]),
      [],
      role,
    );
    for (const [dropped, kept] of [
      ["rustls-tls-webpki-roots-no-provider", "rustls-tls-native-roots-no-provider"],
      ["rustls-tls-native-roots-no-provider", "rustls-tls-webpki-roots-no-provider"],
    ])
      assert.deepEqual(
        graphViolations(
          tree(cli, rustlsLine, `reqwest v0.12.28|__rustls,__tls,blocking,json,${kept}`),
          role,
          ["codex-router-cli"],
        ),
        [`reqwest 0.12.28 lacks OTLP root feature ${dropped}`],
        `${role} without ${dropped}`,
      );
    assert.deepEqual(
      graphViolations(tree(cli, rustlsLine, `${cliReqwestLine},rustls-tls-webpki-roots`), role, [
        "codex-router-cli",
      ]),
      ["reqwest 0.12.28 enables provider-bundling rustls-tls-webpki-roots"],
      `${role} with a bundling root feature`,
    );
    assert.deepEqual(
      graphViolations(tree(cli, rustlsLine), role, ["codex-router-cli"]),
      ["codex-router-cli graph has no reqwest 0.12.x for its OTLP exporters"],
      `${role} without an exporter reqwest`,
    );
  }
  assert.deepEqual(
    graphViolations(
      tree("codex-router-proxy v0.1.0 (/p)|", rustlsLine, "reqwest v0.12.28|__rustls,blocking"),
      "native-tls",
      ["codex-router-proxy"],
    ),
    [],
    "a graph without codex-router-cli is not held to the exporter root policy",
  );
  assert.deepEqual(
    graphViolations(
      tree(cli, rustlsLine, cliReqwestLine, "reqwest v0.13.4|__rustls,blocking"),
      "native-no-ring",
      ["codex-router-cli"],
    ),
    [],
    "another reqwest line in the same graph is not the exporters' client",
  );
});

const members: WorkspaceMember[] = [
  {
    name: "codex-router-cli",
    manifestPath: "/w/cli/Cargo.toml",
    features: ["keychain-test-support", "default"],
  },
  { name: "codex-router-proxy", manifestPath: "/w/proxy/Cargo.toml", features: ["test-support"] },
  { name: "codex-router-quota-reset-test-harness", manifestPath: "/w/h/Cargo.toml", features: [] },
];

test("per-package selections keep each member's own features and drop a sibling's (F9)", () => {
  const scoped = projectBuildCommand(
    words(
      "cargo nextest archive --locked -p codex-router-cli -p codex-router-proxy --features codex-router-cli/keychain-test-support --archive-file /a",
    ),
  );
  assert.deepEqual(
    perPackageSelections(scoped, members).map((selection) =>
      cargoTreeArguments(selection).join(" "),
    ),
    [
      `${prefix} -e normal,build,dev --format {p}|{f} -p codex-router-cli --features codex-router-cli/keychain-test-support`,
      `${prefix} -e normal,build,dev --format {p}|{f} -p codex-router-proxy`,
    ],
  );
  const full = projectBuildCommand(
    words(
      "cargo nextest archive --locked --workspace --exclude codex-router-quota-reset-test-harness --archive-file /a",
    ),
  );
  assert.deepEqual(
    perPackageSelections(full, members).map((selection) => selection.packages),
    [["codex-router-cli"], ["codex-router-proxy"]],
  );
  const dependencyFeature = projectBuildCommand(
    words(
      "cargo build -p codex-router-proxy --features rustls/logging --no-default-features --target x86_64-unknown-linux-gnu",
    ),
  );
  const [proxy] = perPackageSelections(dependencyFeature, members);
  assert.deepEqual(proxy?.features, ["rustls/logging"]);
  assert.equal(proxy?.noDefaultFeatures, true);
  assert.equal(proxy?.target, "x86_64-unknown-linux-gnu");
  assert.throws(
    () => perPackageSelections(projectBuildCommand(words("cargo build -p not-a-member")), members),
    /not a workspace member/,
  );
});

/** A cargo that answers `tree` from `graphs` keyed by the selected package, and records calls. */
function scriptedCargo(
  graphs: Record<string, string>,
  calls: (readonly string[])[] = [],
): CommandRunner {
  return (command: readonly string[], _options: CommandOptions): CommandResult => {
    calls.push(command);
    if (command[1] === "metadata")
      return {
        status: 0,
        stderr: "",
        stdout: JSON.stringify({
          workspace_members: members.map((member) => member.name),
          packages: members.map((member) => ({
            id: member.name,
            name: member.name,
            manifest_path: member.manifestPath,
            features: Object.fromEntries(member.features.map((feature) => [feature, []])),
          })),
        }),
      };
    const selected = command.filter((_, index) => command[index - 1] === "-p");
    const key =
      selected.join(",") +
      (command.includes("--features") ? `+${command[command.indexOf("--features") + 1]}` : "");
    const graph = graphs[key];
    if (graph === undefined) return { status: 101, stdout: "", stderr: `no graph for ${key}` };
    return { status: 0, stdout: graph, stderr: "" };
  };
}

const goodCli = `codex-router-cli v0.1.0 (/w/cli)|\n${rustlsLine}\n${cliReqwestLine}`;
const goodProxy = `codex-router-proxy v0.1.0 (/w/proxy)|\n${rustlsLine}`;

test("a sibling cannot hide a member whose own graph misses a post-quantum feature (F9)", () => {
  const command = words(
    "cargo nextest archive --locked -p codex-router-cli -p codex-router-proxy --archive-file /a",
  );
  const healthyUnion = `codex-router-cli v0.1.0 (/w/cli)|\ncodex-router-proxy v0.1.0 (/w/proxy)|\n${rustlsLine}\n${cliReqwestLine}`;
  const brokenProxy = "codex-router-proxy v0.1.0 (/w/proxy)|\nrustls v0.23.46|aws_lc_rs,std,tls12";
  const union = assertTlsProviderGraph({ command }, "native-no-ring", {
    runner: scriptedCargo({ "codex-router-cli,codex-router-proxy": healthyUnion }),
  });
  assert.equal(union.checked.length, 2);
  assert.throws(
    () =>
      assertTlsProviderGraph({ command }, "native-no-ring", {
        perPackage: true,
        runner: scriptedCargo({
          "codex-router-cli,codex-router-proxy": healthyUnion,
          "codex-router-cli": goodCli,
          "codex-router-proxy": brokenProxy,
        }),
      }),
    (error: unknown) =>
      error instanceof TlsProviderGraphError &&
      error.violations.length === 2 &&
      error.violations.every((violation) =>
        /-p codex-router-proxy .*lacks feature prefer-post-quantum/.test(violation),
      ),
  );
  assert.equal(
    assertTlsProviderGraph({ command }, "native-no-ring", {
      perPackage: true,
      runner: scriptedCargo({
        "codex-router-cli,codex-router-proxy": healthyUnion,
        "codex-router-cli": goodCli,
        "codex-router-proxy": goodProxy,
      }),
    }).checked.length,
    6,
  );
});

test("a native gate checks both native targets; a failed cargo tree is a rejection", () => {
  const calls: (readonly string[])[] = [];
  assertTlsProviderGraph({ command: words("cargo build -p codex-router-cli") }, "native-tls", {
    runner: scriptedCargo({ "codex-router-cli": goodCli }, calls),
  });
  assert.deepEqual(
    calls.map((call) => call.at(-1)),
    ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"],
  );
  assert.throws(
    () =>
      assertTlsProviderGraph(
        { command: words("cargo build -p codex-router-proxy") },
        "native-tls",
        { runner: scriptedCargo({}) },
      ),
    /exited 101: no graph for codex-router-proxy/,
  );
  assert.throws(
    () =>
      assertTlsProviderGraph(
        { command: words("cargo build -p codex-router-proxy") },
        "worker-none",
        { runner: scriptedCargo({}) },
      ),
    /names its wasm target/,
  );
});

test("a package ID spec selects its package as the root, as Cargo resolves it", () => {
  for (const [spec, name] of [
    ["codex-router-cli", "codex-router-cli"],
    ["codex-router-cli@0.1.0", "codex-router-cli"],
    ["path+file:///w/crates/codex-router-cli", "codex-router-cli"],
    ["path+file:///w/crates/cli-dir#codex-router-cli", "codex-router-cli"],
    ["path+file:///w/crates/codex-router-cli#0.1.0", "codex-router-cli"],
    ["path+file:///w/crates/cli-dir#codex-router-cli@0.1.0", "codex-router-cli"],
    ["registry+https://github.com/rust-lang/crates.io-index#rustls@0.23.46", "rustls"],
  ] as const)
    assert.equal(packageNameOfSpec(spec), name, spec);
  const spec = "path+file:///w/crates/codex-router-cli";
  const command = words(`cargo check --locked --package ${spec} --all-targets`);
  assert.equal(
    assertTlsProviderGraph({ command }, "native-no-ring", {
      runner: scriptedCargo({ [spec]: goodCli }),
    }).checked.length,
    2,
  );
  assert.throws(
    () =>
      assertTlsProviderGraph({ command }, "native-no-ring", {
        runner: scriptedCargo({ [spec]: goodProxy }),
      }),
    /root codex-router-cli is absent/,
  );
  assert.deepEqual(
    perPackageSelections(projectBuildCommand(command), members).map(
      (selection) => selection.packages,
    ),
    [["codex-router-cli"]],
  );
});

test("runGatedBuild never reaches the build runner after a rejected or mismatched gate (F8)", () => {
  const invocation: BuildInvocation = {
    command: words("cargo build -p codex-router-cli"),
    cwd: "/w",
    env: { A: "1" },
  };
  let builds = 0;
  const build = () => ++builds;
  const rejecting: GraphGate = (gated) => {
    throw new TlsProviderGraphError(gated.command, ["ring"]);
  };
  assert.throws(
    () => runGatedBuild(invocation, "native-tls", build, rejecting),
    TlsProviderGraphError,
  );
  const swallowing: GraphGate = () => ({
    invocation: { command: words("cargo build -p other") },
    role: "native-tls",
    checked: [],
  });
  assert.throws(
    () => runGatedBuild(invocation, "native-tls", build, swallowing),
    /does not match the build/,
  );
  const otherEnvironment: GraphGate = (gated) => ({
    invocation: { ...gated, env: { A: "2" } },
    role: "native-tls",
    checked: [],
  });
  assert.throws(
    () => runGatedBuild(invocation, "native-tls", build, otherEnvironment),
    /does not match the build/,
  );
  const otherRole: GraphGate = (gated) => ({
    invocation: gated,
    role: "native-no-ring",
    checked: [],
  });
  assert.throws(
    () => runGatedBuild(invocation, "native-tls", build, otherRole),
    /does not match the build/,
  );
  assert.equal(builds, 0);
  const approving: GraphGate = (gated) => ({ invocation: gated, role: "native-tls", checked: [] });
  assert.equal(runGatedBuild(invocation, "native-tls", build, approving), 1);
});

test("the gated process runner gates compiling commands, passes read-only ones and refuses unknown verbs", () => {
  const ran: (readonly string[])[] = [];
  const raw: CommandRunner = (command) => {
    ran.push(command);
    return { status: 0, stdout: "", stderr: "" };
  };
  const gateCalls: BuildInvocation[] = [];
  const rejecting: GraphGate = (invocation) => {
    gateCalls.push(invocation);
    throw new TlsProviderGraphError(invocation.command, ["rejected"]);
  };
  const runner = gatedRunner(raw, rejecting);
  for (const command of [
    "cargo build -p x",
    "cargo nextest run -p x",
    "cargo test -p x -- --list",
    "worker-build crates/w -- --locked",
    "cargo install --path crates/x",
  ])
    assert.throws(
      () => runner(words(command), { cwd: "/w", env: { B: "1" } }),
      TlsProviderGraphError,
      command,
    );
  assert.equal(ran.length, 0);
  assert.deepEqual(gateCalls[0], {
    command: words("cargo build -p x"),
    cwd: "/w",
    env: { B: "1" },
  });
  assert.throws(() => runner(words("cargo frobnicate"), {}), /unknown cargo verb frobnicate/);
  for (const command of [
    "cargo metadata --no-deps",
    "cargo tree -p x",
    "cargo clean --package x",
    "cargo nextest run --binaries-metadata m.json",
    "git status",
    "cargo install worker-build --version 0.8.7",
  ])
    runner(words(command), {});
  assert.equal(ran.length, 6);
  assert.equal(gateCalls.length, 5);
});

const owner = "owner-id";
const cli = "cli-id";
const names = new Map([
  [owner, "switchboard-outbound-tls"],
  [cli, "codex-router-cli"],
]);
const artifact = (id: string, name: string, kind: string[], test = false) =>
  JSON.stringify({
    reason: "compiler-artifact",
    package_id: id,
    target: { name, kind },
    profile: { test },
  });
const finished = (success = true) => JSON.stringify({ reason: "build-finished", success });

test("a production build's JSON lines exclude every owner test target (F6)", () => {
  const good = [
    artifact(owner, "switchboard_outbound_tls", ["lib"]),
    artifact(cli, "codex-router", ["bin"]),
    finished(),
  ].join("\n");
  assert.match(
    checkProductionBuildArtifacts(good, names, ["codex-router-cli"]),
    /no switchboard-outbound-tls test target/,
  );
  const cases: [string, RegExp][] = [
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"]),
        artifact(owner, "integration", ["test"]),
        artifact(cli, "codex-router", ["bin"]),
        finished(),
      ].join("\n"),
      /test target integration/,
    ],
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"], true),
        artifact(cli, "codex-router", ["bin"]),
        finished(),
      ].join("\n"),
      /test target switchboard_outbound_tls/,
    ],
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"]),
        artifact(owner, "foreign_provider_preinstalled", ["lib"]),
        finished(),
      ].join("\n"),
      /negative control/,
    ],
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"]),
        artifact(cli, "codex-router", ["bin"]),
      ].join("\n"),
      /without build-finished/,
    ],
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"]),
        artifact(cli, "codex-router", ["bin"]),
        finished(false),
      ].join("\n"),
      /failed build/,
    ],
    [
      [artifact(owner, "switchboard_outbound_tls", ["lib"]), '{"reason":"compiler-artif'].join(
        "\n",
      ),
      /does not parse/,
    ],
    [finished(), /no compiler artifacts/],
    [
      [artifact(owner, "switchboard_outbound_tls", ["lib"]), finished()].join("\n"),
      /not a build of codex-router-cli/,
    ],
    [
      [artifact(cli, "codex-router", ["bin"]), finished()].join("\n"),
      /do not build the switchboard-outbound-tls library/,
    ],
    [
      [
        artifact(owner, "switchboard_outbound_tls", ["lib"]),
        artifact(cli, "codex-router", ["bin"]),
        finished(),
        finished(),
      ].join("\n"),
      /after build-finished/,
    ],
  ];
  for (const [lines, expected] of cases)
    assert.throws(
      () => checkProductionBuildArtifacts(lines, names, ["codex-router-cli"]),
      expected,
    );
});

test("async process capture normalizes both streams and preserves the exit status", async () => {
  const script = String.raw`process.stdout.write("α\r\nb\rc"); process.stderr.write("d\re\r\n"); process.exitCode = 7;`;
  assert.deepEqual(await runUngatedProcessAsync([process.execPath, "-e", script], {}), {
    stdout: "α\nb\nc",
    stderr: "d\ne\n",
    status: 7,
  });
  await assert.rejects(runUngatedProcessAsync([], {}), /must name an executable/);
  await assert.rejects(
    runUngatedProcessAsync([process.execPath + "/missing"], {}),
    /ENOTDIR|ENOENT/,
  );
});

const graphInvocation = {
  command: words("cargo build -p codex-router-cli -p codex-router-proxy"),
  cwd: "/w",
  env: { A: "1" },
};
const healthyGraphs = {
  "codex-router-cli,codex-router-proxy": `${goodCli}\ncodex-router-proxy v0.1.0 (/w/proxy)|`,
  "codex-router-cli": goodCli,
  "codex-router-proxy": goodProxy,
};

test("without metadata the first native tree finishes before the second starts", async () => {
  for (const options of [{}, { perPackage: false }]) {
    const runner = scriptedCargo(healthyGraphs);
    const releaseFirst = Promise.withResolvers<void>();
    const events: string[] = [];
    const approval = assertTlsProviderGraphAsync(graphInvocation, "native-tls", {
      ...options,
      concurrency: 2,
      runner: async (command, commandOptions) => {
        assert.equal(command[1], "tree");
        const target = command.at(-1);
        events.push(`start ${target}`);
        if (events.length === 1) await releaseFirst.promise;
        events.push(`finish ${target}`);
        return runner(command, commandOptions);
      },
    });
    assert.deepEqual(events, ["start aarch64-apple-darwin"]);
    releaseFirst.resolve();
    assert.equal((await approval).checked.length, 2);
    assert.deepEqual(events, [
      "start aarch64-apple-darwin",
      "finish aarch64-apple-darwin",
      "start x86_64-unknown-linux-gnu",
      "finish x86_64-unknown-linux-gnu",
    ]);
  }
});

test("per-package checks refill a bounded pool while the first tree is pending", async () => {
  const runner = scriptedCargo(healthyGraphs);
  const concurrency = 2;
  const releaseMetadata = Promise.withResolvers<void>();
  const releaseFirst = Promise.withResolvers<void>();
  let started = 0;
  let inFlight = 0;
  let maxInFlight = 0;
  const pending = assertTlsProviderGraphAsync(graphInvocation, "native-no-ring", {
    perPackage: true,
    concurrency,
    runner: async (command, options) => {
      assert.deepEqual(options, { cwd: "/w", env: { A: "1" } });
      if (command[1] === "metadata") {
        await releaseMetadata.promise;
        return runner(command, options);
      }
      assert.equal(command[1], "tree");
      started++;
      inFlight++;
      maxInFlight = Math.max(maxInFlight, inFlight);
      if (started === 6) releaseFirst.resolve();
      if (started === 1) await releaseFirst.promise;
      else await Promise.resolve();
      inFlight--;
      return runner(command, options);
    },
  });
  assert.equal(started, 0);
  releaseMetadata.resolve();
  const approval = await pending;
  assert.equal(maxInFlight, concurrency);
  assert.ok(maxInFlight > 1);
  assert.equal(approval.checked.length, 6);
  assert.deepEqual(
    approval,
    assertTlsProviderGraph(graphInvocation, "native-no-ring", { runner, perPackage: true }),
  );
});

test("reverse completion preserves sync graph checks and all violation messages", async () => {
  const runner = scriptedCargo(healthyGraphs);
  const sync = assertTlsProviderGraph(graphInvocation, "native-no-ring", {
    runner,
    perPackage: true,
  });
  for (const rejected of [false, true]) {
    const pending = sync.checked.map(() => Promise.withResolvers<void>());
    const ready = Promise.withResolvers<void>();
    let started = 0;
    const result = assertTlsProviderGraphAsync(graphInvocation, "native-no-ring", {
      perPackage: true,
      concurrency: pending.length,
      runner: async (command, options) => {
        if (command[1] === "metadata") return runner(command, options);
        const index = started++;
        const task = pending[index];
        assert.ok(task);
        if (started === pending.length) ready.resolve();
        await task.promise;
        return rejected
          ? { status: 101, stderr: `failure ${index}\n`, stdout: "" }
          : runner(command, options);
      },
    });
    await ready.promise;
    for (const entry of pending.toReversed()) entry.resolve();
    if (rejected) {
      await assert.rejects(result, (error: unknown) => {
        assert.ok(error instanceof TlsProviderGraphError);
        assert.deepEqual(
          error.violations,
          sync.checked.map((label, index) => `${label} exited 101: failure ${index}`),
        );
        return true;
      });
    } else assert.deepEqual(await result, sync);
  }
});

test("a successful tree command cannot hide a member's provider violation", async () => {
  const runner = scriptedCargo({
    ...healthyGraphs,
    "codex-router-proxy": goodProxy + "\naws-lc-fips-sys v1.0.0|",
  });
  await assert.rejects(
    assertTlsProviderGraphAsync(graphInvocation, "native-no-ring", {
      perPackage: true,
      runner: async (...args) => runner(...args),
    }),
    (error: unknown) =>
      error instanceof TlsProviderGraphError &&
      error.violations.length === 2 &&
      error.violations.every((message) =>
        /-p codex-router-proxy .*aws-lc-fips-sys 1.0.0 is present/.test(message),
      ),
  );
});

test("invalid concurrency stops before metadata or tree execution", async () => {
  for (const concurrency of [0, -1, 1.5, NaN]) {
    await assert.rejects(
      assertTlsProviderGraphAsync(graphInvocation, "native-no-ring", {
        perPackage: true,
        concurrency,
        runner: async () => assert.fail("unexpected command"),
      }),
      /concurrency must be a positive integer/,
    );
  }
});

test("a rejected worker stops siblings from starting queued tasks", async () => {
  const first = Promise.withResolvers<void>();
  const sibling = Promise.withResolvers<void>();
  const lateFailure = Promise.withResolvers<void>();
  const started: number[] = [];
  const result = mapWithConcurrency([1, 2, 3, 4, 5], 3, (item) => {
    started.push(item);
    if (item === 3) return lateFailure.promise;
    return item === 1 ? first.promise : sibling.promise;
  });
  assert.deepEqual(started, [1, 2, 3]);
  first.reject(new Error("first failed"));
  await assert.rejects(result, /first failed/);
  lateFailure.reject(new Error("already running sibling failed"));
  sibling.resolve();
  await sibling.promise;
  assert.deepEqual(started, [1, 2, 3]);
});

test("async gate and build share a snapshot isolated from caller mutations", async () => {
  const command = [...graphInvocation.command];
  const env = { ...graphInvocation.env };
  const entered = Promise.withResolvers<BuildInvocation>();
  const release = Promise.withResolvers<void>();
  const result = runGatedBuildAsync(
    { command, cwd: graphInvocation.cwd, env },
    "native-tls",
    async (invocation) => invocation,
    async (invocation, role) => {
      entered.resolve(invocation);
      await release.promise;
      return { invocation, role, checked: [] };
    },
  );
  const gated = await entered.promise;
  command.push("--all-features");
  env.A = "changed";
  release.resolve();
  const built = await result;
  assert.deepEqual(built, graphInvocation);
  assert.equal(built, gated);
});

test("async gated builds require matching approval before the callback runs", async () => {
  let builds = 0;
  const build = async () => ++builds;
  const run = (gate: AsyncGraphGate) =>
    runGatedBuildAsync(graphInvocation, "native-tls", build, gate);
  await assert.rejects(
    run(async () => {
      throw new TlsProviderGraphError(graphInvocation.command, ["ring"]);
    }),
    TlsProviderGraphError,
  );
  for (const mismatch of [
    { command: ["cargo", "check"] },
    { cwd: "/other" },
    { env: { A: "2" } },
  ]) {
    await assert.rejects(
      run(async (invocation, role) => ({
        invocation: { ...invocation, ...mismatch },
        role,
        checked: [],
      })),
      /does not match/,
    );
  }
  await assert.rejects(
    run(async (invocation) => ({ invocation, role: "worker-none", checked: [] })),
    /does not match/,
  );
  assert.equal(builds, 0);
  assert.equal(await run(async (invocation, role) => ({ invocation, role, checked: [] })), 1);
});

test("the async graph CLI adapts a sync runner and prefers an explicit async runner", async () => {
  const args = ["native-no-ring", "--per-package", "--", ...graphInvocation.command];
  assert.equal(await main(args, scriptedCargo(healthyGraphs)), 0);
  assert.equal(
    await main(args, scriptedCargo({}), async (...args) => scriptedCargo(healthyGraphs)(...args)),
    0,
  );
});
