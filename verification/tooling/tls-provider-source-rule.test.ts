import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import {
  installDefaultRuleViolations,
  isTestOnlyAttribute,
  negativeControl,
  ownerModule,
  walkModuleTree,
  type WorkspaceTarget,
} from "./tls-provider-source-rule.ts";

const install = "rustls::crypto::aws_lc_rs::default_provider().install_default().ok();";

function workspace(files: Record<string, string>): string {
  const root = mkdtempSync(join(tmpdir(), "tls-source-rule-"));
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  }
  return root;
}

function walked(root: string, entry: string, mode: "production" | "test" = "production") {
  const walk = walkModuleTree(join(root, entry), mode);
  return {
    files: walk.files.map((file) => file.slice(root.length + 1)).sort(),
    installs: walk.installSites.map((site) => `${site.file.slice(root.length + 1)}:${site.line}`),
  };
}

test("crate roots, flat files and mod.rs resolve as Cargo resolves them (F5)", () => {
  const root = workspace({
    "src/lib.rs": "mod flat;\nmod nested;\n",
    "src/flat.rs": "mod child;\n",
    "src/flat/child.rs": install,
    "src/nested/mod.rs": "pub mod inner;\n",
    "src/nested/inner.rs": "fn ok() {}\n",
    "src/main.rs": "mod flat;\n",
  });
  try {
    assert.deepEqual(walked(root, "src/lib.rs"), {
      files: [
        "src/flat.rs",
        "src/flat/child.rs",
        "src/lib.rs",
        "src/nested/inner.rs",
        "src/nested/mod.rs",
      ],
      installs: ["src/flat/child.rs:1"],
    });
    assert.deepEqual(walked(root, "src/main.rs").installs, ["src/flat/child.rs:1"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("nested inline modules, #[path] and include! are followed (F5)", () => {
  const root = workspace({
    "src/lib.rs": [
      "mod outer {",
      "    pub mod middle {",
      "        mod deepest;",
      '        #[path = "relocated.rs"]',
      "        mod moved;",
      "    }",
      "}",
      '#[path = "elsewhere/aliased.rs"]',
      "mod aliased;",
      'include!("generated.rs");',
    ].join("\n"),
    "src/outer/middle/deepest.rs": install,
    "src/outer/middle/relocated.rs": install,
    "src/elsewhere/aliased.rs": "mod beside;\n",
    "src/elsewhere/beside.rs": install,
    "src/generated.rs": install,
  });
  try {
    assert.deepEqual(walked(root, "src/lib.rs").installs.sort(), [
      "src/elsewhere/beside.rs:1",
      "src/generated.rs:1",
      "src/outer/middle/deepest.rs:1",
      "src/outer/middle/relocated.rs:1",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("only test-only cfg items are skipped; feature-gated and later production code is scanned (F5)", () => {
  const root = workspace({
    "src/lib.rs": [
      "#[cfg(test)]",
      "mod tests {",
      `    fn a() { ${install} }`,
      "}",
      '#[cfg(feature = "test-support")]',
      "mod support;",
      "#[cfg(all(test, unix))]",
      "mod unix_tests;",
      '#[cfg(any(test, feature = "x"))]',
      "mod either;",
      "#[cfg(test)]",
      "use std::{fmt, io};",
      `pub fn after_the_test_module() { ${install} }`,
      "// install_default in a comment is not a call",
      'const TEXT: &str = "install_default";',
    ].join("\n"),
    "src/support.rs": install,
    "src/unix_tests.rs": install,
    "src/either.rs": install,
  });
  try {
    assert.deepEqual(walked(root, "src/lib.rs").installs.sort(), [
      "src/either.rs:1",
      "src/lib.rs:13",
      "src/support.rs:1",
    ]);
    assert.deepEqual(walked(root, "src/lib.rs", "test").installs.sort(), [
      "src/either.rs:1",
      "src/lib.rs:13",
      "src/lib.rs:3",
      "src/support.rs:1",
      "src/unix_tests.rs:1",
    ]);
    assert.equal(isTestOnlyAttribute("#[cfg(test)]"), true);
    assert.equal(isTestOnlyAttribute("#[cfg(all(unix, test))]"), true);
    assert.equal(isTestOnlyAttribute("#[cfg(not(test))]"), false);
    assert.equal(isTestOnlyAttribute('#[cfg(any(test, feature = "x"))]'), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a declared module that cannot be found fails rather than shrinking the source set", () => {
  const root = workspace({ "src/lib.rs": "mod missing;\n" });
  try {
    assert.throws(() => walkModuleTree(join(root, "src/lib.rs"), "production"), /cannot be closed/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const ownerTargets = (root: string): WorkspaceTarget[] => [
  {
    packageName: "switchboard-outbound-tls",
    targetName: "switchboard_outbound_tls",
    kinds: ["lib"],
    rootFile: join(root, "crates/switchboard-outbound-tls/src/lib.rs"),
  },
  {
    packageName: "switchboard-outbound-tls",
    targetName: "integration",
    kinds: ["test"],
    rootFile: join(root, "crates/switchboard-outbound-tls/tests/integration/main.rs"),
  },
  {
    packageName: "app",
    targetName: "app",
    kinds: ["bin"],
    rootFile: join(root, "crates/app/src/main.rs"),
  },
];

function ruleWorkspace(overrides: Record<string, string> = {}): string {
  return workspace({
    "crates/switchboard-outbound-tls/src/lib.rs": "mod outbound_tls_provider;\n",
    [ownerModule]: `pub fn install() { ${install} }\n`,
    "crates/switchboard-outbound-tls/tests/integration/main.rs":
      "mod foreign_provider_preinstalled;\n",
    [negativeControl]: `#[test] fn conflict() { ${install} }\n`,
    "crates/app/src/main.rs": "fn main() {}\n",
    ...overrides,
  });
}

test("the rule holds for the owner and its integration-only negative control", () => {
  const root = ruleWorkspace();
  try {
    assert.deepEqual(installDefaultRuleViolations(root, ownerTargets(root)), []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("any production install_default outside the owner fails the rule", () => {
  const root = ruleWorkspace({
    "crates/app/src/main.rs": `mod rogue;\nfn main() {}\n`,
    "crates/app/src/rogue.rs": install,
  });
  try {
    assert.match(
      installDefaultRuleViolations(root, ownerTargets(root)).join(),
      /production install_default at crates\/app\/src\/rogue.rs:1/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("production reachability of the negative control fails whatever its name (F6)", () => {
  const root = ruleWorkspace({
    "crates/switchboard-outbound-tls/src/lib.rs":
      'mod outbound_tls_provider;\n#[cfg(feature = "x")]\n#[path = "../tests/integration/foreign_provider_preinstalled.rs"]\nmod innocent_name;\n',
  });
  try {
    const violations = installDefaultRuleViolations(root, ownerTargets(root)).join("\n");
    assert.match(
      violations,
      /switchboard_outbound_tls targets? compiles the negative control|compiles the negative control/,
    );
    assert.match(
      violations,
      /production install_default at crates\/switchboard-outbound-tls\/tests\/integration\/foreign_provider_preinstalled.rs/,
    );
    assert.match(violations, /reachable only from switchboard-outbound-tls::integration/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an unpinned test installer and a missing owner install both fail", () => {
  const root = ruleWorkspace({
    "crates/app/src/main.rs": `fn main() {}\n#[cfg(test)]\nmod tests { fn t() { ${install} } }\n`,
    [ownerModule]: "pub fn install() {}\n",
  });
  try {
    const violations = installDefaultRuleViolations(root, ownerTargets(root)).join("\n");
    assert.match(
      violations,
      /test install_default at crates\/app\/src\/main.rs:3 is not a pinned negative control/,
    );
    assert.match(violations, /no longer installs the provider in production/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
