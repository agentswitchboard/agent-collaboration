import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { checkLicenseFile, checkLicenseHygiene } from "./check-license-hygiene.ts";

const repoRoot = resolve(import.meta.dirname, "../..");
const template = ".github/PULL_REQUEST_TEMPLATE.md";
const notices = "THIRD_PARTY_NOTICES.md";
const rubric = ".agents/skills/review-codex-router/references/di-and-pq-cryptography.md";
const manifests = [
  "providers/claude-acp/package.json",
  "review/package.json",
  "scripts/one-off/package.json",
  "scripts/verification/tui/package.json",
  "verification/package.json",
];
const deferredLicense = "FSL-1.1-ALv2";

function contents(path: string): string {
  return readFileSync(join(repoRoot, path), "utf8").replaceAll("\r\n", "\n");
}

test("the repository satisfies the license and release guidance checks", () => {
  assert.deepEqual(checkLicenseHygiene(repoRoot), []);
});

test("each required input is checked, while root license files are optional", () => {
  const missing = checkLicenseHygiene(
    join(repoRoot, "verification/tooling/check-license-hygiene.test.ts.missing"),
  );
  const required = ["CLA.md", template, "CONTRIBUTING.md", notices, rubric, ...manifests];
  assert.deepEqual(
    missing.sort(),
    required.map((path) => `${path}: missing repository file`).sort(),
  );
});

const mutations = [
  [
    "CLA.md",
    "Shravan Sunder, doing business as AskLuna",
    "another author",
    "incorrect copyright grant in section 1",
  ],
  [
    "CLA.md",
    "irrevocable copyright license",
    "revocable copyright license",
    "incorrect copyright grant in section 1",
  ],
  [
    "CLA.md",
    " — including the right to sublicense under any license, including proprietary or commercial licenses",
    "",
    "incorrect copyright grant in section 1",
  ],
  [
    "CLA.md",
    "You retain full copyright ownership of your contributions.",
    "",
    "missing retained ownership in section 1",
  ],
  ["CLA.md", "strictly under", "also under", "missing recipient limitation"],
  [
    "CLA.md",
    "**1. License Grant**",
    "**1. License Grant**\n\nand to recipients of software distributed as",
    "broad recipient sublicensing in section 1",
  ],
  [
    "CLA.md",
    "irrevocable patent license",
    "revocable patent license",
    "incorrect patent grant in section 2",
  ],
  [template, "(/CLA.md)", "(CLA.md)", "restore exact CLA assent"],
  [template, "I have read and agree", "I have read", "restore exact CLA assent"],
  [template, "Switchboard Agent Collaboration", "Another project", "restore exact CLA assent"],
  [template, "Keeping it intact", "Keeping it", "restore exact CLA assent"],
  ["CONTRIBUTING.md", "](CLA.md)", "](other.md)", "missing link to CLA.md"],
  [
    "CONTRIBUTING.md",
    "](THIRD_PARTY_NOTICES.md)",
    "](other.md)",
    "missing link to THIRD_PARTY_NOTICES.md",
  ],
] as const;

for (const [path, original, replacement, finding] of mutations) {
  test(`${path} rejects a change to "${original}"`, () => {
    const source = contents(path);
    const changed = source.replace(original, replacement);
    assert.notEqual(changed, source);
    assert.deepEqual(checkLicenseFile(repoRoot, path, changed), [finding]);
  });
}

test("a template without the assent section fails", () => {
  assert.deepEqual(checkLicenseFile(repoRoot, template, "## Summary\n"), [
    "restore exact CLA assent",
  ]);
});

test("the signing rubric rejects the obsolete manifest debt sentence", () => {
  const stale =
    "The Ed25519 and SHA-256 in `switchboard-router-broker`'s `cdhash_manifest.rs` are debt pending ML-DSA-65 replacement.";
  assert.deepEqual(checkLicenseFile(repoRoot, rubric, contents(rubric) + stale), [
    "obsolete manifest signing debt",
  ]);
});

for (const entry of [
  "CometixTUI",
  "sqlx-cloudflare-do",
  "Bundled Zod",
  "Agent Client Protocol (ACP) Schema",
  "Switchboard contract fixtures",
]) {
  test(`notices require a distinct entry for ${entry}`, () => {
    const changed = contents(notices).replace(`## ${entry}`, "## Other");
    assert.deepEqual(checkLicenseFile(repoRoot, notices, changed), [`missing notice for ${entry}`]);
  });
}

for (const path of [
  "crates/absent/file.md",
  "absent.md",
  "../CLA.md",
  "crates/../CLA.md",
  "/CLA.md",
  "CLA.md/missing",
]) {
  test(`notices reject invalid file reference ${path}`, () => {
    const changed = contents(notices) + "`" + path + "`";
    assert.deepEqual(checkLicenseFile(repoRoot, notices, changed), [
      `invalid repository path at line ${changed.split("\n").length}`,
    ]);
  });
}

const privateExamples = [
  ["unix local path", "/Users/example/project"],
  ["linux home path", "/home/example/project"],
  ["windows user path", "C:\\Users\\example\\project"],
  ["local machine hostname", "workstation.local"],
  ["admin url", "https://admin.example.invalid"],
  ["raw uuid", "00000000-0000-0000-0000-000000000000"],
] as const;
for (const [kind, example] of privateExamples) {
  test(`notices reject a ${kind} without echoing it`, () => {
    assert.deepEqual(checkLicenseFile(repoRoot, notices, contents(notices) + example), [
      "private reference",
    ]);
  });
}

for (const path of [
  "CLA.md",
  "CONTRIBUTING.md",
  notices,
  "LICENSE",
  "LICENSE-APACHE",
  "LICENSE-MIT",
]) {
  test(`${path} rejects a premature license stamp`, () => {
    const source = path.startsWith("LICENSE") ? "License text" : contents(path);
    assert.deepEqual(checkLicenseFile(repoRoot, path, source), []);
    assert.deepEqual(checkLicenseFile(repoRoot, path, source + deferredLicense), [
      "premature license stamp",
    ]);
  });
}

for (const path of manifests) {
  const valid = { private: true, author: "Shravan Sunder, doing business as AskLuna" };
  const invalid = [
    ["malformed JSON", "{", "invalid JSON"],
    ["non-object JSON", "null", "expected a package object"],
    ["missing private", JSON.stringify({ author: valid.author }), "expected private: true"],
    ["public package", JSON.stringify({ ...valid, private: false }), "expected private: true"],
    ["string private", JSON.stringify({ ...valid, private: "true" }), "expected private: true"],
    ["wrong author", JSON.stringify({ ...valid, author: "someone else" }), "incorrect author"],
    ["publishConfig", JSON.stringify({ ...valid, publishConfig: null }), "remove publishConfig"],
    [
      "premature license",
      JSON.stringify({ ...valid, license: deferredLicense }),
      "premature license stamp",
    ],
  ] as const;
  for (const [name, source, finding] of invalid) {
    test(`${path} rejects ${name}`, () => {
      assert.deepEqual(checkLicenseFile(repoRoot, path, JSON.stringify(valid)), []);
      assert.deepEqual(checkLicenseFile(repoRoot, path, source), [finding]);
    });
  }
}
