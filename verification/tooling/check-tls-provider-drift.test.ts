import assert from "node:assert/strict";
import { resolve } from "node:path";
import { test } from "node:test";
import { driftViolations } from "./check-tls-provider-drift.ts";
import { classifyBuildCommand } from "./tls-build-classification.ts";
import { lexTypeScript, typeScriptViolations } from "./tls-drift-typescript.ts";
import { workflowViolations } from "./tls-drift-workflows.ts";

const repositoryRoot = resolve(import.meta.dirname, "../..");
const gate = "node verification/tooling/assert-tls-provider-graph.ts";

function step(...lines: string[]): string {
  return [
    "jobs:",
    "  build:",
    "    steps:",
    "      - name: step",
    "        run: |",
    ...lines.map((line) => `          ${line}`),
  ].join("\n");
}

test("the real read-only workflow commands are read-only-inspect, never a catch-all (F7)", () => {
  for (const command of [
    "cargo fmt --all -- --check",
    "cargo tree --locked --color never --target aarch64-apple-darwin -p codex-router-cli -p agent-collaboration -e normal,build,features",
    "cargo deny check",
    "cargo audit",
    "cargo fetch --locked",
    "cargo metadata --locked --no-deps --format-version 1",
  ])
    assert.equal(classifyBuildCommand(command.split(" ")).kind, "read-only-inspect", command);
  assert.equal(classifyBuildCommand(["cargo", "frobnicate"]).kind, "unclassified");
  assert.equal(classifyBuildCommand(["cargo", "nextest", "replay"]).kind, "unclassified");
  assert.equal(classifyBuildCommand(["cargo", "nextest", "list", "-p", "x"]).kind, "graph-build");
  assert.equal(
    classifyBuildCommand(["cargo", "nextest", "run", "--binaries-metadata", "m.json"]).kind,
    "archive-consumer",
  );
  assert.equal(
    classifyBuildCommand(["cargo", "install", "worker-build", "--version", "0.8.7"]).kind,
    "tool-install",
  );
  assert.equal(classifyBuildCommand(["worker-build", "--version"]).kind, "tool-install");
});

test("the repository's workflows and tooling have no ungated build site", () => {
  assert.deepEqual(driftViolations(repositoryRoot), []);
});

test("a workflow build passes only behind an earlier, matching, honoured gate of an accepted role", () => {
  const build = "cargo build --locked -p codex-router-cli --bin codex-router";
  assert.deepEqual(workflowViolations("ci.yml", step(`${gate} native-tls -- ${build}`, build)), []);
  assert.deepEqual(
    workflowViolations(
      "ci.yml",
      step(`set -euo pipefail`, `${gate} native-tls -- ${build}`, `${build} 2>&1 | tee build.log`),
    ),
    [],
  );
  const cases: [string, string, RegExp][] = [
    ["missing", step(build), /missing gate before graph-build/],
    [
      "mismatched",
      step(`${gate} native-tls -- cargo build --locked -p codex-router-cli`, build),
      /mismatched gate/,
    ],
    ["late", step(build, `${gate} native-tls -- ${build}`), /late gate/],
    ["ignored ||", step(`${gate} native-tls -- ${build} || true`, build), /failure ignored/],
    ["ignored set +e", step("set +e", `${gate} native-tls -- ${build}`, build), /failure ignored/],
    ["ignored background", step(`${gate} native-tls -- ${build} &`, build), /failure ignored/],
    ["wrong role", step(`${gate} worker-none -- ${build}`, build), /cannot approve graph-build/],
    [
      "worker native role",
      step(
        `${gate} native-tls -- worker-build crates/w -- --locked`,
        "worker-build crates/w -- --locked",
      ),
      /cannot approve graph-build/,
    ],
    [
      "unknown verb",
      step("cargo frobnicate -p x"),
      /unclassified invocation \(unknown cargo verb frobnicate\)/,
    ],
    [
      "substitution",
      step('graph="$(cargo build -p x)"'),
      /missing gate before graph-build cargo build -p x/,
    ],
    [
      "continued",
      step("cargo nextest archive --locked \\", "  -p x --archive-file a.tar.zst"),
      /missing gate before graph-build cargo nextest archive --locked -p x/,
    ],
  ];
  for (const [name, workflow, expected] of cases)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
});

test("workflow scanning reaches loops, conditionals and single-line runs", () => {
  const loop = step(
    "for crate in a b; do",
    '  if has "$crate"; then',
    `    ${gate} native-no-ring -- cargo check --locked -p "$crate"`,
    '    cargo check --locked -p "$crate"',
    "  fi",
    "done",
  );
  assert.deepEqual(workflowViolations("ci.yml", loop), []);
  const single = [
    "jobs:",
    "  a:",
    "    steps:",
    "      - run: cargo clippy --workspace --all-targets -- -D warnings",
  ].join("\n");
  assert.match(
    workflowViolations("ci.yml", single).join(),
    /missing gate before graph-build cargo clippy --workspace/,
  );
});

const cliBuild = "cargo build --locked -p codex-router-cli";
const cliGate = `${gate} native-tls -- ${cliBuild}`;

