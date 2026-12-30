import { spawn } from "node:child_process";
import { appendFileSync } from "node:fs";
import { availableParallelism, homedir } from "node:os";
import { z } from "zod";
import { mapWithConcurrency, runGatedBuildAsync } from "./assert-tls-provider-graph.ts";

/**
 * Chooses the Rust test shards from what the built test binaries actually
 * contain, so no shard starts on an empty selection and no expected suite
 * silently selects nothing.
 *
 * Shards use nextest's sliced partitioning: tests are dealt round-robin
 * across every selected binary, so slice k of n is non-empty exactly when at
 * least k tests match. Each chosen slice is still listed before it is used.
 */

// Workspace packages whose crates hold no runnable test under the workspace
// filter: support libraries, protocol leaves and a prototype binary. Each
// entry was confirmed with `cargo nextest list`; a listed package that gains
// a test, or an unlisted package that has none, fails test selection.
export const compileOnlyPackages: ReadonlySet<string> = new Set([
  "central-engine-test-support",
  "codex-router-ux-prototype",
  "collaboration-central-conformance",
  "collaboration-mail-protocol",
  "fleet-lent-transaction",
  "fleet-runtime-test-support",
  "fleet-timer-policy",
  "node-test-fixture",
  "owned-process-test-support",
  "switchboard-workspace-ports",
]);

// variants-cycles runs this suite with wasm32 installed on every Rust plan.
const architecturePackage = "workspace-architecture-check";
const shardLimit = z.number().int().min(1).max(6);

const nextestListSchema = z.object({
  "rust-suites": z.record(
    z.string(),
    z.object({
      "package-name": z.string().min(1),
      testcases: z.record(
        z.string(),
        z.object({ "filter-match": z.object({ status: z.enum(["matches", "mismatch"]) }) }),
      ),
    }),
  ),
});

export type NextestList = z.infer<typeof nextestListSchema>;

/** Matching tests per package, including packages whose binaries match none. */
export function countMatchingTestsByPackage(list: NextestList): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const suite of Object.values(list["rust-suites"])) {
    const matching = Object.values(suite.testcases).filter(
      (testcase) => testcase["filter-match"].status === "matches",
    ).length;
    counts.set(suite["package-name"], (counts.get(suite["package-name"]) ?? 0) + matching);
  }
  return counts;
}

export type TestShardSelection =
  | { readonly kind: "no_runnable_tests" }
  | {
      readonly kind: "shards";
      readonly shards: readonly number[];
      readonly shardCount: number;
      /** The shard that also runs the isolated Router port cutover, when selected. */
      readonly cutoverShard: number | undefined;
    }
  | { readonly kind: "refused"; readonly reason: string };

export function parseRequestedPackages(packageArguments: readonly string[]): readonly string[] {
  const packages: string[] = [];
  for (let index = 0; index < packageArguments.length; index += 1) {
    if (packageArguments[index] === "-p" && index + 1 < packageArguments.length) {
      const name = packageArguments[index + 1];
      if (name !== undefined && name.length > 0) packages.push(name);
    }
  }
  return packages;
}

