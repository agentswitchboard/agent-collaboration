import { existsSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { parse } from "smol-toml";
import { z } from "zod";
import { findEngineFixtureSql } from "./central-engine-fixture-markers.ts";
import { conformanceMarkers } from "./worker-bundle-markers.ts";
import { retiredMarkers } from "./worker-retired-markers.ts";
import { testSupportMarkers } from "./worker-test-support-markers.ts";

/**
 * Source-path and symbol fragments that `rustls`, `ring` or `aws-lc-rs` leave in a compiled
 * bundle (pq-cryptography/DEL-03 V10). The graph gate keeps them out of every Worker
 * selection before `worker-build`; this reads the built bundle as a second, post-build check.
 */
export const tlsProviderMarkers: readonly string[] = [
  "rustls",
  "aws-lc-rs",
  "aws_lc_rs",
  "aws-lc-sys",
  "aws_lc_sys",
  "aws-lc-fips",
  "/ring-0.",
];

export function checkDeployTemplate(
  workerConfig: string,
  toolingConfig: string,
): string | undefined {
  for (const setting of ["workersDev: false", "previewUrls: false"])
    if (!workerConfig.includes(setting)) return `Worker deploy template must set ${setting}`;
  if (/\b(accountId|domains|routes)\s*:/.test(workerConfig))
    return "Worker public template must omit private account and routing values";
  const textValues = [...workerConfig.matchAll(/type:\s*"text",\s*value:\s*"([^"]*)"/g)].map(
    (match) => match[1],
  );
  if (textValues.some((value) => value === undefined || !value.startsWith("REPLACE_")))
    return "Worker public template vars must be placeholders";
  if (!toolingConfig.includes("noBundle: true"))
    return "Worker deploy tooling must upload the guarded bundle without rebundling";
  return undefined;
}

function booleanTuple(values: readonly boolean[]): string {
  return `(${values.map((value) => (value ? "True" : "False")).join(", ")}${values.length === 1 ? "," : ""})`;
}

export function checkWorkerBundle(
  mode: "production" | "faults",
  repositoryRoot: string = process.cwd(),
  artifactDirectory: string = "crates/collaboration-central-cloudflare/build",
): { readonly status: number; readonly message: string } {
  const read = (path: string): string => readFileSync(join(repositoryRoot, path), "utf8");
  const manifest = z
    .object({ profile: z.record(z.string(), z.unknown()).default({}) })
    .parse(parse(read("Cargo.toml")));
  const profile = z
    .object({
      inherits: z.literal("release"),
      lto: z.literal(true),
      "opt-level": z.literal("s"),
      "codegen-units": z.literal(1),
    })
    .strict();
  if (!profile.safeParse(manifest.profile["worker-release"]).success)
    return {
      status: 1,
      message: "Worker release profile must preserve the standalone size settings",
    };
  if (
    !read("crates/collaboration-central-cloudflare/README.md").includes(
      "worker-build crates/collaboration-central-cloudflare --profile worker-release --no-opt -- --locked --no-default-features",
    )
  )
    return {
      status: 1,
      message: "Worker production prebuild must select --profile worker-release",
    };
  const artifacts = ["index.js", "index_bg.wasm"].map((name) =>
    join(resolve(repositoryRoot, artifactDirectory), name),
  );
  if (artifacts.some((path) => !existsSync(path) || !statSync(path).isFile()))
    return { status: 1, message: "Worker bundle missing; build it before checking" };
  const content = Buffer.concat(
    artifacts.flatMap((path, index) =>
      index === 0 ? [readFileSync(path)] : [Buffer.from("\n"), readFileSync(path)],
    ),
  );
  if (["ADMIN_CREDENTIAL_HASH", "ACCESS_TEST_JWKS_URL"].some((marker) => content.includes(marker)))
    return {
      status: 1,
      message: "Worker bundle contains a retired credential or key-source override",
    };
  const failure = checkDeployTemplate(
    read("crates/collaboration-central-cloudflare/cloudflare.config.ts"),
    read("crates/collaboration-central-cloudflare/wrangler.config.ts"),
  );
  if (failure !== undefined) return { status: 1, message: failure };
  if (mode === "production" && testSupportMarkers.some((marker) => content.includes(marker)))
    return {
      status: 1,
      message: "Worker production bundle contains the storage test-support routes",
    };
  const fixtureSql = mode === "production" && findEngineFixtureSql(content);
  if (fixtureSql)
    return { status: 1, message: `Worker production bundle contains fixture SQL: ${fixtureSql}` };
  if (mode === "production" && content.includes("_cf_test_directory_updates"))
    return { status: 1, message: "Worker production bundle contains the test-only Fleet receiver" };
  if (content.includes("central depth measurement"))
    return { status: 1, message: "Worker bundle contains the temporary depth instrument" };
  if (retiredMarkers.some((marker) => content.includes(marker)))
    return { status: 1, message: "Worker bundle contains a retired central test path" };
  const tlsProvider = tlsProviderMarkers.find((marker) => content.includes(marker));
  if (tlsProvider !== undefined)
    return {
      status: 1,
      message: `Worker bundle contains native TLS provider code (${tlsProvider}); the Worker graph must stay TLS-free`,
    };
  const present = conformanceMarkers.map((marker) => content.includes(marker));
  const expected = conformanceMarkers.map(() => mode === "faults");
  if (present.some((value, index) => value !== expected[index]))
    return {
      status: 1,
      message: `Worker ${mode} bundle marker mismatch: ${booleanTuple(present)}; expected ${booleanTuple(expected)}`,
    };
  return {
    status: 0,
    message: `Worker ${mode} bundle: conformance-control marker presence ${booleanTuple(present)}`,
  };
}

export function main(arguments_: readonly string[] = process.argv.slice(2)): number {
  const [mode, option, directory] = arguments_;
  if (
    (mode !== "production" && mode !== "faults") ||
    (arguments_.length !== 1 &&
      (arguments_.length !== 3 ||
        option !== "--bundle-directory" ||
        directory === undefined ||
        directory.trim() === ""))
  ) {
    console.error(
      "usage: check-central-worker-bundle.ts {production,faults} [--bundle-directory <path>]",
    );
    return 2;
  }
  const result = checkWorkerBundle(mode, process.cwd(), directory);
  console.log(result.message);
  return result.status;
}

if (import.meta.main) process.exitCode = main();
