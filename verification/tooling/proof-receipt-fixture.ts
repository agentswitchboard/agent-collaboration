import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { z } from "zod";
import { createFixtureDirectory } from "../test-support/fixture-directory.ts";

export const proofCaseSchema = z.object({
  name: z.string(),
  operation: z.string(),
  arguments: z.array(z.string()),
  originalArguments: z.array(z.string()),
  files: z.record(z.string(), z.string()),
  commands: z.record(z.string(), z.string()),
  observed: z.array(z.string()),
});
export type ProofCase = z.infer<typeof proofCaseSchema>;

/** The file name the recorded cargo is found under on the fixture's `PATH`. */
const cargoExecutable = "cargo";

/**
 * The recorded cargo, answering `cargo tree` with the selected roots and, for the CLI, the
 * reqwest its OTLP exporters use with both root sources, as the real graph has them.
 */
function cargoTreeAnsweringWrapper(recorded: string): string {
  return [
    "#!/bin/sh",
    'if [ "$1" = tree ]; then',
    "  previous=",
    '  for argument in "$@"; do',
    '    if [ "$previous" = -p ]; then printf \'%s v0.0.0 (/fixture)|\\n\' "$argument"; fi',
    '    if [ "$previous" = -p ] && [ "$argument" = codex-router-cli ]; then',
    "      printf 'reqwest v0.12.28|rustls-tls-native-roots-no-provider,rustls-tls-webpki-roots-no-provider\\n'",
    "    fi",
    '    previous="$argument"',
    "  done",
    "  exit 0",
    "fi",
    `exec '${recorded}' "$@"`,
    "",
  ].join("\n");
}

export function runProofReceiptCase(input: ProofCase): unknown {
  const root = createFixtureDirectory("proof-receipt");
  const map = (value: string): string => value.replaceAll("<ROOT>", root);
  try {
    for (const [name, content] of Object.entries(input.files)) {
      const path = join(root, name);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, map(content), { mode: name.endsWith(".py") ? 0o700 : 0o600 });
    }
    const bin = join(root, "bin");
    mkdirSync(bin);
    for (const [name, content] of Object.entries(input.commands)) {
      if (name !== cargoExecutable) {
        writeFileSync(join(bin, name), map(content), { mode: 0o700 });
        continue;
      }
      // The recorded cargo stands in for real cargo; the TLS provider graph gate in front of
      // every compiling command first asks it for `cargo tree`, which it answers with a graph
      // of just the selected roots. Every other call reaches the recorded script unchanged.
      writeFileSync(join(bin, "cargo-recorded"), map(content), { mode: 0o700 });
      writeFileSync(
        join(bin, cargoExecutable),
        cargoTreeAnsweringWrapper(join(bin, "cargo-recorded")),
        {
          mode: 0o700,
        },
      );
    }
    // Wait for the child and its captured output before inspecting the receipt.
    const result = spawnSync(
      process.execPath,
      [
        new URL("./proof-matrix-receipt.ts", import.meta.url).pathname,
        input.operation,
        ...input.arguments.map(map),
      ],
      {
        cwd: root,
        env: { ...process.env, PATH: `${bin}:${process.env.PATH ?? ""}` },
        encoding: "utf8",
      },
    );
    if (result.error !== undefined) throw result.error;
    const files = Object.fromEntries(
      input.observed.map((name) => [
        name,
        existsSync(join(root, name))
          ? readFileSync(join(root, name), "utf8").replaceAll(root, "<ROOT>")
          : null,
      ]),
    );
    return {
      exit: result.status,
      stdout: result.stdout.replaceAll(root, "<ROOT>"),
      stderr: result.stderr.replaceAll(root, "<ROOT>"),
      files,
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
