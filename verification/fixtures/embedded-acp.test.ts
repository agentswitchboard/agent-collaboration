import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { z } from "zod";
import { createFixtureDirectory } from "../test-support/fixture-directory.ts";
import { decodeEvidenceJson } from "../evidence-json.ts";
import { encode } from "../exact-json.ts";

const baselineSchema = z.object({
  original: z.string(),
  originalSHA256: z.string(),
  target: z.string(),
  arguments: z.array(z.string()),
  stdin: z.string(),
  initialFiles: z.record(z.string(), z.string()).optional(),
  pidFiles: z.array(z.string()).optional(),
  jsonPidFiles: z.array(z.string()).optional(),
  environment: z.record(z.string(), z.string()).optional(),
  configuration: z.unknown().optional(),
  expected: z.object({
    exit: z.number().or(z.bigint()).transform(Number),
    stdout: z.union([
      z.string(),
      z.object({ sha256: z.string(), bytes: z.number().or(z.bigint()).transform(Number) }),
    ]),
    stderr: z.string(),
    receipt: z.string().nullable(),
    files: z.record(z.string(), z.string()).optional(),
  }),
});
// original/originalSHA256 retain historical port provenance; expected is the
// reviewed current wire contract, including explicitly adopted protocol changes.
const packedRows = new TextDecoder("utf-8", { fatal: true })
  .decode(readFileSync(new URL("./baselines/embedded-acp.jsonl", import.meta.url)))
  .trimEnd()
  .split("\n")
  .map((line, index) =>
    z
      .strictObject({ name: z.string(), source: z.string() })
      .parse(JSON.parse(line), { error: (): string => `embedded-acp JSONL row ${index + 1}` }),
  );
assert.deepEqual(
  packedRows.map((row) => row.name).sort(),
  Array.from(
    { length: 173 },
    (_, index) => `embedded-acp-${String(index).padStart(2, "0")}.json`,
  ).sort(),
);
for (const { name, source } of packedRows.toSorted((left, right) =>
  left.name.localeCompare(right.name),
)) {
  let fixture: z.infer<typeof baselineSchema>;
  try {
    fixture = baselineSchema.parse(decodeEvidenceJson(source));
  } catch (error) {
    throw new Error(`Invalid fixture ${name}`, { cause: error });
  }
  test(`embedded ACP fixture matches declared wire and receipt bytes: ${name} ${fixture.target}`, (): void => {
    const root = createFixtureDirectory("embedded-acp");
    const receipt = join(root, "receipt.json");
    try {
      for (const [name, content] of Object.entries(fixture.initialFiles ?? {}))
        writeFileSync(join(root, name), content);
      const program = new URL(`./${fixture.target}`, import.meta.url).pathname;
      const entry = join(root, "__entry.ts");
      if (fixture.configuration !== undefined)
        writeFileSync(
          entry,
          `import { runFixture } from ${JSON.stringify(program)};\nawait runFixture(${encode(fixture.configuration)});\n`,
        );
      const result = spawnSync(
        process.execPath,
        [
          fixture.configuration === undefined ? program : entry,
          ...fixture.arguments.map((argument) =>
            argument === "<RECEIPT>" ? receipt : argument.replaceAll("<ROOT>", root),
          ),
        ],
        {
          input: fixture.stdin.replaceAll("<ROOT>", root),
          env: {
            ...process.env,
            ...Object.fromEntries(
              Object.entries(fixture.environment ?? {}).map(([name, value]) => [
                name,
                value.replaceAll("<ROOT>", root),
              ]),
            ),
          },
          encoding: "utf8",
          timeout: 30_000,
          maxBuffer:
            typeof fixture.expected.stdout === "string"
              ? 4 * 1024 * 1024
              : Math.max(4 * 1024 * 1024, fixture.expected.stdout.bytes + 1024),
        },
      );
      if (result.error !== undefined) throw result.error;
      const readRetainedFile = (filename: string): string => {
        const content = readFileSync(join(root, filename), "utf8");
        if (fixture.pidFiles?.includes(filename)) {
          assert.equal(content, String(result.pid));
          return "<OWN_PID>";
        }
        if (fixture.jsonPidFiles?.includes(filename)) {
          const record = z
            .object({ pid: z.number().or(z.bigint()).transform(Number) })
            .parse(decodeEvidenceJson(content));
          assert.equal(record.pid, result.pid);
          return content.replace(`"pid": ${result.pid}`, '"pid": "<OWN_PID>"');
        }
        return content;
      };
      assert.deepEqual(
        {
          exit: result.status,
          stdout:
            typeof fixture.expected.stdout === "string"
              ? result.stdout.replaceAll(root, "<ROOT>")
              : {
                  sha256: createHash("sha256").update(result.stdout).digest("hex"),
                  bytes: Buffer.byteLength(result.stdout),
                },
          stderr: result.stderr,
          receipt: existsSync(receipt) ? readRetainedFile("receipt.json") : null,
          ...(fixture.expected.files === undefined
            ? {}
            : {
                files: Object.fromEntries(
                  readdirSync(root)
                    .filter((filename) => filename !== "__entry.ts")
                    .map((filename) => [filename, readRetainedFile(filename)]),
                ),
              }),
        },
        fixture.expected,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}
