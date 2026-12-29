import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, readdir, rmdir, unlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import * as z from "zod/mini";
import { modelReasoningSchema } from "./model-metadata.ts";
import { captureHostRoute, prepareClaudeRoute } from "./route-preparation.ts";

const lifecycleMethods = ["newSession", "loadSession", "resumeSession"];
const hostRoute = {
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
const sessionEnvironment = { ...hostRoute, CLAUDE_CODE_PROMPT_CACHE_TTL: "1h" };
const defaultSettings = { env: hostRoute, apiKeyHelper: "", idleCompaction: false };
const recordSchema = z.record(z.string(), z.unknown());
const envelopeSchema = z.object({
  calls: z.array(z.object({ method: z.string(), params: recordSchema, sameReceiver: z.boolean() })),
  results: z.array(z.looseObject({ method: z.string(), error: z.optional(z.string()) })),
  forbiddenAccesses: z.array(z.string()),
  inputUnchanged: z.boolean(),
  ambientBaseUrl: z.string(),
  ambientToken: z.string(),
  ambientModelConfig: z.optional(z.string()),
  home: z.string(),
});

async function runEntry(
  params: unknown,
  methods: string[] = [...lifecycleMethods, "setSessionConfigOption"],
  { modelConfig, cacheTtl }: { readonly modelConfig?: string; readonly cacheTtl?: string } = {},
): Promise<z.infer<typeof envelopeSchema>> {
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

await test("shipped entry carries the actual Host binding in both public SDK slots once per lifecycle", async (): Promise<void> => {
  const params = { sessionId: "fixture", cwd: "/synthetic-workspace", _meta: { vendor: "kept" } };
  const row = await runEntry(params);
  assert.equal(row.ambientBaseUrl, "https://policy.invalid/anthropic");
  assert.equal(row.ambientToken, "simulated-policy-token");
  assert.equal(row.home, "/synthetic-route-home");
  assert.deepEqual(
    row.calls.map((call) => call.method),
    [...lifecycleMethods, "setSessionConfigOption"],
  );
  for (const call of row.calls.slice(0, 3)) {
    assert.equal(call.sameReceiver, true);
    assert.deepEqual(call.params, {
      ...params,
      _meta: {
        vendor: "kept",
        claudeCode: {
          options: {
            askWhenAutoModeCannotCheck: false,
            env: sessionEnvironment,
            settings: defaultSettings,
          },
        },
      },
    });
  }
  assert.deepEqual(row.calls[3]?.params, params);
  assert.equal(row.inputUnchanged, true);
  assert.deepEqual(row.forbiddenAccesses, []);
  for (const response of row.results) {
    const result = recordSchema.parse(response.result);
    const metadata = recordSchema.parse(result._meta);
    assert.equal(metadata.vendorResult, "kept");
    const routerMetadata = recordSchema.parse(metadata.codexRouter);
    assert.equal(modelReasoningSchema.parse(routerMetadata.modelReasoning).kind, "available");
  }
});

function optionsFor(params: unknown): Record<string, unknown> {
  const request = recordSchema.parse(params);
  const metadata = recordSchema.parse(request._meta);
  const claude = recordSchema.parse(metadata.claudeCode);
  return recordSchema.parse(claude.options);
}

await test("shipped session inherits the wrapper cache lifetime only in the process environment", async (): Promise<void> => {
  const row = await runEntry({ sessionId: "fixture" }, lifecycleMethods, { cacheTtl: "5m" });
  assert.equal(row.calls.length, lifecycleMethods.length);
  for (const call of row.calls) {
    const options = optionsFor(call.params);
    assert.deepEqual(options.env, { ...hostRoute, CLAUDE_CODE_PROMPT_CACHE_TTL: "5m" });
    assert.deepEqual(options.settings, defaultSettings);
  }
});

await test("shipped session preserves caller cache overrides and explicit idle compaction", async (): Promise<void> => {
  const env = {
    CLAUDE_CODE_PROMPT_CACHE_TTL: "",
    CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL: "1h",
    FORCE_PROMPT_CACHING_5M: "1",
  };
  const params = {
    sessionId: "fixture",
    _meta: { claudeCode: { options: { env, settings: { idleCompaction: true } } } },
  };
  const row = await runEntry(params, lifecycleMethods, { cacheTtl: "5m" });
  assert.equal(row.calls.length, lifecycleMethods.length);
  for (const call of row.calls) {
    const options = optionsFor(call.params);
    assert.deepEqual(options.env, { ...hostRoute, ...env });
    assert.deepEqual(options.settings, { ...defaultSettings, idleCompaction: true });
  }
  assert.equal(row.inputUnchanged, true);
});

await test("shipped route overlay resets only its closed keys and preserves deep caller data", async (): Promise<void> => {
  const conflicting = Object.fromEntries(Object.keys(hostRoute).map((key) => [key, "conflict"]));
  const params = {
    sessionId: "fixture",
    cwd: "/synthetic-workspace",
    mcpServers: [{ name: "client-owned", args: ["kept"] }],
    _meta: {
      vendor: { nested: ["unchanged"] },
      claudeCode: {
        emitRawSDKMessages: false,
        options: {
          askWhenAutoModeCannotCheck: true,
          executableArgs: ["--trace-warnings", "--settings-extra"],
          extraArgs: { "debug-file": "safe.log", "settings-extra": "ok" },
          settingSources: ["user", "project", "local"],
          additionalDirectories: ["/other-workspace"],
          env: { ...conflicting, KEEP_ENV: "sdk-unrelated" },
          settings: {
            idleCompaction: true,
            apiKeyHelper: "old-helper",
            permissions: { allow: ["Read"] },
            env: { ...conflicting, KEEP_SETTING_ENV: "settings-unrelated" },
          },
        },
      },
    },
  };
  const row = await runEntry(params);
  for (const call of row.calls.slice(0, 3)) {
    assert.deepEqual(call.params, {
      ...params,
      _meta: {
        ...params._meta,
        claudeCode: {
          ...params._meta.claudeCode,
          options: {
            ...params._meta.claudeCode.options,
            askWhenAutoModeCannotCheck: false,
            env: { ...sessionEnvironment, KEEP_ENV: "sdk-unrelated" },
            settings: {
              idleCompaction: true,
              apiKeyHelper: "",
              permissions: { allow: ["Read"] },
              env: { ...hostRoute, KEEP_SETTING_ENV: "settings-unrelated" },
            },
          },
        },
      },
    });
    assert.equal(call.sameReceiver, true);
  }
  assert.deepEqual(row.calls[3]?.params, params);
  assert.equal(row.inputUnchanged, true);
  assert.deepEqual(row.forbiddenAccesses, []);
});

const configuredModels = {
  availableModels: ["sonnet", "haiku"],
  modelOverrides: { sonnet: "fixture-alias" },
  ignoredField: { mustNotBecomeSettings: true },
};
for (const settings of [
  undefined,
  null,
  {},
  { caller: "explicit", availableModels: ["caller-model"] },
]) {
  await test(`shipped model config keeps post-policy fallback and caller precedence: ${JSON.stringify(settings)}`, async (): Promise<void> => {
    const params = {
      sessionId: "fixture",
      _meta: { claudeCode: { options: settings === undefined ? {} : { settings } } },
    };
    const rawConfig = JSON.stringify(configuredModels);
    const row = await runEntry(params, lifecycleMethods, { modelConfig: rawConfig });
    for (const call of row.calls) {
      assert.deepEqual(optionsFor(call.params).settings, {
        ...(settings ?? {
          availableModels: configuredModels.availableModels,
          modelOverrides: configuredModels.modelOverrides,
        }),
        ...defaultSettings,
      });
      assert.equal(call.sameReceiver, true);
    }
    assert.equal(row.calls.length, 3);
    assert.equal(row.ambientModelConfig, undefined);
    assert.equal(row.inputUnchanged, true);
    assert.deepEqual(row.forbiddenAccesses, []);
  });
}

for (const rawConfig of [
  undefined,
  "",
  "{}",
  '{"other":1}',
  '{"availableModels":null,"modelOverrides":false}',
]) {
  await test(`shipped absent model fallback adds no invented catalogue: ${JSON.stringify(rawConfig)}`, async (): Promise<void> => {
    const row = await runEntry({ sessionId: "fixture" }, lifecycleMethods, {
      modelConfig: rawConfig,
    });
    assert.equal(row.calls.length, 3);
    for (const call of row.calls)
      assert.deepEqual(optionsFor(call.params).settings, defaultSettings);
    assert.equal(row.ambientModelConfig, undefined);
    assert.equal(row.inputUnchanged, true);
  });
}

for (const rawConfig of ['{"secret-sentinel":', "null", "[]", "[{}]", "42", "true", '"text"']) {
  await test(`shipped malformed model config refuses before delegate even with explicit settings: ${rawConfig}`, async (): Promise<void> => {
    for (const settings of [undefined, { caller: "explicit" }]) {
      const row = await runEntry(
        { sessionId: "fixture", _meta: { claudeCode: { options: { settings } } } },
        lifecycleMethods,
        { modelConfig: rawConfig },
      );
      assert.deepEqual(row.calls, []);
      assert.equal(row.results.length, 3);
      for (const result of row.results)
        assert.equal(
          result.error,
          "Qualified Claude session creation is unsupported: UnsupportedSdkOptions",
        );
      assert.equal(row.ambientModelConfig, undefined);
      assert.equal(row.inputUnchanged, true);
      assert.deepEqual(row.forbiddenAccesses, []);
    }
  });
}

const unsupportedMetadata: { params: unknown; reason: string }[] = [
  ...[
    "private-input-sentinel",
    [],
    { claudeCode: "private-input-sentinel" },
    { claudeCode: [] },
    { claudeCode: null },
  ].map((metadata) => ({
    params: { sessionId: "fixture", _meta: metadata },
    reason: "MalformedMetadata",
  })),
  ...[
    null,
    [],
    "private-input-sentinel",
    { env: null },
    { env: [] },
    { env: { PRIVATE: 42 } },
    { settings: "/must-not-read-settings-file" },
    { settings: [] },
    { settings: false },
    { settings: { env: [] } },
    { settings: { env: { PRIVATE: 42 } } },
    { sandbox: {} },
    { sandbox: null },
    { sandbox: false },
    { settingsDelivery: "argv" },
    { mcpServersDelivery: "initialize" },
    ...["--settings", "--sdk-url", "--mcp-config"].flatMap((arg) => [
      { executableArgs: [arg] },
      { executableArgs: [`${arg}=x`] },
    ]),
    ...["settings", "sdk-url", "mcp-config"].flatMap((name) =>
      [name, `--${name}`, `${name}=x`, `-${name}=x`].map((key) => ({ extraArgs: { [key]: "x" } })),
    ),
  ].map((options) => ({
    params: { sessionId: "fixture", _meta: { claudeCode: { options } } },
    reason: "UnsupportedSdkOptions",
  })),
];
await test("shipped malformed metadata and unsupported SDK shapes refuse without delegation or secret text", async (): Promise<void> => {
  for (const { params, reason } of unsupportedMetadata) {
    const row = await runEntry(params, lifecycleMethods);
    assert.deepEqual(row.calls, []);
    assert.equal(row.results.length, 3);
    for (const result of row.results)
      assert.equal(result.error, `Qualified Claude session creation is unsupported: ${reason}`);
    assert.equal(row.inputUnchanged, true);
    assert.deepEqual(row.forbiddenAccesses, []);
  }
});

await test("dedicated stock setter keeps literal params and does not acquire creation routing or config validation", async (): Promise<void> => {
  const params = {
    sessionId: "fixture",
    configId: "model",
    value: "haiku",
    _meta: { vendor: "kept" },
  };
  const row = await runEntry(params, ["setSessionConfigOption"], { modelConfig: '{"invalid":' });
  assert.deepEqual(row.calls, [{ method: "setSessionConfigOption", params, sameReceiver: true }]);
  assert.equal(row.inputUnchanged, true);
  assert.deepEqual(row.forbiddenAccesses, []);
});

await test("Host capture is immutable and bounded, and preparation keeps unrelated nested references", (): void => {
  const environment = {
    ANTHROPIC_BASE_URL: hostRoute.ANTHROPIC_BASE_URL,
    ANTHROPIC_AUTH_TOKEN: hostRoute.ANTHROPIC_AUTH_TOKEN,
  };
  const captured = captureHostRoute(environment);
  environment.ANTHROPIC_BASE_URL = "https://changed.invalid";
  environment.ANTHROPIC_AUTH_TOKEN = "changed-token";
  assert.equal(Object.isFrozen(captured), true);
  assert.deepEqual(captured, {
    baseUrl: hostRoute.ANTHROPIC_BASE_URL,
    localToken: hostRoute.ANTHROPIC_AUTH_TOKEN,
  });
  for (const invalid of [
    {},
    { ANTHROPIC_BASE_URL: "file:///private-sentinel", ANTHROPIC_AUTH_TOKEN: "private-token" },
    { ANTHROPIC_BASE_URL: hostRoute.ANTHROPIC_BASE_URL, ANTHROPIC_AUTH_TOKEN: "" },
  ])
    assert.throws(() => captureHostRoute(invalid), {
      message: "Qualified Claude Host route is unavailable",
    });
  const nested = Object.freeze({ keep: Object.freeze(["same-reference"]) });
  const input = Object.freeze({ _meta: Object.freeze({ vendor: nested }) });
  const result = prepareClaudeRoute({
    params: input,
    route: captured,
    modelConfig: undefined,
    writeSettings: () => "/synthetic-settings.json",
  });
  assert.equal(result.kind, "prepared");
  if (result.kind === "prepared") {
    const metadata = recordSchema.parse(recordSchema.parse(result.params)._meta);
    assert.equal(metadata.vendor, nested);
  }
});

const ownerHook = { matcher: "Read", hooks: [{ type: "command", command: "owner-hook" }] };
const routerLayer = {
  workRootSettings: {
    permissions: { additionalDirectories: ["/work-root"] },
  },
};
await test("shipped Router work-root layer is appended to caller settings and never reaches the vendor", async (): Promise<void> => {
  const params = {
    sessionId: "fixture",
    _meta: {
      claudeCode: {
        options: {
          settings: {
            permissions: { additionalDirectories: ["/owner-root"] },
            hooks: { PreToolUse: [ownerHook] },
          },
        },
      },
      codexRouter: routerLayer,
    },
  };
  const row = await runEntry(params, lifecycleMethods);
  assert.equal(row.calls.length, 3);
  for (const call of row.calls) {
    assert.deepEqual(optionsFor(call.params).settings, {
      permissions: { additionalDirectories: ["/owner-root", "/work-root"] },
      hooks: { PreToolUse: [ownerHook] },
      ...defaultSettings,
    });
    assert.equal(recordSchema.parse(call.params._meta).codexRouter, undefined);
  }
  assert.equal(row.inputUnchanged, true);
  assert.deepEqual(row.forbiddenAccesses, []);
});

await test("shipped Router work-root layer keeps the model-config fallback when no caller settings are given", async (): Promise<void> => {
  const params = { sessionId: "fixture", _meta: { codexRouter: routerLayer } };
  const row = await runEntry(params, lifecycleMethods, {
    modelConfig: JSON.stringify(configuredModels),
  });
  assert.equal(row.calls.length, 3);
  for (const call of row.calls)
    assert.deepEqual(optionsFor(call.params).settings, {
      availableModels: configuredModels.availableModels,
      modelOverrides: configuredModels.modelOverrides,
      permissions: { additionalDirectories: ["/work-root"] },
      ...defaultSettings,
    });
});

await test("shipped Router names the servers that a session stands in for, beside the person's own denials", async (): Promise<void> => {
  const deniedServers = ["agent-router-session", "agent-router-workspace"];
  const ours = deniedServers.map((serverName) => ({ serverName }));
  const theirs = { serverUrl: "https://example.com/*" };
  const params = {
    sessionId: "fixture",
    _meta: {
      claudeCode: { options: { settings: { deniedMcpServers: [theirs] } } },
      codexRouter: { ...routerLayer, deniedServers },
    },
  };
  const methods = [...lifecycleMethods, "unstable_forkSession"];
  const row = await runEntry(params, methods);
  assert.deepEqual(
    row.calls.map((call) => call.method),
    methods,
  );
  for (const call of row.calls) {
    assert.equal(call.sameReceiver, true);
    assert.deepEqual(optionsFor(call.params).settings, {
      ...routerLayer.workRootSettings,
      deniedMcpServers: [theirs, ...ours],
      ...defaultSettings,
    });
    assert.equal(recordSchema.parse(call.params._meta).codexRouter, undefined);
  }
  for (const malformed of ["agent-router-session", [1]]) {
    const refused = { sessionId: "fixture", _meta: { codexRouter: { deniedServers: malformed } } };
    assert.deepEqual((await runEntry(refused, methods)).calls, []);
  }
});

await test("shipped Router leaves the servers out of a session in a named mode too", async (): Promise<void> => {
  const params = {
    sessionId: "fixture",
    _meta: { codexRouter: { deniedServers: ["agent-router-session"] } },
  };
  const row = await runEntry(params, lifecycleMethods);
  assert.equal(row.calls.length, 3);
  for (const call of row.calls)
    assert.deepEqual(optionsFor(call.params).settings, {
      deniedMcpServers: [{ serverName: "agent-router-session" }],
      ...defaultSettings,
    });
});

await test("shipped malformed Router work-root layer refuses without delegation", async (): Promise<void> => {
  for (const codexRouter of [
    [],
    "private-input-sentinel",
    {
      workRootSettings: { permissions: { additionalDirectories: "/x" } },
    },
  ]) {
    const row = await runEntry({ sessionId: "fixture", _meta: { codexRouter } }, lifecycleMethods);
    assert.deepEqual(row.calls, []);
    for (const result of row.results)
      assert.equal(
        result.error,
        "Qualified Claude session creation is unsupported: MalformedMetadata",
      );
  }
});

await test("shipped Router auto start without a work-root layer delegates without hooks", async (): Promise<void> => {
  const row = await runEntry(
    { sessionId: "fixture", _meta: { codexRouter: { startMode: "auto" } } },
    lifecycleMethods,
  );
  assert.equal(row.calls.length, 3);
  for (const call of row.calls) assert.deepEqual(optionsFor(call.params).settings, defaultSettings);
});
