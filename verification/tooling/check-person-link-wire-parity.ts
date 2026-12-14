/** Compare the Rust export with Switchboard's vendored bytes and committed digest. */
import { hash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";

const defaultProducer = resolve(
  import.meta.dirname,
  "../../crates/central-link-protocol/contracts/central-person-link.ts",
);

interface ParityOptions {
  readonly producerFile: string;
  readonly consumerDir: string;
}

interface Digests {
  readonly producerSha256: string;
  readonly consumerSha256: string;
  readonly provenanceSha256: string;
}

export type ParityResult =
  | (Digests & { readonly kind: "match"; readonly ok: true })
  | (Digests & { readonly kind: "mismatch"; readonly ok: false })
  | { readonly kind: "input-error"; readonly ok: false; readonly message: string };

const sha256Literal = z.string().regex(/^[0-9a-f]{64}$/);

// Read the flat string record used by central-sign-in-provenance.ts. Never import
// code from the checkout being checked or accept a comment as a digest pin.
function readPin(source: string, path: string): string {
  const trimmed = source.trim();
  const record = /^export\s+const\s+\w+\s*=\s*\{([^{}]*)\}\s*(?:as\s+const\s*)?;?$/u.exec(
    trimmed,
  )?.[1];
  const invalid = new Error(`${path}: expected one literal sha256 in the exported provenance`);
  if (record === undefined) throw invalid;
  const field = /\s*(\w+)\s*:\s*(['"])([^'"\r\n\\]*)\2\s*(?:,|$)/uy;
  let pin: string | undefined;
  const fields = record.trim();
  while (field.lastIndex < fields.length) {
    const entry = field.exec(fields);
    if (!entry) throw invalid;
    if (entry[1] === "sha256") {
      const parsed = sha256Literal.safeParse(entry[3]);
      if (!parsed.success || pin !== undefined) throw invalid;
      pin = parsed.data;
    }
  }
  if (pin === undefined) throw invalid;
  return pin;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export async function checkPersonLinkWireParity(options: ParityOptions): Promise<ParityResult> {
  const consumerFile = join(options.consumerDir, "central-person-link.gen.ts");
  const provenanceFile = join(options.consumerDir, "central-person-link-provenance.ts");
  try {
    const producerSha256 = hash("sha256", await readFile(options.producerFile));
    const consumerSha256 = hash("sha256", await readFile(consumerFile));
    const provenanceSha256 = readPin(await readFile(provenanceFile, "utf8"), provenanceFile);
    const digests = { producerSha256, consumerSha256, provenanceSha256 };
    if (producerSha256 === consumerSha256 && consumerSha256 === provenanceSha256) {
      return { kind: "match", ok: true, ...digests };
    }
    return { kind: "mismatch", ok: false, ...digests };
  } catch (error) {
    return { kind: "input-error", ok: false, message: errorMessage(error) };
  }
}

async function main(): Promise<number> {
  try {
    const { values } = parseArgs({
      options: {
        "producer-file": { type: "string", default: defaultProducer },
        "consumer-dir": { type: "string" },
      },
    });
    const consumerDir = values["consumer-dir"];
    if (!consumerDir) throw new Error("Missing --consumer-dir <path>");
    const result = await checkPersonLinkWireParity({
      producerFile: values["producer-file"],
      consumerDir,
    });
    if (result.ok) {
      console.log(`Person Link SHA-256 match: ${result.producerSha256}`);
      return 0;
    }
    if (result.kind === "input-error") {
      console.error(result.message);
    } else {
      console.error(
        `Person Link SHA-256 mismatch\nproducer: ${result.producerSha256}\nconsumer: ${result.consumerSha256}\nprovenance: ${result.provenanceSha256}`,
      );
    }
    return 1;
  } catch (error) {
    console.error(errorMessage(error));
    return 1;
  }
}

if (import.meta.main) process.exitCode = await main();
