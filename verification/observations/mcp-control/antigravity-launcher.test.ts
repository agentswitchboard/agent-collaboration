// The launcher file run as the Router runs `agy`: environment cleared, plain pipes, the Router's
// own arguments. The gate and the scripted agent are the real files; no Router or model runs.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { after, test } from "node:test";
import { z } from "zod";
import { wireEntrySchema } from "../providers/acp/session-control-stdio-gate.ts";
import { launcherSource } from "./antigravity-launcher.ts";
import { restoredSelection } from "./observations/restored-selection-oracle.ts";
import { listenOnTestPort } from "./test-support/loopback-test-port.ts";

const root = realpathSync(mkdtempSync(join(tmpdir(), "agy-launcher-")));
after(() => rmSync(root, { recursive: true, force: true }));
const here = (path: string): string => new URL(path, import.meta.url).pathname;
const SCRIPTED = here("./test-support/scripted-antigravity.ts");
// What the Router leaves in the environment, and the arguments it builds for an enrolled profile.
const ENVIRONMENT = { HOME: "/profile", AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1" };
const ROUTER_ARGUMENTS = [
  "acp",
  "--gemini-dir",
  "/home/.gemini",
  "--app-data-dir",
  "../profile with space/.gemini/antigravity-cli",
  "--disable-telemetry",
  "--log-file",
  "/profile/acp.log",
];

let launchers = 0;
function launcherFor(agent: string) {
  const directory = join(root, `launcher-${(launchers += 1)}`);
  mkdirSync(directory, { mode: 0o700 });
  const path = join(directory, "agy.mts");
  const captureFile = join(directory, "capture");
  const gate = here("../providers/acp/session-control-stdio-gate.ts");
  writeFileSync(path, launcherSource({ agent, gate, captureFile }), { mode: 0o700 });
  const capture = (name: string): string => {
    const lifetime = join(directory, name);
    mkdirSync(lifetime, { mode: 0o700 });
    writeFileSync(captureFile, lifetime);
    return lifetime;
  };
  return { path, capture };
}
const probe = (path: string, ...arguments_: string[]) =>
  spawnSync(path, arguments_, { env: ENVIRONMENT, encoding: "utf8", input: "" });
const jsonLines = (path: string): unknown[] =>
  readFileSync(path, "utf8")
    .trimEnd()
    .split("\n")
    .map((line): unknown => JSON.parse(line));

const messageSchema = z.looseObject({
  id: z.number().optional(),
  method: z.string().optional(),
  result: z.looseObject({ sessionId: z.string().optional() }).optional(),
  params: z.unknown().optional(),
});
type Message = z.infer<typeof messageSchema>;

/** One agent process, spoken to as an ACP client; it ends when its input does. */
async function converse(
  path: string,
  talk: (client: {
    send(method: string, params: object): number;
    reply(id: number): Promise<Message>;
    readonly received: readonly Message[];
  }) => Promise<void>,
): Promise<readonly Message[]> {
  const child = spawn(path, ROUTER_ARGUMENTS, { env: ENVIRONMENT, stdio: "pipe" });
  const exited = once(child, "exit");
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const received: Message[] = [];
  let sent = 0;
  const client = {
    received,
    send(method: string, params: object): number {
      sent += 1;
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: sent, method, params })}\n`);
      return sent;
    },
    async reply(id: number): Promise<Message> {
      for (;;) {
        const known = received.find((message) => message.id === id);
        if (known !== undefined) return known;
        const line = await lines.next();
        if (line.done === true) throw new Error("the agent ended before it answered");
        received.push(messageSchema.parse(JSON.parse(line.value)));
      }
    },
  };
  await client.reply(client.send("initialize", { protocolVersion: 1 }));
  await talk(client);
  child.stdin.end();
  assert.deepEqual(await exited, [0, null]);
  return received;
}
const prompt = (sessionId: string, text: string): object => ({
  sessionId,
  prompt: [{ type: "text", text }],
});

test("a status or usage probe gets exactly the agent's answer and records nothing", () => {
  const { path, capture } = launcherFor(SCRIPTED);
  const lifetime = capture("probes");
  const status = probe(path, "login", "--status");
  assert.deepEqual(
    [status.status, status.stdout, status.stderr],
    [0, "Signed in as scripted-agent@example.invalid (Google OAuth)\n", ""],
  );
  const usage = probe(path, "usage", "--json");
  assert.deepEqual([usage.status, usage.stderr], [0, ""]);
  const report = z
    .object({
      status: z.literal("SUCCESS"),
      command: z.object({
        name: z.literal("usage"),
        data: z.object({
          groups: z.array(
            z.object({
              buckets: z.array(
                z.object({
                  id: z.string().startsWith("gemini-"),
                  window: z.string().min(1),
                  remaining_fraction: z.number().min(0).max(1),
                }),
              ),
            }),
          ),
        }),
      }),
    })
    .parse(JSON.parse(usage.stdout));
  assert.equal(report.command.data.groups.length, 1);
  assert.deepEqual(
    [existsSync(join(lifetime, "wire.jsonl")), existsSync(join(lifetime, "agent-launches.jsonl"))],
    [false, false],
  );
});

test("a native agent keeps its arguments, output streams, environment and exit code", () => {
  const { path } = launcherFor("/bin/sh");
  const script = 'printf "%s|" "$1" "$HOME"; echo problem >&2; exit 3';
  const answer = probe(path, "-c", script, "sh", "two words");
  assert.deepEqual(
    [answer.status, answer.stdout, answer.stderr],
    [3, "two words|/profile|", "problem\n"],
  );
});

test("both lifetimes go through the gate, each into its own capture", async () => {
  const { path, capture } = launcherFor(SCRIPTED);
  const seed = capture("seed");
  let sessionId = "";
  await converse(path, async (client) => {
    const created = await client.reply(client.send("session/new", { cwd: "/", mcpServers: [] }));
    sessionId = created.result?.sessionId ?? "";
    await client.reply(client.send("session/prompt", prompt(sessionId, "Reply with READY.")));
  });
  const seedBytes = readFileSync(join(seed, "wire.jsonl"), "utf8");
  const reopened = capture("reopen");
  await converse(path, async (client) => {
    await client.reply(client.send("session/load", { sessionId, cwd: "/", mcpServers: [] }));
    for (const [configId, value] of [
      ["model", "gemini-4-neon"],
      ["thought_level", "low"],
    ])
      await client.reply(client.send("session/set_config_option", { sessionId, configId, value }));
    await client.reply(client.send("session/prompt", prompt(sessionId, "Reply with READY.")));
  });
  const wire = jsonLines(join(reopened, "wire.jsonl")).map((entry) => wireEntrySchema.parse(entry));
  const restored = restoredSelection(wire, sessionId, { model: "gemini-4-neon", effort: "low" });
  assert.equal(restored.kind, "reapplied");
  assert.equal(restored.kind === "reapplied" && restored.loadedEffort, "high");
  assert.equal(readFileSync(join(seed, "wire.jsonl"), "utf8"), seedBytes);
  for (const lifetime of [seed, reopened])
    assert.deepEqual(jsonLines(join(lifetime, "agent-launches.jsonl")), [
      { arguments: ROUTER_ARGUMENTS, refused: false },
    ]);
});

for (const flag of ["--dangerously-skip-permissions", "-dangerously-skip-permissions=true"])
  test(`the launcher refuses ${flag} from the Router and never starts the agent`, () => {
    const { path, capture } = launcherFor(SCRIPTED);
    const lifetime = capture("refused");
    const answer = probe(path, ...ROUTER_ARGUMENTS, flag);
    assert.notEqual(answer.status, 0);
    assert.equal(answer.stdout, "");
    assert.match(answer.stderr, /permission checks off/);
    assert.equal(existsSync(join(lifetime, "wire.jsonl")), false);
    assert.deepEqual(jsonLines(join(lifetime, "agent-launches.jsonl")), [
      { arguments: [...ROUTER_ARGUMENTS, flag], refused: true },
    ]);
  });

test("the scripted agent ends the first request before the tool and the combined answer", async () => {
  const { path, capture } = launcherFor(SCRIPTED);
  capture("steer");
  let first = 0;
  let steer = 0;
  const received = await converse(path, async (client) => {
    const created = await client.reply(client.send("session/new", { cwd: "/", mcpServers: [] }));
    const sessionId = created.result?.sessionId ?? "";
    first = client.send(
      "session/prompt",
      prompt(sessionId, "Run sleep 8, then write ORIGINAL-A1B2C3-01 to ORIGINAL-A1B2C3-20."),
    );
    steer = client.send("session/prompt", prompt(sessionId, "Also say STEERED-A1B2C3."));
    await client.reply(steer);
  });
  const at = (match: (message: Message) => boolean): number => received.findIndex(match);
  const text = (needle: string) => (message: Message) => JSON.stringify(message).includes(needle);
  const order = [
    at(text('"in_progress"')),
    at((message) => message.id === first),
    at(text('"completed"')),
    at(text("ORIGINAL-A1B2C3-20")),
    at((message) => message.id === steer),
  ];
  assert.ok(!order.includes(-1));
  assert.deepEqual(
    order,
    order.toSorted((left, right) => left - right),
  );
  assert.equal(received.filter(text("STEERED-A1B2C3")).length, 1);
});

test("the scripted agent learns the epoch from the server it was given, with its bearer", async () => {
  const { path, capture } = launcherFor(SCRIPTED);
  const lifetime = capture("mcp");
  const calls: unknown[] = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk: Buffer) => (body += chunk.toString("utf8")));
    request.on("end", () => {
      const call = z.looseObject({ id: z.string(), method: z.string() }).parse(JSON.parse(body));
      calls.push([call.method, request.headers.authorization]);
      response.setHeader("content-type", "application/json");
      response.end(
        JSON.stringify({
          jsonrpc: "2.0",
          id: call.id,
          result: { structuredContent: { serviceEpoch: "the-epoch" } },
        }),
      );
    });
  });
  const port = await listenOnTestPort(server);
  try {
    const headers = [{ name: "Authorization", value: "Bearer session-bearer" }];
    const url = `http://127.0.0.1:${port}/mcp/session`;
    const received = await converse(path, async (client) => {
      const created = await client.reply(
        client.send("session/new", {
          cwd: "/",
          mcpServers: [{ type: "http", name: "router-session", url, headers }],
        }),
      );
      const sessionId = created.result?.sessionId ?? "";
      await client.reply(
        client.send("session/prompt", prompt(sessionId, "Call endpoints_list once.")),
      );
    });
    assert.equal(
      received.some((message) => JSON.stringify(message).includes("the-epoch")),
      true,
    );
  } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
  assert.deepEqual(calls, [
    ["initialize", "Bearer session-bearer"],
    ["tools/call", "Bearer session-bearer"],
  ]);
  assert.doesNotMatch(readFileSync(join(lifetime, "wire.jsonl"), "utf8"), /session-bearer/);
});
