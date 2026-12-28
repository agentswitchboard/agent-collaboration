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

const loggedTemplate = z.object({
  worker: z.object({
    observability: z.strictObject({
      enabled: z.literal(true),
      redactQueryString: z.literal(true),
      logs: z.strictObject({
        enabled: z.literal(true),
        headSamplingRate: z.literal(1),
        invocationLogs: z.literal(false),
        persist: z.literal(true),
      }),
    }),
  }),
});

// Read the templates' literal subset without executing code from the checkout.
// Preserve quoted values while removing comments and normalizing keys and trailing commas.
function hasSafePersistedWorkerLogs(source: string): boolean {
  const literal = source
    .replace(/^\s*\/\/.*$/gm, "")
    .replace(/^\s*export\s+default\s+/, "")
    .replace(/;\s*$/, "")
    .replace(/"(?:\\.|[^"\\])*"|\b\w+(?=\s*:)|,(?=\s*[}\]])/g, (token): string => {
      if (token.startsWith('"')) return token;
      return token === "," ? "" : JSON.stringify(token);
    });
  try {
    return loggedTemplate.safeParse(JSON.parse(literal)).success;
  } catch {
    return false;
  }
}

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
  if (!hasSafePersistedWorkerLogs(workerConfig))
    return "Worker deploy template must enable persisted observability logs with query-string redaction and invocationLogs disabled";
  if (!toolingConfig.includes("noBundle: true"))
    return "Worker deploy tooling must upload the guarded bundle without rebundling";
  return undefined;
}

function booleanTuple(values: readonly boolean[]): string {
  return `(${values.map((value) => (value ? "True" : "False")).join(", ")}${values.length === 1 ? "," : ""})`;
}

const roleSchema = z.enum(["central", "link"]);
type WorkerRole = z.infer<typeof roleSchema>;

function checkObjectExports(
  role: WorkerRole,
  javascript: string,
  bytes: Buffer<ArrayBuffer>,
): string | undefined {
  const names = new Set<string>();
  for (const declaration of javascript.matchAll(/^\s*export\s+class\s+(\w+)/gm)) {
    if (declaration[1]) names.add(declaration[1]);
  }
  for (const list of javascript.matchAll(/(?:^|;)\s*export\s*\{([^}]*)\}/gm)) {
    for (const entry of list[1]?.split(",") ?? []) {
      const name = entry
        .trim()
        .split(/\s+as\s+/)
        .at(-1);
      if (name) names.add(name);
    }
  }
  if (!WebAssembly.validate(bytes)) return "Invalid Worker WebAssembly module";
  const functions = WebAssembly.Module.exports(new WebAssembly.Module(bytes))
    .filter((item): boolean => item.kind === "function")
    .map((item): string => item.name);
  for (const name of ["CentralObject", "WorkspaceStoreObject", "KekLedgerObject"]) {
    const prefix = name.toLowerCase() + "_";
    const wasm =
      role === "central"
        ? functions.includes(prefix + "new")
        : functions.some(
            (symbol): boolean => symbol.startsWith(prefix) || symbol === "__wbg_" + prefix + "free",
          );
    if (names.has(name) !== (role === "central") || wasm !== (role === "central"))
      return role + " Worker has incorrect exports for " + name;
  }
  return undefined;
}

export function checkWorkerBundle(
  mode: "production" | "faults",
  repositoryRoot: string = process.cwd(),
  artifactDirectory: string = "crates/collaboration-central-cloudflare/build",
): { readonly status: number; readonly message: string } {
  return inspectBundle({ mode, repositoryRoot, artifactDirectory, role: undefined });
}

function inspectBundle({
  mode,
  repositoryRoot,
  artifactDirectory = "crates/collaboration-central-cloudflare/build",
  role,
}: {
  readonly mode: "production" | "faults";
  readonly repositoryRoot: string;
  readonly artifactDirectory: string | undefined;
  readonly role: WorkerRole | undefined;
}): { readonly status: number; readonly message: string } {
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
  if (
    !read("crates/collaboration-central-cloudflare/README.md").includes(
      "wasm-opt -Oz --strip-debug --strip-producers --enable-exception-handling",
    )
  )
    return { status: 1, message: "Worker production prebuild must document wasm-opt" };
  const artifacts = ["index.js", "index_bg.wasm"].map((name) =>
    join(resolve(repositoryRoot, artifactDirectory), name),
  );
  if (artifacts.some((path) => !existsSync(path) || !statSync(path).isFile()))
    return { status: 1, message: "Worker bundle missing; build it before checking" };
  const javascript = readFileSync(resolve(repositoryRoot, artifactDirectory, "index.js"));
  const wasm = readFileSync(resolve(repositoryRoot, artifactDirectory, "index_bg.wasm"));
  const content = Buffer.concat([javascript, Buffer.from("\n"), wasm]);
  if (["ADMIN_CREDENTIAL_HASH", "ACCESS_TEST_JWKS_URL"].some((marker) => content.includes(marker)))
    return {
      status: 1,
      message: "Worker bundle contains a retired credential or key-source override",
    };
  const template = role === "link" ? "cloudflare-link.config.ts" : "cloudflare.config.ts";
  const failure = checkDeployTemplate(
    read(`crates/collaboration-central-cloudflare/${template}`),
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
  if (role !== undefined) {
    const error = checkObjectExports(role, javascript.toString("utf8"), wasm);
    if (error !== undefined) return { status: 1, message: error };
  }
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
  const [mode, ...options] = arguments_;
  let directory: string | undefined;
  let role: WorkerRole | undefined;
  const usage = (): number => {
    console.error(
      "usage: check-central-worker-bundle.ts {production,faults} [--bundle-directory <path>] [--role central|link]",
    );
    return 2;
  };
  if (mode !== "production" && mode !== "faults") return usage();
  for (let index = 0; index < options.length; index += 2) {
    const option = options[index];
    const value = options[index + 1];
    if (!value?.trim() || value.startsWith("--")) return usage();
    if (option === "--bundle-directory" && directory === undefined) directory = value;
    else if (option === "--role" && role === undefined) {
      const parsed = roleSchema.safeParse(value);
      if (!parsed.success) return usage();
      role = parsed.data;
    } else return usage();
  }
  const result = inspectBundle({
    mode,
    repositoryRoot: process.cwd(),
    artifactDirectory: directory,
    role,
  });
  console.log(result.message);
  return result.status;
}

if (import.meta.main) process.exitCode = main();
