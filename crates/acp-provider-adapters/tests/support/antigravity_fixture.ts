import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { arrayField, textField } from "../../../../verification/exact-json.ts";
import { z } from "../../../../verification/node_modules/zod/index.js";

const envHome = z.string().min(1).parse(process.env.HOME);
let profileHome = envHome;
const marker = (name: string): string => join(profileHome, name);

function acpProfileHome(): string {
  function argument(flag: string): string {
    const index = process.argv.indexOf(flag, 3);
    assert.ok(index >= 3, `missing ${flag}`);
    return z
      .string()
      .min(1)
      .parse(process.argv[index + 1]);
  }
  const geminiDir = argument("--gemini-dir");
  const appDataDir = argument("--app-data-dir");
  assert.equal(geminiDir, join(envHome, ".gemini"));
  assert.ok(isAbsolute(geminiDir));
  assert.ok(!isAbsolute(appDataDir));
  const directory = resolve(geminiDir, appDataDir);
  const profile = dirname(dirname(directory));
  assert.equal(directory, join(profile, ".gemini/antigravity-cli"));
  assert.equal(dirname(argument("--log-file")), profile);
  const settings = z
    .object({ permissions: z.object({ allow: z.array(z.unknown()) }) })
    .parse(JSON.parse(readFileSync(join(directory, "settings.json"), "utf8")));
  assert.ok(settings.permissions.allow.includes("read_url(*)"));
  return profile;
}
function read(name: string): string {
  return z
    .string()
    .min(1)
    .parse(readFileSync(marker(name), "utf8").trim());
}
async function barrier(name: string): Promise<void> {
  if (!existsSync(marker(name))) return;
  const socket = createConnection(marker(name));
  await once(socket, "connect");
  socket.write("R");
  await once(socket, "data");
  socket.end();
}
function protobufField(tag: number, data: Buffer): Buffer {
  const length = data.length;
  const size = length < 128 ? [length] : [(length & 127) | 128, length >> 7];
  return Buffer.concat([Buffer.from([tag, ...size]), data]);
}
function step(session: string, action: string, text: string): string {
  const directory = marker(".gemini/antigravity-cli/conversations");
  mkdirSync(directory, { recursive: true });
  const file = join(directory, session + ".db");
  const banner =
    "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1s.";
  if (action === "corrupt") {
    writeFileSync(file, "broken");
    return banner;
  }
  const db = new DatabaseSync(file);
  try {
    db.exec(
      "CREATE TABLE IF NOT EXISTS steps(idx INTEGER PRIMARY KEY,step_type INTEGER,status INTEGER,step_payload BLOB)",
    );
    if (action === "history") {
      db.exec("CREATE TABLE IF NOT EXISTS prompts(text TEXT)");
      db.prepare("INSERT INTO prompts VALUES (?)").run(text);
      const first = z
        .object({ text: z.string() })
        .parse(db.prepare("SELECT text FROM prompts ORDER BY rowid LIMIT 1").get());
      appendFileSync(marker("answers"), session + ":" + first.text + "\n");
      return first.text;
    }
    const data = Buffer.from(
      JSON.stringify({
        error: {
          code: 429,
          status: "RESOURCE_EXHAUSTED",
          details: [
            {
              reason: "QUOTA_EXHAUSTED",
              metadata: { model: "gemini-4-neon-low", quotaResetDelay: "1s" },
            },
          ],
        },
      }),
    );
    const failure = action === "quota";
    const payload = failure
      ? Buffer.concat([Buffer.from([8, 17, 32, 3, 194]), protobufField(1, protobufField(26, data))])
      : Buffer.from([8, 15, 32, 3]);
    db.prepare("INSERT INTO steps(step_type,status,step_payload) VALUES (?,3,?)").run(
      failure ? 17 : 15,
      payload,
    );
    if (failure) writeFileSync(marker("quota"), "1");
    return failure || action === "quote" ? banner : read("principal");
  } finally {
    db.close();
  }
}
// Only this process holds the descendant witness socket. Its parent's exit
// cannot close it. The test also closes the socket on a failed assertion.
async function witnessDescendant(): Promise<void> {
  const witness = createConnection(z.string().min(1).parse(process.argv[3]));
  await once(witness, "connect");
  const pid = Buffer.alloc(4);
  pid.writeUInt32BE(process.pid);
  witness.write(pid);
  witness.resume();
  await once(witness, "close");
}

const modelValue = z.enum(["gemini-4-neon", "claude-opus"]);
type ModelValue = z.infer<typeof modelValue>;

function modelConfigOptions(currentValue: ModelValue = "gemini-4-neon"): Record<string, unknown>[] {
  return [
    {
      id: "model",
      name: "Model",
      category: "model",
      type: "select",
      currentValue,
      options: [
        { value: "gemini-4-neon", name: "Gemini Neon" },
        { value: "claude-opus", name: "Claude Opus" },
      ],
    },
  ];
}