export function selectTestShards(input: {
  readonly mode: "scoped" | "full";
  readonly maxShards: number;
  readonly matchingTestsByPackage: ReadonlyMap<string, number>;
  /** Explicit scoped `-p <pkg>` targets, checked even when nextest lists zero suites for them. */
  readonly requestedPackages?: readonly string[];
  /** Matching ignored cutover tests, when the keychain feature selects them. */
  readonly cutoverTestCount: number | undefined;
  readonly compileOnly: ReadonlySet<string>;
}): TestShardSelection {
  if (!shardLimit.safeParse(input.maxShards).success) {
    return { kind: "refused", reason: `invalid shard limit ${input.maxShards}` };
  }
  if (input.requestedPackages !== undefined) {
    for (const name of input.requestedPackages) {
      if (name === architecturePackage) continue;
      if (!input.matchingTestsByPackage.has(name) && !input.compileOnly.has(name)) {
        return {
          kind: "refused",
          reason: `${name} has no runnable test binaries and is not compile-only`,
        };
      }
    }
  }
  for (const [name, count] of input.matchingTestsByPackage) {
    if (name === architecturePackage) {
      if (count !== 0)
        return { kind: "refused", reason: "architecture tests belong in variants-cycles" };
      continue;
    }
    if (count === 0 && !input.compileOnly.has(name)) {
      return { kind: "refused", reason: `${name} selected no tests and is not compile-only` };
    }
    if (count > 0 && input.compileOnly.has(name)) {
      return { kind: "refused", reason: `${name} has ${count} tests but is listed compile-only` };
    }
  }
  if (input.cutoverTestCount === 0) {
    return { kind: "refused", reason: "the isolated Router port cutover selected no tests" };
  }
  const total = [...input.matchingTestsByPackage.values()].reduce((sum, count) => sum + count, 0);
  if (total === 0) {
    if (input.mode === "full") return { kind: "refused", reason: "a full run selected no tests" };
    if (input.cutoverTestCount !== undefined) {
      return { kind: "refused", reason: "the cutover needs a shard but no workspace test runs" };
    }
    return { kind: "no_runnable_tests" };
  }
  const shardCount = Math.min(input.maxShards, total);
  return {
    kind: "shards",
    shards: Array.from({ length: shardCount }, (_, index) => index + 1),
    shardCount,
    cutoverShard: input.cutoverTestCount === undefined ? undefined : Math.min(2, shardCount),
  };
}

export function resolveCargoRunner(value: string | undefined): "cargo" | "mbx" {
  if (value === undefined || value === "") return "cargo";
  if (value === "cargo" || value === "mbx") return value;
  throw new Error("CI_CARGO_RUNNER must be cargo, mbx or empty");
}

const maxListBytes = 256 * 1024 * 1024;

async function runNextestListAsync(
  cargoRunner: ReturnType<typeof resolveCargoRunner>,
  packageArguments: readonly string[],
  extra: readonly string[],
): Promise<NextestList> {
  // `nextest list` compiles the selection, so the TLS provider graph gate approves it first.
  const stdout = await runGatedBuildAsync(
    {
      command: [
        "cargo",
        "nextest",
        "list",
        "--locked",
        "--profile",
        "ci",
        "--message-format",
        "json",
        ...packageArguments,
        ...extra,
      ],
    },
    "native-no-ring",
    ({ command }) => {
      const [executable, ...arguments_] = command;
      if (executable !== "cargo") throw new Error("expected a gated Cargo command for nextest");
      return new Promise<string>((resolve, reject) => {
        const child = spawn(cargoRunner, arguments_, { stdio: ["ignore", "pipe", "pipe"] });
        const chunks: Buffer[] = [];
        let bytes = 0;
        let stderr = "";
        child.stdout.on("data", (chunk: Buffer) => {
          if (bytes > maxListBytes) return;
          bytes += chunk.length;
          if (bytes > maxListBytes) {
            chunks.length = 0;
            child.kill("SIGKILL");
            reject(new Error(`${cargoRunner} nextest list stdout exceeded 256 MiB`));
            return;
          }
          chunks.push(chunk);
        });
        child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
          stderr += chunk;
        });
        child.once("error", reject);
        child.once("close", (code, signal) => {
          if (bytes > maxListBytes) return;
          if (code !== 0) {
            reject(
              new Error(`${cargoRunner} nextest list exited ${code ?? signal}: ${stderr.trim()}`),
            );
            return;
          }
          resolve(Buffer.concat(chunks, bytes).toString("utf8"));
        });
      });
    },
  );
  return nextestListSchema.parse(JSON.parse(stdout));
}

function totalMatching(list: NextestList): number {
  return [...countMatchingTestsByPackage(list).values()].reduce((sum, count) => sum + count, 0);
}

type ListTests = (extra: readonly string[]) => Promise<NextestList>;

export async function listTestSuites(
  list: ListTests,
  workspaceFilter: string,
  cutoverFilter: string | undefined,
) {
  const [workspaceList, cutoverList] = await Promise.all([
    list(["-E", workspaceFilter]),
    cutoverFilter === undefined ? undefined : list(["-E", cutoverFilter, "--run-ignored", "only"]),
  ]);
  return {
    matchingTestsByPackage: countMatchingTestsByPackage(workspaceList),
    cutoverTestCount: cutoverList === undefined ? undefined : totalMatching(cutoverList),
  };
}

