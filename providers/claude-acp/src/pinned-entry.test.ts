import assert from "node:assert/strict";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { on, once } from "node:events";
import { symlinkSync, watch, writeFileSync } from "node:fs";
import { mkdtempDisposable, readFile, realpath } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as z from "zod/mini";

const serve = await realpath(
  new URL(
    "../../../verification/node_modules/@agentclientprotocol/claude-agent-acp/dist/serve.js",
    import.meta.url,
  ),
);
const peer = createRequire(serve);
const sdkPath = peer.resolve("@anthropic-ai/claude-agent-sdk");
const protocolPath = peer.resolve("@agentclientprotocol/sdk/experimental/v2");
const source = await readFile(
  new URL("../../../crates/acp-provider-adapters/src/claude_metadata.mjs", import.meta.url),
  "utf8",
);

const startSchema = z.object({
  auth: z.boolean(),
  sessionContext: z.boolean(),
  routeInArgs: z.boolean(),
  mcpInArgs: z.boolean(),
  settingsFlagInArgs: z.boolean(),
  settingsPathInArgs: z.boolean(),
});

async function readStarts(file: string): Promise<z.infer<typeof startSchema>[]> {
  const lines = (await readFile(file, "utf8")).trim().split("\n").filter(Boolean);
  return lines.map((line) => startSchema.parse(JSON.parse(line)));
}

async function checkEveryStart(file: string, beforeStatus: number): Promise<void> {
  // auth/status can answer from cache while its fresh CLI probe is starting.
  const watcher = watch(file);
  const changes = on(watcher, "change", { signal: AbortSignal.timeout(5000) });
  try {
    for (;;) {
      const starts = await readStarts(file);
      if (starts.slice(beforeStatus).some((start) => start.auth)) {
        assert.ok(
          starts.slice(0, beforeStatus).some((start) => !start.auth && start.sessionContext),
        );
        assert.deepEqual(
          starts.filter(
            (start) =>
              start.routeInArgs ||
              start.mcpInArgs ||
              start.settingsPathInArgs ||
              start.settingsFlagInArgs,
          ),
          [],
        );
        assert.ok(starts.every((start) => !start.auth || !start.sessionContext));
        return;
      }
      await changes.next();
    }
  } finally {
    watcher.close();
    await changes.return?.();
  }
}

function startWrapper(root: string): ChildProcessWithoutNullStreams {
  // The SDK passes executableArgs to Node for script paths. An extensionless
  // executable receives the same arguments a native Claude binary would see.
  writeFileSync(join(root, "receipt.json.starts"), "");
  const executable = join(root, "claude");
  symlinkSync(fileURLToPath(new URL("./fixtures/claude-stdin.ts", import.meta.url)), executable);
  return spawn(
    process.execPath,
    [
      "--input-type=module",
      "--eval",
      source,
      "--",
      ...[serve, protocolPath, sdkPath].map((path) => pathToFileURL(path).href),
    ],
    {
      env: {
        PATH: process.env.PATH,
        HOME: root,
        TMPDIR: root,
        CLAUDE_CONFIG_DIR: root,
        CLAUDE_CODE_EXECUTABLE: executable,
        ANTHROPIC_BASE_URL: "http://127.0.0.1:1/anthropic",
        ANTHROPIC_AUTH_TOKEN: "test-route-sentinel",
        CLAUDE_MODEL_CONFIG: JSON.stringify({
          availableModels: ["ambient-model"],
          modelOverrides: { sonnet: "ambient-alias" },
        }),
        ROUTER_STDIN_RECEIPT: join(root, "receipt.json"),
      },
      cwd: root,
      stdio: ["pipe", "pipe", "pipe"],
      signal: AbortSignal.timeout(10000),
    },
  );
}

await test("pinned connection closes cleanly on EOF before initialize", async (): Promise<void> => {
  await using root = await mkdtempDisposable(join(tmpdir(), "claude-before-init-"));
  const child = startWrapper(root.path);
  const exit = once(child, "exit");
  child.stderr.resume();
  child.stdout.resume();
  child.stdin.end();
  assert.deepEqual(await exit, [0, null]);
});