export async function runFixture(configuration: unknown): Promise<void> {
  if (process.argv[2] === "profile-descendant") return witnessDescendant();
  const options = z.object({ launchReceipt: z.string() }).nullish().parse(configuration);
  if (options) appendFileSync(options.launchReceipt, "started\n");
  assert.equal(process.env.AGY_CLI_FORCE_FILE_TOKEN_STORAGE, "1");
  assert.ok(process.env.PATH);
  for (const name of Object.keys(process.env)) {
    if (name !== "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
      assert.doesNotMatch(name, /^(GOOGLE|GEMINI|ANTIGRAVITY|GCLOUD|CLOUDSDK|AGY)_/);
  }
  const command = z.enum(["login", "usage", "acp"]).parse(process.argv[2]);
  if (command === "login") {
    if (process.argv[3] === "--status") {
      if (!existsSync(marker("principal"))) {
        process.exitCode = 1;
        return;
      }
      console.log("Signed in as " + read("principal") + " (Google OAuth)");
    } else {
      await barrier("login.sock");
      writeFileSync(marker("principal"), read("next"));
    }
    return;
  }
  if (command === "usage") {
    const remaining = z.coerce.number().min(0).max(1).parse(read("quota"));
    console.log(
      JSON.stringify({
        groups: [
          { buckets: [{ id: "gemini-weekly", window: "weekly", remaining_fraction: remaining }] },
        ],
      }),
    );
    return;
  }
  profileHome = acpProfileHome();
  writeFileSync(marker("acp-home"), envHome);
  await runAcp();
}

async function runAcp(): Promise<void> {
  if (existsSync(marker("descendant.sock"))) {
    const executable = z.string().min(1).parse(process.argv[1]);
    spawn(process.execPath, [executable, "profile-descendant", marker("descendant.sock")], {
      stdio: "ignore",
    });
  }
  // An idle child also supplies evidence of zero dispatches. Preserve earlier runs on restart.
  appendFileSync(marker("calls"), "");
  appendFileSync(marker("starts"), String(process.pid) + "\n");
  const agent = new AcpExchange();
  await agent.initialize("agy", {
    agentInfo: { name: "agy", version: "1.5.29" },
    agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {}, close: {} } },
  });
  const prompts: Promise<void>[] = [];
  const selectedModels = new Map<string, ModelValue>();
  for (;;) {
    const req = await agent.readRequest();
    if (req === undefined) break;
    const method = z.string().parse(req.method);
    appendFileSync(marker("calls"), method + "\n");
    if (method === "session/new") {
      await barrier("before.sock");
      const count = read("calls")
        .split("\n")
        .filter((line) => line === "session/new").length;
      const sessionId =
        "019f0000-0000-7000-8000-" + read("prefix") + String(count).padStart(11, "0");
      const configuring = existsSync(marker("after.sock"));
      agent.respond(req, {
        sessionId,
        configOptions: modelConfigOptions(),
        modes: {
          currentModeId: configuring ? "default" : "auto",
          availableModes: [
            { id: "default", name: "Default" },
            { id: "auto", name: "Auto" },
          ],
        },
      });
    } else if (method === "session/load") {
      await barrier("after.sock");
      const session = textField(req, "params", "sessionId");
      if (existsSync(marker("reject-load"))) {
        agent.send({
          jsonrpc: "2.0",
          id: req.id,
          error: { code: -32603, message: "fixture load refused" },
        });
        continue;
      }
      agent.respond(req, { configOptions: modelConfigOptions(selectedModels.get(session)) });
    } else if (method === "session/set_config_option") {
      await barrier("after.sock");
      const session = textField(req, "params", "sessionId");
      assert.equal(textField(req, "params", "configId"), "model");
      const model = modelValue.parse(textField(req, "params", "value"));
      selectedModels.set(session, model);
      agent.respond(req, { configOptions: modelConfigOptions(model) });
    } else if (method === "session/prompt") {
      const session = z
        .string()
        .uuid()
        .parse(textField(req, "params", "sessionId"));
      const text = arrayField(req, "params", "prompt")
        .filter((part) => textField(part, "type") === "text")
        .map((part) => textField(part, "text"))
        .join("\n");
      appendFileSync(marker("prompts.jsonl"), JSON.stringify({ sessionId: session, text }) + "\n");
      const action = existsSync(marker("action")) ? read("action") : "ok";
      prompts.push(
        barrier("prompt.sock").then(() => {
          if (action === "coded") {
            agent.send({
              jsonrpc: "2.0",
              id: req.id,
              error: { code: 429, message: "RESOURCE_EXHAUSTED" },
            });
          } else {
            agent.update(
              {
                sessionUpdate: "agent_message_chunk",
                content: { type: "text", text: step(session, action, text) },
              },
              session,
            );
            if (existsSync(marker("warm-usage.json")) && text === "Cache warm: reply ok") {
              const usage = z
                .object({
                  inputTokens: z.int().nonnegative(),
                  cachedReadTokens: z.int().nonnegative(),
                  cachedWriteTokens: z.int().nonnegative(),
                  outputTokens: z.int().nonnegative(),
                })
                .parse(JSON.parse(read("warm-usage.json")));
              agent.respond(req, { stopReason: "end_turn", usage });
            } else {
              agent.endTurn(req);
            }
          }
        }),
      );
    } else {
      await barrier("after.sock");
      agent.respond(req, {});
    }
  }
  await Promise.all(prompts);
  agent.close();
}