test("a gate approves a build only from the build's own block or an enclosing one (O1)", () => {
  const accepted: [string, string][] = [
    ["same branch", step("if cond; then", cliGate, cliBuild, "fi")],
    ["outer gate dominates the branch", step(cliGate, "if cond; then", cliBuild, "fi")],
    ["outer gate dominates a loop body", step(cliGate, "for x in a b; do", cliBuild, "done")],
    ["gate and build in one && list", step(`${cliGate} && ${cliBuild}`)],
    ["same subshell", step("(", cliGate, cliBuild, ")")],
    ["same function body", step("go() {", cliGate, cliBuild, "}", "go")],
    ["outer gate into a brace group", step(cliGate, "{", cliBuild, "} >> log")],
  ];
  for (const [name, workflow] of accepted)
    assert.deepEqual(workflowViolations("ci.yml", workflow), [], name);
  const rejected: [string, string, RegExp][] = [
    // The Verifier's O1 probe: the gate's branch never runs, the build always does.
    [
      "skipped branch",
      step("if false; then", cliGate, "fi", cliBuild),
      /line 7 may not run before .*branch, loop or block the build is outside/,
    ],
    [
      "gate in then, build in else",
      step("if cond; then", cliGate, "else", cliBuild, "fi"),
      /branch, loop or block/,
    ],
    [
      "gate in elif, build after fi",
      step("if a; then", ":", "elif b; then", cliGate, "fi", cliBuild),
      /branch, loop or block/,
    ],
    [
      "gate in a loop that may not run",
      step("for x in; do", cliGate, "done", cliBuild),
      /branch, loop or block/,
    ],
    [
      "gate as the if condition",
      step(`if ${cliGate}; then`, cliBuild, "fi"),
      /runs as a condition/,
    ],
    [
      "gate skipped by &&",
      step(`false && ${cliGate}`, cliBuild),
      /follows &&, so it can be skipped/,
    ],
    [
      "gate skipped by ||",
      step(`true || ${cliGate}`, cliBuild),
      /follows \|\|, so it can be skipped/,
    ],
    [
      "gate guarding another && list",
      step(`${cliGate} && echo ok`, cliBuild),
      /guards only its own && list/,
    ],
    ["gate in a function body", step("go() {", cliGate, "}", cliBuild), /branch, loop or block/],
    [
      "build in a function body",
      step(cliGate, "go() {", cliBuild, "}", "go"),
      /inside a function body/,
    ],
    [
      "gate in a case arm",
      step("case x in", `  a) ${cliGate};;`, "esac", cliBuild),
      /it runs inside a case arm/,
    ],
    [
      "gate in one case arm, build in another",
      step("case x in", `  a) ${cliGate};;`, `  b) ${cliBuild};;`, "esac"),
      /it runs inside a case arm/,
    ],
    ["gate in a subshell", step("(", cliGate, ")", cliBuild), /branch, loop or block/],
    [
      "gate in a substitution",
      step(`out="$(${cliGate})"`, cliBuild),
      /inside a command substitution/,
    ],
    [
      "unbalanced fi",
      step(cliGate, "fi", cliBuild),
      /control flow cannot be followed \(fi without if\)/,
    ],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
});

test("a gate stops approving once a variable its argv expands can change (O2, DR9)", () => {
  const archive =
    'cargo nextest archive --locked "${package_args[@]}" --archive-file archive.tar.zst';
  const archiveGate = `${gate} native-no-ring --per-package -- ${archive}`;
  // The Verifier's O2 probe: the gate checks one selection, the archive builds another.
  assert.match(
    workflowViolations(
      "ci.yml",
      step(
        "set -euo pipefail",
        "package_args=(-p codex-router-cli)",
        archiveGate,
        "package_args=(-p codex-router-proxy)",
        archive,
      ),
    ).join("\n"),
    /\$package_args changes at line 9, between the gate and the build/,
  );
  assert.deepEqual(
    workflowViolations(
      "ci.yml",
      step("set -euo pipefail", "package_args=(-p codex-router-cli)", archiveGate, archive),
    ),
    [],
    "unmutated selection",
  );
  const build = 'cargo build --locked -p "$crate"';
  const crateGate = `${gate} native-tls -- ${build}`;
  const rejected: [string, string, RegExp][] = [
    [
      "read after the gate",
      step(crateGate, "read -r crate < crates.txt", build),
      /\$crate changes at line 7/,
    ],
    [
      "export after the gate",
      step(crateGate, "export crate=other", build),
      /\$crate changes at line 7/,
    ],
    ["unset after the gate", step(crateGate, "unset crate", build), /\$crate changes at line 7/],
    ["append after the gate", step(crateGate, "crate+=x", build), /\$crate changes at line 7/],
    ["eval after the gate", step(crateGate, 'eval "$script"', build), /changes at line 7/],
    [
      "loop repeats the build after a change",
      step(crateGate, "for x in a b; do", build, "crate=next", "done"),
      /\$crate changes at line 9, inside a loop the build repeats in/,
    ],
    [
      "a function can change it",
      step("pick() {", "crate=other", "}", crateGate, build),
      /a function in this step can change \$crate/,
    ],
    [
      "bash changes it by itself",
      step(`${gate} native-tls -- cargo build -p "x$RANDOM"`, 'cargo build -p "x$RANDOM"'),
      /bash changes by itself/,
    ],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
  assert.deepEqual(
    workflowViolations("ci.yml", step("for crate in a b; do", crateGate, build, "done")),
    [],
    "a loop variable set before the gate in the same iteration",
  );
  // DR9: `time` runs its assignments in this shell; a subshell keeps them to itself.
  const scan = (...lines: string[]) => workflowViolations("ci.yml", step(...lines)).join("\n");
  const timed: [string[], RegExp][] = [
    [[crateGate, "time crate=other", build], /\$crate changes at line 7/],
    [[crateGate, "time -p time -- crate=other", build], /\$crate changes at line 7/],
    [[crateGate, "time ! crate=other", build], /\$crate changes at line 7/],
    [[crateGate, "time crate+=x", build], /\$crate changes at line 7/],
    [[crateGate, "for x in a b; do", build, "time crate=next", "done"], /line 9, inside a loop/],
    [["pick() {", "time crate=other", "}", crateGate, build], /a function in this step can/],
    [[`( ${crateGate}; time crate=other; ${build} )`], /\$crate changes at line 6/],
  ];
  for (const [lines, expected] of timed) assert.match(scan(...lines), expected, lines.join("; "));
  const contained = ["( time crate=other )", "time cargo metadata --no-deps"];
  contained.push("env crate=other cargo metadata --no-deps");
  for (const middle of contained) assert.equal(scan(crateGate, middle, build), "", middle);
});

test("a gate stops approving once a subscript, slice or arithmetic input can change (RC1)", () => {
  const indexedBuild = 'cargo build --locked -p "${names[index]}"';
  const indexedGate = `${gate} native-tls -- ${indexedBuild}`;
  const names = "names=(codex-router-cli codex-router-proxy)";
  // The Verifier's RC1 probe: index 0 selects the CLI for the gate, index 1 the proxy for the build.
  assert.match(
    workflowViolations("ci.yml", step(names, "index=0", indexedGate, "index=1", indexedBuild)).join(
      "\n",
    ),
    /\$index changes at line 9, between the gate and the build/,
  );
  assert.deepEqual(
    workflowViolations("ci.yml", step(names, "index=0", indexedGate, indexedBuild)),
    [],
    "a stable index",
  );
  const shaped = (expansion: string, ...between: string[]) => {
    const build = `cargo build --locked -p "${expansion}"`;
    return step(
      names,
      "index=0",
      "idx=0",
      "ref=names",
      `${gate} native-tls -- ${build}`,
      ...between,
      build,
    );
  };
  const rejected: [string, string, RegExp][] = [
    [
      "arithmetic subscript",
      shaped("${names[index + 1]}", "index=1"),
      /\$index changes at line 11/,
    ],
    ["$idx subscript", shaped("${names[$idx]}", "idx=1"), /\$idx changes at line 11/],
    ["${idx} subscript", shaped("${names[${idx}]}", "idx=1"), /\$idx changes at line 11/],
    ["nested subscript", shaped("${names[other[idx]]}", "idx=1"), /\$idx changes at line 11/],
    ["slice offset", shaped("${names[@]:index:1}", "index=1"), /\$index changes at line 11/],
    ["arithmetic expansion", shaped("pkg-$((index))", "index=1"), /\$index changes at line 11/],
    ["legacy arithmetic", shaped("pkg-$[index]", "index=1"), /\$index changes at line 11/],
    [
      "let changes the index",
      shaped("${names[index]}", "let index=1"),
      /every variable changes at line 11/,
    ],
    [
      "(( )) changes the index",
      shaped("${names[index]}", "((index++))"),
      /every variable changes at line 11/,
    ],
    ["indirect expansion", shaped("${!ref}"), /inputs cannot be bounded/],
    [
      "indirect expansion, target changed",
      shaped("${!ref}", "names=(x)"),
      /inputs cannot be bounded/,
    ],
    ["assigning expansion", shaped("${pkg:=codex-router-cli}"), /inputs cannot be bounded/],
    ["arithmetic that assigns", shaped("pkg-$((index++))"), /inputs cannot be bounded/],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
  const stable: [string, string][] = [
    ["stable arithmetic subscript", "${names[index + 1]}"],
    ["stable arithmetic expansion", "pkg-$((index))"],
    ["whole array", "${names[@]}"],
  ];
  for (const [name, expansion] of stable)
    assert.deepEqual(workflowViolations("ci.yml", shaped(expansion)), [], name);
});

test("every arithmetic operator that assigns makes the argv unbounded; comparisons and shifts do not (RC3)", () => {
  const names = "names=(unused unused codex-router-cli unused codex-router-proxy)";
  const gated = (build: string) => step(names, "index=1", `${gate} native-tls -- ${build}`, build);
  const subscripted = (expression: string) => `cargo build --locked -p "\${names[${expression}]}"`;
  const arithmetic = (expression: string) => `cargo build --locked -p "pkg-$((${expression}))"`;
  // A space after the colon keeps `++i` / `--i` a slice offset; `:+` / `:-` are other operators.
  const sliced = (expression: string) => `cargo build --locked -p "\${names[@]: ${expression}:1}"`;
  // The Verifier's RC3 probe: index 1 → 2 (CLI) for the gate, 2 → 4 (proxy) for the build.
  assert.match(
    workflowViolations("ci.yml", gated(subscripted("index <<= 1"))).join("\n"),
    /inputs cannot be bounded/,
  );
  const assigning = [
    "index = 1",
    "index += 1",
    "index -= 1",
    "index *= 2",
    "index /= 1",
    "index %= 3",
    "index <<= 1",
    "index >>= 1",
    "index &= 1",
    "index ^= 1",
    "index |= 1",
    "index++",
    "index--",
    "++index",
    "--index",
  ];
  for (const expression of assigning)
    for (const build of [subscripted(expression), arithmetic(expression), sliced(expression)])
      assert.match(
        workflowViolations("ci.yml", gated(build)).join("\n"),
        /inputs cannot be bounded/,
        build,
      );
  const reading = [
    "index << 1",
    "index >> 1",
    "index == 1",
    "index != 0",
    "index <= 1",
    "index >= 1",
    "index < 2",
    "index > 0",
    "index + 1",
    "index - 1",
    "index * 2",
    "index / 1",
    "index % 3",
    "index & 1",
    "index | 1",
    "index ^ 1",
    "index > 1 ? 2 : 4",
  ];
  for (const expression of reading)
    for (const build of [subscripted(expression), arithmetic(expression)])
      assert.deepEqual(workflowViolations("ci.yml", gated(build)), [], build);
});

test("a gate approves nothing where errexit is off around it (RC2)", () => {
  const body = ["go() {", cliGate, cliBuild, "}"];
  // The Verifier's RC2 probe: `if go` turns errexit off for the whole function body.
  assert.match(
    workflowViolations("ci.yml", step("set -e", ...body, "if go; then", ":", "fi")).join("\n"),
    /it runs in function go, which is called as a condition/,
  );
  assert.deepEqual(
    workflowViolations("ci.yml", step("set -e", ...body, "go")),
    [],
    "called unconditionally",
  );
  const rejected: [string, string, RegExp][] = [
    ["go || true", step(...body, "go || true"), /function go/],
    ["go && true", step(...body, "go && true"), /function go/],
    ["! go", step(...body, "! go"), /function go/],
    ["while go", step(...body, "while go; do break; done"), /function go/],
    [
      "transitive through outer",
      step("inner() {", cliGate, cliBuild, "}", "outer() {", "inner", "}", "if outer; then :; fi"),
      /function inner/,
    ],
    ["dynamic call in a condition", step(...body, 'if "$fn"; then :; fi'), /function go/],
    ["eval in a condition", step(...body, "if eval go; then :; fi"), /function go/],
    [
      "brace group || true",
      step(`{ ${cliGate}; ${cliBuild}; } || true`),
      /brace block that is negated or followed by \|\| or &&/,
    ],
    [
      "subshell && true",
      step(`( ${cliGate}; ${cliBuild} ) && true`),
      /subshell block that is negated or followed by \|\| or &&/,
    ],
    ["negated brace group", step(`! { ${cliGate}; ${cliBuild}; }`), /brace block that is negated/],
    ["negated subshell", step(`! ( ${cliGate}; ${cliBuild} )`), /subshell block that is negated/],
    [
      "if compound || true",
      step("if true; then", cliGate, cliBuild, "else", ":", "fi || true"),
      /if block that is negated or followed by \|\| or &&/,
    ],
    [
      "loop || true",
      step("for x in a; do", cliGate, cliBuild, "done || true"),
      /loop block that is negated or followed by \|\| or &&/,
    ],
    ["function called from a suppressed group", step(...body, "{ go; } || true"), /function go/],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
  const accepted: [string, string][] = [
    ["brace group with a redirection", step(cliGate, "{", cliBuild, "} >> log")],
    ["brace group run plainly", step(`{ ${cliGate}; ${cliBuild}; }`)],
    ["same subshell", step("(", cliGate, cliBuild, ")")],
    [
      "a condition that calls an unrelated function",
      step(...body, "check() { true; }", "if check; then :; fi", "go"),
    ],
    ["true && go runs go last", step(...body, "true && go")],
  ];
  for (const [name, workflow] of accepted)
    assert.deepEqual(workflowViolations("ci.yml", workflow), [], name);
});

test("a gate stops approving once the working directory can change before the build (DR1)", () => {
  const probeBuild = "cargo build --locked -p tls-cwd-probe";
  const probeGate = `${gate} native-tls -- ${probeBuild}`;
  // The Reviewer's DR1 probe: the gate checks directory A, Cargo builds the same argv in B.
  assert.match(
    workflowViolations("ci.yml", step(probeGate, "cd ../b", probeBuild)).join("\n"),
    /the working directory can change at line 7 \(cd\), between the gate and the build/,
  );
  const rejected: [string, string, RegExp][] = [
    ["pushd", step(probeGate, "pushd ../b", probeBuild), /line 7 \(pushd\)/],
    ["popd", step(probeGate, "popd", probeBuild), /line 7 \(popd\)/],
    ["builtin cd", step(probeGate, "builtin cd ../b", probeBuild), /line 7 \(cd\)/],
    ["eval with a literal argv", step(probeGate, 'eval "$x"', probeBuild), /line 7 \(eval\)/],
    [
      "source with a literal argv",
      step(probeGate, "source helper.sh", probeBuild),
      /line 7 \(source\)/,
    ],
    [". with a literal argv", step(probeGate, ". helper.sh", probeBuild), /line 7 \(\.\)/],
    [
      "cd in a loop the build repeats in",
      step(probeGate, "for x in a b; do", probeBuild, "cd ../b", "done"),
      /line 9 \(cd\)/,
    ],
    ["helper function", step("hop() { cd ../b; }", probeGate, "hop", probeBuild), /line 8 \(hop\)/],
    [
      "transitive helper",
      step("hop() { cd ../b; }", "outer() { hop; }", probeGate, "outer", probeBuild),
      /line 9 \(outer\)/,
    ],
    [
      "dynamic call while a changer is defined",
      step("hop() { cd ../b; }", probeGate, '"$step"', probeBuild),
      /line 8 \(\$step\)/,
    ],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(workflowViolations("ci.yml", workflow).join("\n"), expected, name);
  const accepted: [string, string][] = [
    ["cd before the gate", step("cd ../a", probeGate, probeBuild)],
    ["no change", step(probeGate, probeBuild)],
    ["cd after the build", step(probeGate, probeBuild, "cd ../b")],
    ["cd in a subshell", step(probeGate, "( cd ../b && echo ok )", probeBuild)],
    ["cd in a substitution", step(probeGate, 'here="$(cd ../b && pwd)"', probeBuild)],
    ["helper defined, not called", step(probeGate, "hop() { cd ../b; }", probeBuild)],
    [
      "helper changing only a subshell",
      step("hop() { ( cd ../b ); }", probeGate, "hop", probeBuild),
    ],
  ];
  for (const [name, workflow] of accepted)
    assert.deepEqual(workflowViolations("ci.yml", workflow), [], name);
});

test("a directory change or build behind an execution prefix is still seen (DR4)", () => {
  const probeBuild = "cargo build --locked -p tls-cwd-probe";
  const probeGate = `${gate} native-tls -- ${probeBuild}`;
  const scanned = (workflow: string) => workflowViolations("ci.yml", workflow).join("\n");
  // The Reviewer's three DR4 probes.
  for (const between of ["command -p cd ../b", "command -- cd ../b", "builtin -- cd ../b"])
    assert.match(
      scanned(step(probeGate, between, probeBuild)),
      /the working directory can change at line 7 \(cd\), between the gate and the build/,
      between,
    );
  const rejected: [string, string, RegExp][] = [
    ["command -p --", step(probeGate, "command -p -- cd ../b", probeBuild), /line 7 \(cd\)/],
    [
      "command then builtin",
      step(probeGate, "command -- builtin -- cd ../b", probeBuild),
      /line 7 \(cd\)/,
    ],
    ["command -p pushd", step(probeGate, "command -p pushd ../b", probeBuild), /line 7 \(pushd\)/],
    ["builtin -- popd", step(probeGate, "builtin -- popd", probeBuild), /line 7 \(popd\)/],
    ["command -- eval", step(probeGate, 'command -- eval "$x"', probeBuild), /line 7 \(eval\)/],
    [
      "unsupported command option",
      step(probeGate, "command -x cd ../b", probeBuild),
      /line 7 \(command\)/,
    ],
    [
      "unsupported builtin option",
      step(probeGate, "builtin -x cd ../b", probeBuild),
      /line 7 \(builtin\)/,
    ],
    [
      "prefixed cd in a helper",
      step("hop() { command -p cd ../b; }", probeGate, "hop", probeBuild),
      /line 8 \(hop\)/,
    ],
    [
      "prefixed cd in a loop the build repeats in",
      step(probeGate, "for x in a b; do", probeBuild, "builtin -- cd ../b", "done"),
      /line 9 \(cd\)/,
    ],
    [
      "prefixed build without a gate",
      step("command -p cargo build --locked -p x"),
      /missing gate before graph-build command -p cargo build --locked -p x/,
    ],
    [
      "env-prefixed build without a gate",
      step("env FOO=1 cargo build --locked -p x"),
      /missing gate before graph-build env FOO=1 cargo build --locked -p x/,
    ],
    [
      "env -C build cannot borrow a plain gate",
      step(probeGate, `env -C ../b ${probeBuild}`),
      /mismatched gate: no earlier gate has the argv env -C \.\.\/b cargo build/,
    ],
    [
      "build behind an unsupported prefix option",
      step("command -x cargo build -p x"),
      /execution prefix cannot be followed \(unsupported command option -x\)/,
    ],
  ];
  for (const [name, workflow, expected] of rejected)
    assert.match(scanned(workflow), expected, name);
  for (const between of ["command -v cd", "command -V cd", "command -pv cd"])
    assert.deepEqual(
      workflowViolations("ci.yml", step(probeGate, between, probeBuild)),
      [],
      between,
    );
  assert.deepEqual(workflowViolations("ci.yml", step("command -v cargo")), [], "command -v cargo");
});

test("a workflow command behind a prefix that cannot be followed fails closed (DR6)", () => {
  const scanned = (line: string) => workflowViolations("ci.yml", step(line)).join("\n");
  // The Reviewer's two DR6 probes: the whole build is one split-string word.
  const rejected: [string, RegExp][] = [
    [
      "env -S 'cargo build --locked -p x'",
      /ci\.yml:6: execution prefix cannot be followed \(unsupported env option -S\): env -S 'cargo build --locked -p x'/,
    ],
    [
      "env --split-string='cargo build --locked -p x'",
      /ci\.yml:6: execution prefix cannot be followed \(unsupported env option --split-string=/,
    ],
    [
      "env --split-string 'cargo build --locked -p x'",
      /execution prefix cannot be followed \(unsupported env option --split-string\)/,
    ],
    // No word spells a build tool: an unsupported option still fails closed.
    ["command -x echo ok", /execution prefix cannot be followed \(unsupported command option -x\)/],
    // `exec` stays a command word, so its own options are checked.
    [
      "exec -x cargo build -p x",
      /execution prefix cannot be followed \(unsupported exec option -x\)/,
    ],
  ];
  for (const [line, expected] of rejected) assert.match(scanned(line), expected, line);
  const accepted: string[][] = [
    ["env FOO=1 cargo metadata --no-deps"],
    ["command -v cargo"],
    ["command -V cargo"],
    ["command -pv cargo"],
    // release.yml:149.
    ['exec "$@"'],
    // release.yml:263: the lexer splits `[[ … || … ]]`, so its second half starts with `-z`.
    ['if [[ -z "${A}" || -z "${B}" ]]; then', "  exit 1", "fi"],
  ];
  for (const lines of accepted)
    assert.deepEqual(workflowViolations("ci.yml", step(...lines)), [], lines.join("\n"));
});

test("a build behind time prefixes, negation and assignments is discovered (DR7, DR8)", () => {
  const scanned = (...lines: string[]) => workflowViolations("ci.yml", step(...lines)).join("\n");
  const typeScript = (script: string) =>
    typeScriptViolations(
      "verification/tooling/example.ts",
      `import { execSync } from "node:child_process";\nexecSync("${script}");`,
    ).join("\n");
  const build = "cargo build --locked -p x";
  // The Reviewer's DR7 and DR8 probes, each an ungated build, as a workflow step and as a
  // literal execSync string.
  const prefixes = ["time !", "time -p !", "time -- !", "! time", "time time !"];
  prefixes.push(
    "time -p time !",
    "time -p time -- !",
    "time ! time !",
    "time FOO=1",
    "time ! FOO=1",
  );
  const probes = prefixes.map((prefix) => `${prefix} ${build}`);
  probes.push(`time ! ${build} || true`, `time time ! ${build} || true`);
  for (const line of probes) {
    assert.match(
      scanned(line),
      /ci\.yml:6: missing gate before graph-build time .*cargo build --locked -p x/,
      line,
    );
    assert.match(
      typeScript(line),
      /example.ts:2: execSync runs graph-build `cargo build --locked` through a shell/,
      line,
    );
  }
  // An unknown time option before `!` is not a pipeline negation, so it fails closed.
  for (const line of [`time -x ! ${build}`, `time -x time ! ${build}`])
    assert.match(
      scanned(line),
      /execution prefix cannot be followed \(unsupported time option -x\)/,
      line,
    );
  // A (stacked) `time !` negates the call: errexit is off in the function and the subshell.
  const body = ["go() {", cliGate, cliBuild, "}"];
  for (const call of ["time ! go", "time time ! go", "time ! time ! go"])
    assert.match(
      scanned(...body, call),
      /it runs in function go, which is called as a condition, negated/,
      call,
    );
  for (const prefix of ["time !", "time time !"])
    assert.match(
      scanned(`${prefix} ( ${cliGate}; ${cliBuild} )`),
      /it runs in a subshell block that is negated or followed by \|\| or &&/,
      prefix,
    );
  for (const call of ["time go", "time time go"])
    assert.equal(scanned("set -e", ...body, call), "", call);
  const metadata = "cargo metadata --no-deps";
  const readOnlyPrefixes = ["time !", "time -p !", "time", "!", "time time !"];
  readOnlyPrefixes.push("time -p time -- !", "time ! FOO=1");
  for (const line of readOnlyPrefixes.map((prefix) => `${prefix} ${metadata}`)) {
    assert.equal(scanned(line), "", line);
    assert.equal(typeScript(line), "", line);
  }
});

test("every command in a literal exec shell string is classified (DR2)", () => {
  const source = (call: string) => `import { exec, execSync } from "node:child_process";\n${call};`;
  const scanned = (call: string) =>
    typeScriptViolations("verification/tooling/example.ts", source(call)).join("\n");
  // The Reviewer's two DR2 probes.
  for (const call of [
    'execSync("cargo metadata --no-deps; cargo build --locked -p codex-router-cli")',
    'execSync("cd . && cargo build --locked -p codex-router-cli")',
  ])
    assert.match(
      scanned(call),
      /example.ts:2: execSync runs graph-build `cargo build --locked` through a shell/,
      call,
    );
  const rejected: [string, RegExp][] = [
    ['execSync("echo ok | cargo build -p x")', /execSync runs graph-build `cargo build -p`/],
    ['execSync("false || cargo build -p x")', /execSync runs graph-build `cargo build -p`/],
    ['execSync("echo $(cargo build -p x)")', /execSync runs graph-build `cargo build -p`/],
    ['execSync("echo `cargo build -p x`")', /execSync runs graph-build `cargo build -p`/],
    ['execSync("FOO=1 /usr/bin/cargo build -p x")', /execSync runs graph-build `cargo build -p`/],
    ["execSync(\"bash -c 'cargo build -p x'\")", /execSync runs graph-build `cargo build -p`/],
    ['execSync("sh -c \\"cd . && cargo check\\"")', /execSync runs graph-build `cargo check`/],
    ['execSync("eval $cmd")', /execSync runs eval through a shell/],
    ['exec("cd . && cargo test -p x")', /exec runs graph-build `cargo test -p`/],
    ['execSync("echo $(cargo build")', /execSync runs a shell string that cannot be lexed/],
  ];
  for (const [call, expected] of rejected) assert.match(scanned(call), expected, call);
  for (const call of [
    'execSync("cargo metadata --no-deps")',
    'execSync("cd . && git status")',
    'execSync("echo ok; ls -la | wc -l")',
  ])
    assert.equal(scanned(call), "", call);
});

test("a literal is decoded as ECMAScript evaluates it before its shell string is lexed (VR1)", () => {
  // Each source literal (as it appears in the scanned TypeScript) and the string it evaluates to.
  const decoded: [string, string][] = [
    ['"a\\nb"', "a\nb"],
    ['"a\\r\\nb"', "a\r\nb"],
    ['"a\\tb\\bc\\fd\\ve\\0f"', "a\tb\bc\fd\ve\0f"],
    ['"\\x3b\\x26\\x0a"', ";&\n"],
    ['"\\u003b\\u000a"', ";\n"],
    ['"\\u{3b}\\u{a}\\u{1F600}"', ";\n\u{1F600}"],
    ['"a\\\nb"', "ab"],
    ['"a\\\r\nb"', "ab"],
    ['"a\\\rb"', "ab"],
    ['"a\\\u2028b\\\u2029c"', "abc"],
    ['"\\\\ \\" \\\' \\` \\$ \\q"', "\\ \" ' ` $ q"],
    ['"C:\\\\cargo\\\\bin\\\\cargo.exe"', "C:\\cargo\\bin\\cargo.exe"],
    ["`a\r\nb\rc\nd`", "a\nb\nc\nd"],
  ];
  for (const [literal, value] of decoded)
    assert.deepEqual(
      lexTypeScript(literal).literals.map((entry) => [entry.value, entry.undecodable]),
      [[value, false]],
      literal,
    );
  for (const literal of [
    '"\\101"',
    '"\\1"',
    '"\\08"',
    '"\\8"',
    '"\\xZ1"',
    '"\\u12"',
    '"\\u{110000}"',
    '"\\u{zz}"',
  ])
    assert.equal(lexTypeScript(literal).literals[0]?.undecodable, true, literal);

  const source = (call: string) => `import { exec, execSync } from "node:child_process";\n${call};`;
  const scanned = (call: string) =>
    typeScriptViolations("verification/tooling/example.ts", source(call)).join("\n");
  // The Verifier's VR1 probe: an escaped newline, not the letter n, ends the metadata command.
  assert.match(
    scanned('execSync("cargo metadata --no-deps\\ncargo build --locked -p codex-router-cli")'),
    /example.ts:2: execSync runs graph-build `cargo build --locked` through a shell/,
  );
  const build = /execSync runs graph-build `cargo build -p` through a shell/;
  const rejected: [string, RegExp][] = [
    ['execSync("cargo metadata --no-deps\\r\\ncargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\x0acargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\x3b cargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\u000acargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\u003b cargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\u{a}cargo build -p x")', build],
    ['execSync("cargo metadata --no-deps\\u{3b} cargo build -p x")', build],
    ['execSync("cd\\t.\\t&&\\tcargo\\tbuild\\t-p\\tx")', build],
    // A JavaScript line continuation: the string holds no newline.
    ['execSync("cd . && \\\ncargo build -p x")', build],
    // A shell line continuation: the string holds a backslash and a newline.
    ['execSync("cargo \\\\\\nbuild -p x")', build],
    ["execSync(`cargo metadata --no-deps\ncargo build -p x`)", build],
    ["execSync(`cargo metadata --no-deps\r\ncargo build -p x`)", build],
    ['execSync("echo \\101 && cargo build -p x")', /legacy octal or malformed escape/],
    ['execSync("echo \\xZZ")', /legacy octal or malformed escape/],
  ];
  for (const [call, expected] of rejected) assert.match(scanned(call), expected, call);
  for (const call of [
    'execSync("cargo metadata --no-deps\\ngit status")',
    'execSync("echo ok\\x3b git status")',
    'execSync("echo ok\\u000a git status")',
  ])
    assert.equal(scanned(call), "", call);
});

test("a build behind an execution prefix in a literal exec string is classified (DR5)", () => {
  const source = (call: string) => `import { exec, execSync } from "node:child_process";\n${call};`;
  const scanned = (call: string) =>
    typeScriptViolations("verification/tooling/example.ts", source(call)).join("\n");
  const locked = /example.ts:2: execSync runs graph-build `cargo build --locked` through a shell/;
  // The Reviewer's three DR5 probes.
  for (const call of [
    'execSync("command cargo build --locked -p x")',
    'execSync("command -p cargo build --locked -p x")',
    'execSync("command -- cargo build --locked -p x")',
  ])
    assert.match(scanned(call), locked, call);
  const unfollowable = /execSync runs a command behind a prefix that cannot be followed/;
  const rejected: [string, RegExp][] = [
    ['execSync("command -p -- cargo build --locked -p x")', locked],
    ['execSync("env FOO=1 cargo build --locked -p x")', locked],
    ['execSync("env -i cargo build --locked -p x")', locked],
    ['execSync("/usr/bin/env -u HOME -C . cargo build --locked -p x")', locked],
    ['execSync("nohup cargo build --locked -p x")', locked],
    ['execSync("exec -- cargo build --locked -p x")', locked],
    ['execSync("time -p cargo build --locked -p x")', locked],
    ['execSync("exec -x cargo build -p x")', unfollowable],
    ['execSync("nice -n 5 time -p cargo build --locked -p x")', locked],
    [
      "execSync(\"command -p bash -c 'cargo build -p x'\")",
      /execSync runs graph-build `cargo build -p` through a shell/,
    ],
    ['execSync("command -x cargo build -p x")', unfollowable],
    ["execSync(\"env -S 'cargo build -p x'\")", unfollowable],
    ['execSync("env -u")', unfollowable],
    ['exec("command -p cargo test -p x")', /exec runs graph-build `cargo test -p`/],
  ];
  for (const [call, expected] of rejected) assert.match(scanned(call), expected, call);
  for (const call of [
    'execSync("command cargo metadata --no-deps")',
    'execSync("command -v cargo")',
    'execSync("command -V cargo")',
    'execSync("command -pv cargo")',
    'execSync("env FOO=1 cargo metadata --no-deps")',
  ])
    assert.equal(scanned(call), "", call);
});

test("an absolute, Windows or cargo-subcommand executable is still a call site (O4)", () => {
  const spawned = (executable: string, args: string) =>
    `import { spawnSync } from "node:child_process";\nspawnSync("${executable}", ${args});`;
  // The Verifier's O4 probe.
  assert.match(
    typeScriptViolations(
      "verification/tooling/example.ts",
      spawned("/usr/bin/cargo", '["build", "-p", "codex-router-cli"]'),
    ).join(),
    /example.ts:2: graph-build `cargo build -p` in a file that spawns processes directly/,
  );
  const rejected: [string, string, RegExp][] = [
    [
      "absolute worker-build",
      spawned("/usr/local/bin/worker-build", '["crates/w", "--", "--locked"]'),
      /graph-build `worker-build crates\/w --`/,
    ],
    [
      "Windows cargo.exe",
      spawned("C:\\\\cargo\\\\bin\\\\cargo.exe", '["check"]'),
      /graph-build `cargo check`/,
    ],
    [
      "cargo subcommand executable",
      spawned("/opt/homebrew/bin/cargo-gc", '["gc", "build"]'),
      /unclassifiable cargo-gc call site/,
    ],
    [
      "array argv with a path",
      'run(["/usr/bin/cargo", "frobnicate"]);',
      /unclassifiable cargo call site \(unknown cargo verb frobnicate\)/,
    ],
    [
      "aliased namespace exec of a shell string",
      'import * as cp from "node:child_process";\ncp.execSync("/usr/bin/cargo build -p x");',
      /example.ts:2: execSync runs graph-build `cargo build -p` through a shell/,
    ],
    [
      "aliased named exec",
      'import { execSync as sh } from "child_process";\nsh("cargo frobnicate");',
      /execSync runs unclassified `cargo frobnicate` through a shell/,
    ],
  ];
  for (const [name, source, expected] of rejected)
    assert.match(
      typeScriptViolations("verification/tooling/example.ts", source).join("\n"),
      expected,
      name,
    );
  const gatedAbsolute = `import { spawnSync } from "node:child_process";
runGatedBuild({ command: ["/usr/bin/cargo", "build", "-p", "x"] }, "native-tls", ({ command }) =>
  spawnSync(command[0] ?? "", command.slice(1)));
runGatedBuild({ command: ["/usr/local/bin/worker-build", "crates/w", "--", "--locked"] }, "worker-none", ({ command }) =>
  spawnSync(command[0] ?? "", command.slice(1)));`;
  assert.deepEqual(
    typeScriptViolations("verification/tooling/example.ts", gatedAbsolute),
    [],
    "gated absolute paths",
  );
  assert.deepEqual(
    typeScriptViolations(
      "verification/tooling/example.ts",
      'import { join } from "node:path";\nimport { spawnSync } from "node:child_process";\nconst binary = join(root, "bin/cargo-nextest");\nspawnSync("git", ["status"]);',
    ),
    [],
    "a path handed to join is not an argv",
  );
});

const gatedHelper = `import { spawnSync } from "node:child_process";
import { runGatedBuild } from "./assert-tls-provider-graph.ts";
runGatedBuild({ command: ["cargo", "build", "-p", "x"] }, "native-tls", ({ command }) =>
  spawnSync(command[0] ?? "", command.slice(1)));`;

test("a TypeScript build site passes only inside the gate or through a CommandRunner (F8)", () => {
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", gatedHelper), []);
  const runnerOnly = `export const build = ["cargo", "nextest", "run", "-p", "x"];\nexport function go(runner) { return runner(build, {}); }`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", runnerOnly), []);
  const boundConst = `import { spawnSync } from "node:child_process";\nconst build = ["cargo", "clippy", "-p", "x"];\nrunGatedBuild({ command: build }, "native-no-ring", ({ command }) => spawnSync(command[0], command.slice(1)));`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", boundConst), []);
  const readOnly = `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["metadata", "--no-deps"]);\nconst same = name === "cargo";`;
  assert.deepEqual(typeScriptViolations("verification/tooling/helper.ts", readOnly), []);
  const cases: [string, string, RegExp][] = [
    [
      "missing",
      `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["build", "-p", "x"]);`,
      /helper.ts:2: graph-build `cargo build -p` in a file that spawns processes directly/,
    ],
    [
      "late",
      `import { spawnSync } from "node:child_process";\nspawnSync("cargo", ["build", "-p", "x"]);\n${gatedHelper.split("\n").slice(1).join("\n")}`,
      /helper.ts:2: graph-build/,
    ],
    [
      "ignored",
      `import { spawnSync } from "node:child_process";\ntry { runGatedBuild({ command: ["cargo", "build"] }, "native-tls", () => 0); } catch {}\nspawnSync("worker-build", ["crates/w", "--", "--locked"]);`,
      /helper.ts:3: graph-build `worker-build crates\/w --`/,
    ],
    [
      "bound const used outside the gate",
      `import { spawnSync } from "node:child_process";\nconst build = ["cargo", "build", "-p", "x"];\nrunGatedBuild({ command: build }, "native-tls", () => 0);\nspawnSync(build[0], build.slice(1));`,
      /helper.ts:2: graph-build/,
    ],
    [
      "unclassifiable",
      `const args = ["build"];\nrun(["cargo", ...args]);`,
      /unclassifiable cargo call site/,
    ],
    [
      "unknown verb",
      `run(["cargo", "frobnicate"]);`,
      /unclassifiable cargo call site \(unknown cargo verb frobnicate\)/,
    ],
    [
      "ungated import",
      `import { runUngatedProcess } from "./ungated-process.ts";`,
      /imports ungated-process.ts/,
    ],
    [
      "ungated runProcess",
      "export const runProcess: CommandRunner = runUngatedProcess;",
      /runProcess no longer passes through gatedRunner/,
    ],
  ];
  for (const [name, source, expected] of cases) {
    const file =
      name === "ungated runProcess"
        ? "verification/tooling/process-command.ts"
        : "verification/tooling/helper.ts";
    assert.match(typeScriptViolations(file, source).join("\n"), expected, name);
  }
});
