import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test, type TestContext } from "node:test";
import { checkPersonLinkWireParity } from "./check-person-link-wire-parity.ts";

const checker = join(import.meta.dirname, "check-person-link-wire-parity.ts");
const contract = resolve(
  import.meta.dirname,
  "../../crates/central-link-protocol/contracts/central-person-link.ts",
);

function digest(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

interface ParityFixture {
  readonly options: { readonly producerFile: string; readonly consumerDir: string };
  readonly consumerFile: string;
  readonly provenanceFile: string;
  readonly bytes: Buffer;
  readonly sha256: string;
}

async function fixture(context: TestContext): Promise<ParityFixture> {
  const consumerDir = await mkdtemp(join(tmpdir(), "person-link-parity-"));
  context.after(() => rm(consumerDir, { recursive: true, force: true }));
  const producerFile = join(consumerDir, "producer.ts");
  const consumerFile = join(consumerDir, "central-person-link.gen.ts");
  const provenanceFile = join(consumerDir, "central-person-link-provenance.ts");
  const bytes = await readFile(contract);
  const sha256 = digest(bytes);
  await writeFile(producerFile, bytes);
  await writeFile(consumerFile, bytes);
  await writeFile(
    provenanceFile,
    `export const centralPersonLinkWireProvenance = {
      commit: 'fixture',
      source: 'contracts/central-person-link.ts',
      sha256: '${sha256}',
    } as const;\n`,
  );
  return { options: { producerFile, consumerDir }, consumerFile, provenanceFile, bytes, sha256 };
}

function runChecker(consumerDir: string, expectedStatus: 0 | 1, ...args: string[]): string {
  const child = spawnSync(process.execPath, [checker, "--consumer-dir", consumerDir, ...args], {
    cwd: consumerDir,
    encoding: "utf8",
  });
  assert.ifError(child.error);
  assert.equal(child.status, expectedStatus, child.stderr);
  return child.status === 0 ? child.stdout : child.stderr;
}

test("three identical digests pass, including the default producer outside the repo", async (t) => {
  const { options, sha256 } = await fixture(t);
  const result = await checkPersonLinkWireParity(options);
  assert.equal(result.ok, true);
  assert.equal(result.producerSha256, sha256);
  assert.equal(result.consumerSha256, sha256);
  assert.equal(result.provenanceSha256, sha256);
  assert.ok(runChecker(options.consumerDir, 0).includes(sha256));
  const output = runChecker(options.consumerDir, 0, "--producer-file", options.producerFile);
  assert.ok(output.includes(sha256));
});

test("provenance accepts optional spacing, const assertions and semicolons", async (t) => {
  const { options, provenanceFile, sha256 } = await fixture(t);
  for (const suffix of ["", ";", " ;", "as const;", " as const", " as const ;"]) {
    const source = `  export const provenance = { sha256: '${sha256}' }${suffix}\n`;
    await writeFile(provenanceFile, source);
    const result = await checkPersonLinkWireParity(options);
    assert.equal(result.kind, "match", source);
  }
});

for (const side of ["producer", "consumer"]) {
  test(`one changed byte in the ${side} fails with both digests`, async (t) => {
    const { options, consumerFile, bytes, sha256 } = await fixture(t);
    bytes.writeUInt8(bytes.readUInt8(0) ^ 1, 0);
    await writeFile(side === "producer" ? options.producerFile : consumerFile, bytes);

    const result = await checkPersonLinkWireParity(options);
    assert.equal(result.ok, false);
    assert.equal(result.kind, "mismatch");
    assert.equal(result.producerSha256, side === "producer" ? digest(bytes) : sha256);
    assert.equal(result.consumerSha256, side === "consumer" ? digest(bytes) : sha256);
    assert.equal(result.provenanceSha256, sha256);
    const diagnostic = runChecker(options.consumerDir, 1, "--producer-file", options.producerFile);
    assert.match(diagnostic, /mismatch/);
    assert.ok(diagnostic.includes(sha256));
    assert.ok(diagnostic.includes(digest(bytes)));
  });
}

test("a stale provenance pin fails even when both files match", async (t) => {
  const { options, provenanceFile, sha256 } = await fixture(t);
  const stale = "0".repeat(64);
  await writeFile(provenanceFile, `export const provenance = { sha256: "${stale}" };`);

  const result = await checkPersonLinkWireParity(options);
  assert.equal(result.kind, "mismatch");
  assert.equal(result.ok, false);
  assert.equal(result.provenanceSha256, stale);
  const diagnostic = runChecker(options.consumerDir, 1, "--producer-file", options.producerFile);
  assert.ok(diagnostic.includes(stale));
  assert.ok(diagnostic.includes(sha256));
});

test("a missing consumer file identifies the path and fails the CLI", async (t) => {
  const { options, consumerFile } = await fixture(t);
  await rm(consumerFile);

  const result = await checkPersonLinkWireParity(options);
  assert.equal(result.ok, false);
  assert.equal(result.kind, "input-error");
  const diagnostic = runChecker(options.consumerDir, 1, "--producer-file", options.producerFile);
  assert.ok(diagnostic.includes(consumerFile));
});

test("commented, duplicate and computed pins cannot attest to the consumer", async (t) => {
  const { options, provenanceFile, sha256 } = await fixture(t);
  for (const fields of [
    `/* sha256: '${sha256}' */`,
    `sha256: '${sha256}', sha256: '${sha256}'`,
    `sha256: '${sha256}' + 'x'`,
  ]) {
    await writeFile(provenanceFile, `export const provenance = { ${fields} } as const;`);
    const result = await checkPersonLinkWireParity(options);
    assert.equal(result.kind, "input-error", fields);
    assert.equal(result.ok, false);
  }
});