await test("pinned adapter and SDK deliver settings and MCP headers on stdin and respect empty caller settings", async (): Promise<void> => {
  await using root = await mkdtempDisposable(join(tmpdir(), "claude-stdin-"));
  const child = startWrapper(root.path);
  const exit = once(child, "exit");
  child.stderr.resume();
  try {
    child.stdin.write(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: { protocolVersion: 1, clientCapabilities: {} },
      }) + "\n",
    );
    const startsFile = join(root.path, "receipt.json.starts");
    let initialized = false;
    let loginKnown = false;
    let requestedSession = false;
    let beforeStatus: number | undefined;
    let receivedStatus = false;
    for await (const line of createInterface({ input: child.stdout })) {
      const frame = z.looseObject({ id: z.optional(z.number()) }).parse(JSON.parse(line));
      if (frame.id === 1) {
        z.object({
          protocolVersion: z.literal(1),
          agentInfo: z.object({ version: z.literal("0.117.0") }),
        }).parse(frame.result);
        initialized = true;
      }
      // Without a known identity auth/status may join the initial probe.
      if (frame.method === "auth/status_update") loginKnown = true;
      if (initialized && loginKnown && !requestedSession) {
        requestedSession = true;
        child.stdin.write(
          JSON.stringify({
            jsonrpc: "2.0",
            id: 2,
            method: "session/new",
            params: {
              cwd: root.path,
              mcpServers: [
                {
                  name: "router",
                  type: "http",
                  url: "http://127.0.0.1:1/mcp",
                  headers: [{ name: "Authorization", value: "Bearer test-mcp-sentinel" }],
                },
              ],
              _meta: {
                claudeCode: {
                  options: {
                    env: { ROUTER_TEST_SESSION_CONTEXT: "yes" },
                    settings: {},
                    executableArgs: ["--router-stand-in-probe"],
                  },
                },
              },
            },
          }) + "\n",
        );
      }
      if (frame.id === 2) {
        z.object({ sessionId: z.string().check(z.minLength(1)) }).parse(frame.result);
        beforeStatus = (await readStarts(startsFile)).length;
        child.stdin.write(
          JSON.stringify({ jsonrpc: "2.0", id: 3, method: "auth/status", params: {} }) + "\n",
        );
      }
      if (frame.id === 3) {
        z.object({ state: z.string() }).parse(frame.result);
        receivedStatus = true;
        break;
      }
    }
    assert.equal(receivedStatus, true);
    assert.ok(beforeStatus !== undefined);
    assert.deepEqual(JSON.parse(await readFile(join(root.path, "receipt.json"), "utf8")), {
      receivedExecutableArg: true,
      routeOnStdin: true,
      mcpOnStdin: true,
      compactionOff: true,
      callerReplacedModels: true,
      ambientModelsAbsent: true,
      unsafeArgument: false,
    });
    await checkEveryStart(startsFile, beforeStatus);
  } finally {
    child.stdin.end();
    assert.deepEqual(await exit, [0, null]);
  }
});

await test("shipped adapter publishes only the initialized transcript before the clear turn settles", async (): Promise<void> => {
  await using root = await mkdtempDisposable(join(tmpdir(), "claude-reset-"));
  const child = startWrapper(root.path);
  const exit = once(child, "exit");
  child.stderr.resume();
  const send = (id: number, method: string, params: unknown): void => {
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  };
  try {
    send(1, "initialize", { protocolVersion: 1, clientCapabilities: {} });
    let outer: string | undefined;
    const observed: string[] = [];
    let settled = false;
    for await (const line of createInterface({ input: child.stdout })) {
      const frame = z.looseObject({ id: z.optional(z.number()) }).parse(JSON.parse(line));
      if (frame.id === 1) send(2, "session/new", { cwd: root.path, mcpServers: [] });
      if (frame.id === 2) {
        outer = z.object({ sessionId: z.string() }).parse(frame.result).sessionId;
        send(3, "session/prompt", { sessionId: outer, prompt: [{ type: "text", text: "/clear" }] });
      }
      if (frame.id === 3) {
        assert.equal(frame.error, undefined);
        z.object({ stopReason: z.literal("end_turn") }).parse(frame.result);
        settled = true;
        break;
      }
      if (frame.method === "session/update") {
        const reset = z
          .object({
            sessionId: z.string(),
            update: z.object({
              sessionUpdate: z.literal("router_conversation_reset"),
              newSessionId: z.string(),
              trigger: z.optional(z.unknown()),
            }),
          })
          .safeParse(frame.params);
        if (reset.success) {
          assert.equal(reset.data.sessionId, outer);
          assert.notEqual(reset.data.update.newSessionId, "019abcde-f001-7a23-8b45-6789abcdef21");
          assert.equal(reset.data.update.trigger, "clear");
          observed.push(reset.data.update.newSessionId);
        }
      }
    }
    assert.ok(settled);
    assert.deepEqual(observed, ["019abcde-f001-7a23-8b45-6789abcdef23"]);
  } finally {
    child.stdin.end();
    await exit;
  }
});
