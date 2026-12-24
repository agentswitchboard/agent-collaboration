import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempDisposable } from "node:fs/promises";
import { mkdirSync, writeFileSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  scanTextForStagingLeaks,
  sweepStagingArtifactRoots,
  sweepStagingArtifacts,
  type HygieneFindingCategory,
  type HygieneFinding,
} from "./check-staging-hygiene.ts";

const script = fileURLToPath(new URL("./check-staging-hygiene.ts", import.meta.url));
const privateId = "fixture.private+worker";
const hex = "0000000000000000000000000000cafe";
const samples: readonly [HygieneFindingCategory, string, string, string][] = [
  ["cloudflareToken", "cf-api-token-assignment", "CF_API_TOKEN=", "fixture-api-token"],
  ["bearerOrJwt", "authorization-bearer", "AUTHORIZATION: bearer ", "fixture-bearer"],
  ["bearerOrJwt", "raw-jwt", "", "eyJabcdefgh.abcdefgh.ijklmnop"],
  ["sessionCookie", "cookie-secret-header", "Set-Cookie: __Host-example=", "fixture-cookie"],
  ["vaultOrSigningSecret", "pem-private-key", "", "-----BEGIN FIXTURE PRIVATE KEY-----"],
  ["vaultOrSigningSecret", "vault-kek-env", '{"MCP_VAULT_KEKS":', '{"key":"fixture-ring"}}'],
  ["vaultOrSigningSecret", "capability-token", "", "osv2.test.abcdefgh.ijklmnop"],
  ["vaultOrSigningSecret", "provider-secret-prefix", "", "sk-proj-syntheticfixture"],
  ["vaultOrSigningSecret", "secret-field-value", '{"refresh_token":', '"fixture-refresh"}'],
  ["authenticatorSeed", "otpauth-uri", "otpauth://totp/fixture?secret=", "ABCDEFG2"],
  ["authenticatorSeed", "authenticator-seed-assignment", "TOTP_SECRET=", "fixture-seed"],
  [
    "privateStagingIdentifier",
    "concrete-workers-dev-host",
    "https://",
    "synthetic-stage-fixture.workers.dev",
  ],
  ["privateStagingIdentifier", "concrete-tailnet-host", "", "fixture.machine-test.ts.net"],
  ["privateStagingIdentifier", "cloudflare-account-id-hex", "/accounts/", hex],
  ["privateStagingIdentifier", "declared-private-identifier", "resource=", privateId.toUpperCase()],
  ["localHomePath", "unix-home-path", "", "/Users/fixture-agent/"],
  ["localHomePath", "windows-home-path", "", "C:\\Users\\fixture-agent\\"],
];

