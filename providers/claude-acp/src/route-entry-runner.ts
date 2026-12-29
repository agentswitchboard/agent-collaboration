// Runs the shipped Claude entry as a program and returns what the public SDK saw.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, readdir, rmdir, unlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import * as z from "zod/mini";

export const lifecycleMethods = ["newSession", "loadSession", "resumeSession"];
export const hostRoute = {
  ANTHROPIC_BASE_URL: "http://127.0.0.1:31415/anthropic",
  ANTHROPIC_AUTH_TOKEN: "literal-host-local-token",
  CLAUDE_CODE_USE_BEDROCK: "0",
  CLAUDE_CODE_USE_VERTEX: "0",
  ANTHROPIC_BEDROCK_BASE_URL: "",
  ANTHROPIC_VERTEX_BASE_URL: "",
  ANTHROPIC_VERTEX_PROJECT_ID: "",
  CLOUD_ML_REGION: "",
  AWS_REGION: "",
  ANTHROPIC_API_KEY: "",
  CLAUDE_CODE_OAUTH_TOKEN: "",
  ANTHROPIC_CUSTOM_HEADERS: "",
};
export const recordSchema = z.record(z.string(), z.unknown());
const envelopeSchema = z.object({
  calls: z.array(z.object({ method: z.string(), params: recordSchema, sameReceiver: z.boolean() })),
  results: z.array(z.looseObject({ method: z.string(), error: z.optional(z.string()) })),
  forbiddenAccesses: z.array(z.string()),
  inputUnchanged: z.boolean(),
  ambientBaseUrl: z.optional(z.string()),
  ambientToken: z.optional(z.string()),
  fixtureKey: z.boolean(),
  fixtureSetupToken: z.boolean(),
  hasKey: z.boolean(),
  hasSetupToken: z.boolean(),
  managed: z.optional(z.string()),
  configDir: z.optional(z.string()),
  ambientModelConfig: z.optional(z.string()),
  home: z.string(),
});

export async function runEntry(
  params: unknown,
  methods: string[] = [...lifecycleMethods, "setSessionConfigOption"],
  { modelConfig, cacheTtl }: { readonly modelConfig?: string; readonly cacheTtl?: string } = {},
): Promise<z.infer<typeof envelopeSchema>> {
  return runWithEnvironment({ params, methods, modelConfig, cacheTtl });
}

interface EntryCase {
  readonly params: unknown;
  readonly methods: readonly string[];
  readonly modelConfig?: string | undefined;
  readonly cacheTtl?: string | undefined;
  readonly directAuth?: "oauth" | "apiKey" | "setupToken";
}

export async function runWithEnvironment({
  params,
  methods,
  modelConfig,
  cacheTtl,
  directAuth,
}: EntryCase): Promise<z.infer<typeof envelopeSchema>> {
  const temporaryRoot = await mkdtemp(join(tmpdir(), "route-entry-test-"));
  const source = await readFile(
    new URL("../../../crates/acp-provider-adapters/src/claude_metadata.mjs", import.meta.url),
    "utf8",
  );
  const environment: NodeJS.ProcessEnv = {
    ...process.env,
    CLAUDE_CODE_PROMPT_CACHE_TTL: cacheTtl,
    CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL: undefined,
    FORCE_PROMPT_CACHING_5M: undefined,
    HOME: "/synthetic-route-home",
    TMPDIR: temporaryRoot,
    ANTHROPIC_BASE_URL: hostRoute.ANTHROPIC_BASE_URL,
    ANTHROPIC_AUTH_TOKEN: hostRoute.ANTHROPIC_AUTH_TOKEN,
    ROUTER_ROUTE_FIXTURE_CASE: JSON.stringify({ params, methods }),
  };
  delete environment.CLAUDE_MODEL_CONFIG;
  delete environment.ROUTER_ROUTE_FIXTURE_MODEL_CONFIG;
  if (directAuth !== undefined) {
    delete environment.ANTHROPIC_BASE_URL;
    delete environment.ANTHROPIC_AUTH_TOKEN;
    delete environment.ANTHROPIC_API_KEY;
    delete environment.CLAUDE_CODE_OAUTH_TOKEN;
    delete environment.CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST;
    environment.CLAUDE_CONFIG_DIR = "/abs/profile";
    if (directAuth !== "oauth") environment.CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST = "1";
    if (directAuth === "apiKey") environment.ANTHROPIC_API_KEY = "fixture-key";
    if (directAuth === "setupToken") environment.CLAUDE_CODE_OAUTH_TOKEN = "fixture-setup";
  }
  if (modelConfig !== undefined) {
    environment.CLAUDE_MODEL_CONFIG = '{"availableModels":["pre-policy-model"]}';
    environment.ROUTER_ROUTE_FIXTURE_MODEL_CONFIG = modelConfig;
  }
  const child = spawn(
    process.execPath,
    [
      "--input-type=module",
      "--eval",
      source,
      "--",
      new URL("./fixtures/public-route-library.ts", import.meta.url).href,
      new URL("./fixtures/protocol-router.ts", import.meta.url).href,
      new URL("./fixtures/public-sdk.ts", import.meta.url).href,
    ],
    { env: environment, stdio: ["pipe", "pipe", "pipe"], signal: AbortSignal.timeout(5000) },
  );
  let stderr = "";
  child.stderr.setEncoding("utf8").on("data", (text: string): void => {
    stderr += text;
  });
  const exit = once(child, "exit");
  try {
    let row: z.infer<typeof envelopeSchema> | undefined;
    for await (const line of createInterface({ input: child.stdout })) {
      row = envelopeSchema.parse(JSON.parse(line));
      break;
    }
    child.stdin.end();
    const [code, signal] = await exit;
    assert.equal(code, 0, stderr);
    assert.equal(signal, null);
    assert.ok(row, stderr);
    if (row.calls.length === 0) assert.deepEqual(await readdir(temporaryRoot), []);
    // Retain the prior content/caller-contract assertions, now read from real files.
    for (const call of row.calls) {
      if (call.method === "setSessionConfigOption") continue;
      const options = optionsFor(call.params);
      const settingsPath = z.string().parse(options.settings);
      const content: unknown = JSON.parse(await readFile(settingsPath, "utf8"));
      const metadata = recordSchema.parse(call.params._meta);
      const claude = recordSchema.parse(metadata.claudeCode);
      call.params = {
        ...call.params,
        _meta: {
          ...metadata,
          claudeCode: { ...claude, options: { ...options, settings: content } },
        },
      };
    }
    return row;
  } finally {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill("SIGTERM");
      await exit;
    }
    for (const entry of await readdir(temporaryRoot)) {
      const directory = join(temporaryRoot, entry);
      for (const file of await readdir(directory)) await unlink(join(directory, file));
      await rmdir(directory);
    }
    await rmdir(temporaryRoot);
  }
}

export function optionsFor(params: unknown): Record<string, unknown> {
  const request = recordSchema.parse(params);
  const metadata = recordSchema.parse(request._meta);
  const claude = recordSchema.parse(metadata.claudeCode);
  return recordSchema.parse(claude.options);
}