export async function checkPartitions(
  selection: Extract<TestShardSelection, { kind: "shards" }>,
  list: ListTests,
  workspaceFilter: string,
  parallelism = availableParallelism(),
  log: (line: string) => void = console.log,
): Promise<void> {
  const counts = await mapWithConcurrency(
    selection.shards,
    Math.max(1, parallelism),
    async (shard) => {
      const partition = `slice:${shard}/${selection.shardCount}`;
      const count = totalMatching(await list(["-E", workspaceFilter, "--partition", partition]));
      return { partition, count };
    },
  );
  for (const { partition, count } of counts) {
    log(`partition ${partition}: ${count} tests`);
    if (count === 0) throw new Error(`partition ${partition} selected no tests`);
  }
}

export async function main(): Promise<number> {
  try {
    const cargoRunner = resolveCargoRunner(process.env.CI_CARGO_RUNNER);
    const environment = z
      .object({
        CI_MODE: z.enum(["scoped", "full"]),
        MAX_TEST_SHARDS: z.coerce.number().pipe(shardLimit),
        TEST_PACKAGES_ARGS: z.string().min(1),
        NEEDS_KEYCHAIN_FEATURE: z.enum(["true", "false"]),
        WORKSPACE_TEST_FILTER: z.string().min(1),
        CUTOVER_TEST_FILTER: z.string().min(1),
        GITHUB_OUTPUT: z.string().min(1),
      })
      .parse(process.env);
    const needsKeychain = environment.NEEDS_KEYCHAIN_FEATURE === "true";
    const rawPackageArguments = environment.TEST_PACKAGES_ARGS.split(/\s+/).filter(Boolean);
    const requestedPackages =
      environment.CI_MODE === "scoped" ? parseRequestedPackages(rawPackageArguments) : undefined;
    if (requestedPackages !== undefined && requestedPackages.length === 0) {
      throw new Error("scoped test shard selection requires at least one -p package");
    }
    const packageArguments = [
      ...rawPackageArguments,
      ...(needsKeychain ? ["--features", "codex-router-cli/keychain-test-support"] : []),
    ];
    const list: ListTests = (extra) => runNextestListAsync(cargoRunner, packageArguments, extra);
    const { matchingTestsByPackage, cutoverTestCount } = await listTestSuites(
      list,
      environment.WORKSPACE_TEST_FILTER,
      needsKeychain ? environment.CUTOVER_TEST_FILTER : undefined,
    );
    const selection = selectTestShards({
      mode: environment.CI_MODE,
      maxShards: environment.MAX_TEST_SHARDS,
      matchingTestsByPackage,
      ...(requestedPackages === undefined ? {} : { requestedPackages }),
      cutoverTestCount,
      compileOnly: compileOnlyPackages,
    });
    console.log(
      JSON.stringify(
        {
          matchingTestsByPackage: Object.fromEntries(matchingTestsByPackage),
          cutoverTestCount,
          selection,
        },
        null,
        2,
      ),
    );
    if (selection.kind === "refused") throw new Error(selection.reason);
    if (selection.kind === "shards") {
      await checkPartitions(selection, list, environment.WORKSPACE_TEST_FILTER);
    }
    const lines =
      selection.kind === "shards"
        ? [
            "has_runnable_tests=true",
            `test_shards=${JSON.stringify(selection.shards)}`,
            `test_shard_count=${selection.shardCount}`,
            `cutover_shard=${selection.cutoverShard ?? 0}`,
          ]
        : ["has_runnable_tests=false", "test_shards=[1]", "test_shard_count=1", "cutover_shard=0"];
    appendFileSync(environment.GITHUB_OUTPUT, `${lines.join("\n")}\n`);
    return 0;
  } catch (error) {
    const message = (error instanceof Error ? error.message : String(error))
      .replaceAll(process.cwd(), "<workspace>")
      .replaceAll(homedir(), "<home>");
    console.error(`Test shard selection failed: ${message}`);
    return 2;
  }
}

if (import.meta.main) process.exitCode = await main();