function runCli(args: string[], exit: number): string {
  const result = spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  assert.equal(result.status, exit);
  const combined = (result.stdout + result.stderr).toLowerCase();
  for (const [index, arg] of args.entries()) {
    if (args[index - 1] === "--root") assert.ok(!combined.includes(arg.toLowerCase()));
  }
  for (const [, , , value] of samples)
    assert.ok(!combined.includes(value.toLowerCase().replace(/[{}"]/g, "")));
  for (const sensitive of [
    "fixture-ring",
    "fixture-refresh",
    "fixture-agent",
    privateId,
    "fixture-secret",
  ])
    assert.ok(!combined.includes(sensitive));
  return result.stdout;
}
test("sanitized receipts, transcripts and reports pass the sweep and CLI", async (): Promise<void> => {
  await using dir = await mkdtempDisposable(join(tmpdir(), "hygiene-"));
  writeFileSync(
    join(dir.path, "receipts.jsonl"),
    '{"wrapped_org_key_ciphertext": null,"refresh_token":"<redacted>"}\n{"client_secret":"placeholder"}',
  );
  writeFileSync(
    join(dir.path, "session.log"),
    "Authorization: Bearer <redacted>\nCookie: session_id=REDACTED\nCF_API_TOKEN=unused",
  );
  writeFileSync(
    join(dir.path, "report.md"),
    "<staging-vault-worker> <staging-central-host> *.workers.dev *.ts.net <test.workers.dev> <host.tail.ts.net> /home/<user>/",
  );
  const expected = {
    ok: true,
    filesScanned: 3,
    skippedSymlinks: 0,
    skippedBinary: 0,
    findings: [],
  };
  assert.deepEqual(sweepStagingArtifacts(dir.path), expected);
  assert.deepEqual(JSON.parse(runCli(["--root", dir.path, "--json"], 0)), {
    ...expected,
    roots: [
      {
        rootIndex: 0,
        ok: true,
        filesScanned: 3,
        skippedSymlinks: 0,
        skippedBinary: 0,
        findingCount: 0,
      },
    ],
  });
});
test("every named rule reports only its exact file, line, category and rule", async (): Promise<void> => {
  await using dir = await mkdtempDisposable(join(tmpdir(), "hygiene-"));
  const root = join(dir.path, "artifacts");
  mkdirSync(root);
  const file = "output.log";
  const identifiers = join(dir.path, "identifiers");
  writeFileSync(identifiers, "# ignored\n\n " + privateId + " \n");
  const text = ["# ignored", ...samples.map(([, , prefix, value]): string => prefix + value)].join(
    "\r\n",
  );
  writeFileSync(join(root, file), text);
  const findings = samples.map(([category, ruleId], index): HygieneFinding => ({
    file,
    line: index + 2,
    category,
    ruleId,
  }));
  const report = { ok: false, filesScanned: 1, skippedSymlinks: 0, skippedBinary: 0, findings };
  assert.deepEqual(sweepStagingArtifacts(root, { privateIdentifiers: [privateId] }), report);
  const args = ["--root", root, "--private-identifiers-file", identifiers];
  assert.deepEqual(JSON.parse(runCli([...args, "--json"], 1)), {
    ...report,
    roots: [
      {
        rootIndex: 0,
        ok: false,
        filesScanned: 1,
        skippedSymlinks: 0,
        skippedBinary: 0,
        findingCount: samples.length,
      },
    ],
  });
  assert.match(runCli(args, 1), /cf-api-token-assignment/);
});
test("a secret repeated in a filename is never part of a finding", (): void => {
  const findings = scanTextForStagingLeaks("fixture-secret.log", "CF_API_TOKEN=fixture-secret");
  assert.equal(findings.length, 1);
  assert.ok(!JSON.stringify(findings).includes("fixture-secret"));
});
test("thresholds and neutral values are checked separately for every assignment", (): void => {
  for (const placeholder of [
    "<fixture-secret>",
    "REDACTED",
    "redacted",
    "null",
    '""',
    "''",
    "placeholder",
    "example",
    "unused",
    "none",
    "false",
    "true",
    "0",
  ]) {
    assert.deepEqual(
      scanTextForStagingLeaks(
        "log",
        ["ROOT_KEK_RING", "OTP_SEED", "access_token", "CF_API_TOKEN"]
          .map((name): string => name + "=" + placeholder)
          .join("\n"),
      ),
      [],
    );
  }
  for (const [prefix, min, ruleId] of [
    ["CF-Access-Client-Secret: ", 8, "cf-api-token-assignment"],
    ["Authorization=Bearer ", 12, "authorization-bearer"],
    ["Cookie: other=0; sb_session=", 6, "cookie-secret-header"],
    ["vault_secret=", 8, "secret-field-value"],
  ] as const) {
    assert.deepEqual(scanTextForStagingLeaks("log", prefix + "a".repeat(min - 1)), []);
    assert.deepEqual(
      scanTextForStagingLeaks("log", prefix + "redacted; " + prefix + "a".repeat(min)).map(
        (finding): string => finding.ruleId,
      ),
      [ruleId],
    );
  }
  assert.deepEqual(
    scanTextForStagingLeaks("log", '{"account_id":"' + hex + '"}').map(
      (finding): string => finding.ruleId,
    ),
    ["cloudflare-account-id-hex"],
  );
});
test("symlinks are counted without following them, binary and excluded entries are skipped, paths sort globally", async (): Promise<void> => {
  await using dir = await mkdtempDisposable(join(tmpdir(), "hygiene-"));
  const root = join(dir.path, "artifacts");
  mkdirSync(root);
  const outside = join(dir.path, "outside");
  const leak = "CF_API_TOKEN=fixture-secret";
  writeFileSync(outside, leak);
  symlinkSync(outside, join(root, "linked"));
  for (const sub of ["a", ".git", "node_modules", "excluded"]) {
    mkdirSync(join(root, sub));
    writeFileSync(join(root, sub, "nested"), leak);
  }
  writeFileSync(join(root, "a.txt"), leak);
  writeFileSync(join(root, "image.PNG"), leak);
  writeFileSync(join(root, "binary"), leak + "\0");
  const report = sweepStagingArtifacts(root, { excludeRelativePaths: ["excluded"] });
  assert.equal(report.filesScanned, 2);
  assert.equal(report.skippedSymlinks, 1);
  assert.equal(report.skippedBinary, 2);
  assert.deepEqual(
    report.findings.map((finding): string => finding.file),
    ["a.txt", "a/nested"],
  );
  assert.throws(() => sweepStagingArtifacts(root, { maxFileBytes: 3 }));
});
test("invalid or empty sweeps exit 2, repeated roots include both clean and dirty files", async (): Promise<void> => {
  await using dir = await mkdtempDisposable(join(tmpdir(), "hygiene-"));
  const root = join(dir.path, "empty");
  const linked = join(dir.path, "link");
  const file = join(dir.path, "fixture-secret");
  const missing = join(dir.path, "missing");
  mkdirSync(root);
  symlinkSync(root, linked);
  writeFileSync(file, "clean");
  for (const args of [
    [],
    ["--root", missing],
    ["--root", root],
    ["--root", linked],
    ["--root", file],
    ["--root", dir.path, "--private-identifiers-file", missing],
    ["--root", dir.path, "--unknown"],
  ]) {
    runCli(args, 2);
  }
  const dirty = join(dir.path, "dirty");
  mkdirSync(dirty);
  writeFileSync(join(root, "report"), "safe");
  writeFileSync(join(root, "image.PNG"), "binary");
  writeFileSync(join(dirty, "raw"), "\0");
  writeFileSync(join(dirty, privateId), "CF_API_TOKEN=fixture-secret");
  writeFileSync(file, privateId);
  const result = runCli(
    ["--root", root, "--root", dirty, "--private-identifiers-file", file, "--json"],
    1,
  );
  assert.deepEqual(JSON.parse(result), {
    ok: false,
    filesScanned: 2,
    skippedSymlinks: 0,
    skippedBinary: 2,
    roots: [
      {
        rootIndex: 0,
        ok: true,
        filesScanned: 1,
        skippedSymlinks: 0,
        skippedBinary: 1,
        findingCount: 0,
      },
      {
        rootIndex: 1,
        ok: false,
        filesScanned: 1,
        skippedSymlinks: 0,
        skippedBinary: 1,
        findingCount: 1,
      },
    ],
    findings: [
      {
        file: "<redacted>",
        line: 1,
        category: "cloudflareToken",
        ruleId: "cf-api-token-assignment",
      },
    ],
  });
});

test("a sweep requires at least one root", (): void => {
  assert.throws(() => sweepStagingArtifactRoots([]), { message: "Root required" });
});
const clean = { ok: true, filesScanned: 1, skippedSymlinks: 0, skippedBinary: 0, findingCount: 0 };
const empty = { ...clean, ok: false, filesScanned: 0 };
const skipped = { ...empty, skippedSymlinks: 1, skippedBinary: 1 };
const dirty = { ...clean, ok: false, findingCount: 1 };
for (const [label, first, second, exit] of [
  ["clean and empty", clean, empty, 2],
  ["clean and binary/symlink only", clean, skipped, 2],
  ["two clean roots", clean, clean, 0],
  ["empty and dirty", empty, dirty, 1],
] as const) {
  test(`mandatory root coverage for ${label}`, async (): Promise<void> => {
    await using dir = await mkdtempDisposable(join(tmpdir(), "hygiene-"));
    const left = join(dir.path, "first");
    const right = join(dir.path, "second");
    mkdirSync(left);
    mkdirSync(right);
    if (first === clean) writeFileSync(join(left, "report"), "safe");
    if (second === clean) writeFileSync(join(right, "report"), "safe");
    if (second === skipped) {
      writeFileSync(join(right, "binary"), "\0");
      symlinkSync(join(left, "report"), join(right, "link"));
    }
    if (second === dirty) writeFileSync(join(right, "log"), "CF_API_TOKEN=fixture-secret");
    const findings =
      second === dirty
        ? [{ file: "log", line: 1, category: "cloudflareToken", ruleId: "cf-api-token-assignment" }]
        : [];
    const expected = {
      ok: exit === 0,
      filesScanned: exit === 0 ? 2 : 1,
      skippedSymlinks: second.skippedSymlinks,
      skippedBinary: second.skippedBinary,
      findings,
      roots: [
        { rootIndex: 0, ...first },
        { rootIndex: 1, ...second },
      ],
    };
    const args = ["--root", left, "--root", right];
    assert.deepEqual(sweepStagingArtifactRoots([left, right]), expected);
    assert.deepEqual(JSON.parse(runCli([...args, "--json"], exit)), expected);
    const output = runCli(args, exit);
    assert.deepEqual(output.trim().split("\n"), [
      ...(exit === 1 ? ["log 1 cloudflareToken cf-api-token-assignment"] : []),
      ...(exit === 0 ? [] : [`Root ${exit === 1 ? 0 : 1} uncovered (0 files scanned)`]),
      `Roots 2  Files scanned ${expected.filesScanned}  Skipped binary ${expected.skippedBinary}  Findings ${findings.length}`,
    ]);
  });
}

test("seeded leak and neutral pairs preserve exact locations and redact values across all seven categories", (): void => {
  let state = 0x51a9e;
  function draw(): number {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state;
  }
  function varyCase(text: string): string {
    return text.replace(/[a-z]/gi, (letter: string): string =>
      draw() >>> 31 ? letter.toUpperCase() : letter.toLowerCase(),
    );
  }
  const file = "generated.log";
  const counts = new Map<HygieneFindingCategory, number>();
  for (let round = 0; round < 16; round++) {
    for (const [category, ruleId, lead, tail] of [
      ["cloudflareToken", "cf-api-token-assignment", varyCase("CF_API_TOKEN="), ""],
      ["bearerOrJwt", "authorization-bearer", varyCase("Authorization: Bearer "), ""],
      ["sessionCookie", "cookie-secret-header", varyCase("Cookie: sb_session="), ""],
      ["vaultOrSigningSecret", "secret-field-value", varyCase('"client_secret":"'), '"'],
      ["authenticatorSeed", "authenticator-seed-assignment", varyCase("OTP_SEED="), ""],
      [
        "privateStagingIdentifier",
        "concrete-workers-dev-host",
        "https://",
        varyCase(".workers.dev"),
      ],
      ["localHomePath", "unix-home-path", "/home/", "/report"],
    ] as const) {
      const secret = `fixture-${draw().toString(36)}-${draw().toString(36)}`;
      const placeholder = `<${secret}>`;
      const line = 1 + (draw() % 19);
      const newline = draw() >>> 31 ? "\n" : "\r\n";
      const prefix = ("context" + newline).repeat(line - 1) + `event-${draw()} `;
      const suffix = ` end-${draw()}` + newline.repeat(draw() % 5);
      const record = (value: string): string => prefix + lead + value + tail + suffix;
      const findings = scanTextForStagingLeaks(file, record(secret));
      assert.deepEqual(findings, [{ file, line, category, ruleId }]);
      assert.ok(!JSON.stringify(findings).includes(secret));
      assert.deepEqual(scanTextForStagingLeaks(file, record(placeholder)), []);
      counts.set(category, (counts.get(category) ?? 0) + 1);
    }
  }
  assert.equal(counts.size, 7);
  for (const count of counts.values()) assert.equal(count, 16);
});
